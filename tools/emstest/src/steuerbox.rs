//! The network operator's box: `eebus`'s Energy Guard on a SHIP hub, driven
//! by commands from the test.
//!
//! One task owns the hub and the guard, as `hemsd house` runs them: writing a
//! second Energy Guard for the test would test the second one. The test sends
//! a command and is answered when the household's side has said something
//! about it — accepted, refused, silent — or when its own deadline passes.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use eebus::cert::Identity;
use eebus::model::{DeviceType, EntityType};
use eebus::runtime::{Hub, HubEvent, Node, TrustStore};
use eebus::ship::Ski;
use eebus::spine::{Engine, LocalDevice, LocalEntity, SpineEvent};
use eebus::tls::ShipTls;
use eebus::usecases::limitation::{self, EnergyGuardActor, GuardEvent, LimitWrite, Unanswered};
use eebus::usecases::lpc;
use time::OffsetDateTime;
use tokio::sync::{mpsc, oneshot, watch};

/// The SHIP id the box presents.
pub const SHIP_ID: &str = "n:emstest_Steuerbox-1";

/// Something the box saw, for the test's evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// When, on the wall clock.
    pub at: OffsetDateTime,
    /// What kind of thing.
    pub kind: &'static str,
    /// What exactly, in words.
    pub detail: String,
}

/// Where the box has got to with its household.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// A SHIP session is up.
    pub connected: bool,
    /// The household's Controllable System is bound and its limit addressable.
    pub ready: bool,
    /// The peer's SKI, once TLS has proven it.
    pub peer: Option<String>,
    /// Why the last connection attempt failed, if it did.
    pub failure: Option<String>,
    /// The box has been silenced.
    pub silenced: bool,
}

/// What the household answered to a limit.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Accepted, as written.
    Accepted(LimitWrite),
    /// Refused with this SPINE error number.
    Refused(u32),
    /// The request went unanswered through SPINE's whole escalation.
    Unresponsive,
    /// No Controllable System to write to.
    NotReady,
}

/// What the household answered to the two failsafe writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailsafeAnswer {
    /// Both answered; the SPINE error numbers (0 is success), limit then duration.
    Answered(u32, u32),
    /// The peer has not exposed its failsafe keys yet, or is not bound.
    NotReady,
}

/// A request from the test.
pub enum Command {
    /// Dial the household here, and again whenever the session drops.
    Dial(SocketAddr),
    /// Listen for the household here; answers the address bound.
    Listen(SocketAddr, oneshot::Sender<Result<SocketAddr, String>>),
    /// Write a limit (active, or deactivated to clear one).
    Limit(LimitWrite, oneshot::Sender<Answer>),
    /// Write the failsafe limit (W) and duration minimum.
    Failsafe(f64, core::time::Duration, oneshot::Sender<FailsafeAnswer>),
    /// Stop: heartbeats and writes end. `close` drops the connection as a
    /// failed box does; without it the socket stays open and nothing more is
    /// said on it, as on a line cut somewhere beyond.
    Silence { close: bool },
}

/// How the box decides whom to talk to.
#[derive(Debug, Clone, Copy)]
pub enum Trust {
    /// Only this SKI.
    Only(Ski),
    /// Whoever completes TLS first; nobody after.
    First,
}

/// The handle the test holds.
pub struct Steuerbox {
    /// Commands to the task.
    pub commands: mpsc::UnboundedSender<Command>,
    /// Where it has got to.
    pub status: watch::Receiver<Status>,
    /// What it saw.
    pub events: Arc<Mutex<Vec<Event>>>,
    /// The box's own SKI.
    pub ski: Ski,
}

impl Steuerbox {
    /// Start the box's task on the current runtime.
    #[must_use]
    pub fn start(identity: Identity, trust: Trust) -> Self {
        let ski = identity.ski;
        let (commands, inbox) = mpsc::unbounded_channel();
        let (status, watcher) = watch::channel(Status::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(run(identity, trust, inbox, status, Arc::clone(&events)));
        Self {
            commands,
            status: watcher,
            events,
            ski,
        }
    }
}

fn guard() -> (Engine, EnergyGuardActor) {
    let mut device = LocalDevice::new(
        "n:emstest",
        "Steuerbox-1",
        DeviceType::ElectricitySupplySystem,
    )
    .expect("a valid device address");
    device
        .add_entity(
            LocalEntity::new([1], EntityType::GridGuard)
                .with_feature(limitation::client_feature(1))
                .with_feature(limitation::device_diagnosis_feature(2)),
        )
        .expect("a fresh entity");
    let client = device.address_of(&[1], 1);
    let diagnosis = device.address_of(&[1], 2);
    let mut engine = Engine::new(device);
    engine.add_use_case([1], 1, &lpc::ENERGY_GUARD);
    let actor = EnergyGuardActor::new(
        lpc::DIRECTION,
        client,
        diagnosis,
        core::time::Duration::ZERO,
    );
    (engine, actor)
}

struct Log(Arc<Mutex<Vec<Event>>>);

impl Log {
    fn push(&self, kind: &'static str, detail: impl Into<String>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Event {
                at: OffsetDateTime::now_utc(),
                kind,
                detail: detail.into(),
            });
    }
}

/// A failsafe exchange in flight: the two write counters and their answers.
struct PendingFailsafe {
    counters: [eebus::model::MsgCounter; 2],
    errors: [Option<u32>; 2],
    reply: oneshot::Sender<FailsafeAnswer>,
}

#[expect(clippy::too_many_lines, reason = "one event loop, read top to bottom")]
async fn run(
    identity: Identity,
    trust: Trust,
    mut inbox: mpsc::UnboundedReceiver<Command>,
    status: watch::Sender<Status>,
    events: Arc<Mutex<Vec<Event>>>,
) {
    let log = Log(events);
    let store = TrustStore::new();
    let pinned = match trust {
        Trust::Only(ski) => {
            store.trust(ski);
            Some(ski)
        }
        Trust::First => None,
    };
    let (engine, mut guard) = guard();
    let mut hub = Hub::new(Node::new(SHIP_ID, ShipTls::new(identity), store), engine);
    let mut accepted_first: Option<Ski> = None;
    let mut target: Option<SocketAddr> = None;
    let mut redial = core::time::Duration::ZERO;
    let mut device = None;
    let mut waiting: Vec<(LimitWrite, oneshot::Sender<Answer>)> = Vec::new();
    let mut failsafe: Option<PendingFailsafe> = None;

    loop {
        let now = hub.now();
        if let Some(address) = target
            && !status.borrow().connected
            && now >= redial
        {
            hub.dial(address);
            redial = now + core::time::Duration::from_secs(3);
        }
        hub.wake_at(guard.poll_timeout());
        hub.wake_at(now + core::time::Duration::from_secs(1));

        let event = tokio::select! {
            command = inbox.recv() => {
                let Some(command) = command else { return };
                match command {
                    Command::Dial(address) => {
                        log.push("dialling", address.to_string());
                        target = Some(address);
                        redial = core::time::Duration::ZERO;
                    }
                    Command::Listen(address, reply) => {
                        let bound = hub.listen(address).await.map_err(|e| e.to_string());
                        if let Ok(bound) = &bound {
                            log.push("listening", bound.to_string());
                        }
                        let _ = reply.send(bound);
                    }
                    Command::Limit(limit, reply) => {
                        let Some(peer) = device.clone() else {
                            let _ = reply.send(Answer::NotReady);
                            continue;
                        };
                        log.push(
                            "limit-written",
                            if limit.is_active {
                                format!("{} W active", limit.watts())
                            } else {
                                "deactivated".into()
                            },
                        );
                        if guard.require(&peer, Some(limit), now).is_err() {
                            let _ = reply.send(Answer::Refused(u32::MAX));
                            continue;
                        }
                        waiting.push((limit, reply));
                    }
                    Command::Failsafe(watts, duration, reply) => {
                        let Some(peer) = device.clone() else {
                            let _ = reply.send(FailsafeAnswer::NotReady);
                            continue;
                        };
                        let limit = guard.write_failsafe_limit(hub.engine_mut(), &peer, watts, now);
                        let span = guard.write_failsafe_duration(hub.engine_mut(), &peer, duration, now);
                        match (limit, span) {
                            (Some(a), Some(b)) => {
                                log.push("failsafe-written", format!("{watts} W for {} s", duration.as_secs()));
                                failsafe = Some(PendingFailsafe { counters: [a, b], errors: [None, None], reply });
                            }
                            _ => {
                                let _ = reply.send(FailsafeAnswer::NotReady);
                            }
                        }
                    }
                    Command::Silence { close } => {
                        log.push("silenced", if close { "connection closed" } else { "connection held, nothing said" });
                        status.send_modify(|s| s.silenced = true);
                        if !close {
                            // The socket tasks live as long as the hub; parking
                            // the hub holds every connection open while nothing
                            // is read, answered or sent on it.
                            let _parked = hub;
                            std::future::pending::<()>().await;
                        }
                        return;
                    }
                }
                continue;
            }
            event = hub.next() => event,
        };
        let Ok(event) = event else {
            log.push("stopped", "the SHIP hub stopped");
            return;
        };
        let now = hub.now();
        let mut reports = Vec::new();
        match event {
            HubEvent::TrustRequested { peer, .. } => {
                let ski = peer.ski;
                // A pinned SKI is approved by the hub without asking; only an
                // unknown peer is asked about, and only the first is taken.
                if let Some(expected) = pinned.or(accepted_first) {
                    log.push(
                        "untrusted",
                        format!("{ski} refused; the box trusts {expected}"),
                    );
                    status.send_modify(|s| {
                        s.failure = Some(format!(
                            "the HEMS presented SKI {ski}, the box trusts {expected}"
                        ));
                    });
                    hub.refuse(ski);
                } else {
                    accepted_first = Some(ski);
                    log.push("trusted", format!("{ski} (the first peer)"));
                    hub.approve(ski);
                }
            }
            HubEvent::Connected { ski, .. } => {
                log.push("connected", ski.to_string());
                if let Some(address) = target {
                    let _ = hub.remember(ski, address);
                }
                status.send_modify(|s| {
                    s.connected = true;
                    s.peer = Some(ski.to_string());
                    s.failure = None;
                });
            }
            HubEvent::HandshakeFailed { error, ski, .. } => {
                let why = match ski {
                    Some(ski) => format!("{error} (peer {ski})"),
                    None => error.to_string(),
                };
                log.push("handshake-failed", why.clone());
                status.send_modify(|s| {
                    if s.failure.is_none() || ski.is_none() {
                        s.failure = Some(why);
                    }
                });
            }
            HubEvent::Disconnected { ski, reason } => {
                log.push("disconnected", format!("{ski}: {reason:?}"));
                device = None;
                status.send_modify(|s| {
                    s.connected = false;
                    s.ready = false;
                });
                for (_, reply) in waiting.drain(..) {
                    let _ = reply.send(Answer::NotReady);
                }
            }
            HubEvent::PeerDiscovered { device: found, .. } => {
                if let Some(peer) = hub
                    .engine()
                    .peer(&found)
                    .and_then(|remote| limitation::locate(remote, lpc::DIRECTION))
                {
                    guard.attach(hub.engine_mut(), peer, now);
                    log.push("discovered", "a Controllable System for LPC");
                } else {
                    log.push("discovered", "no Controllable System for LPC on this peer");
                }
            }
            HubEvent::Spine(event) => {
                if let SpineEvent::ResultReceived { request, error } = &event
                    && let Some(pending) = failsafe.as_mut()
                    && let Some(i) = pending.counters.iter().position(|c| c == request)
                {
                    pending.errors[i] = Some(error.number());
                    if let [Some(a), Some(b)] = pending.errors {
                        log.push("failsafe-answered", format!("limit {a}, duration {b}"));
                        if let Some(done) = failsafe.take() {
                            let _ = done.reply.send(FailsafeAnswer::Answered(a, b));
                        }
                    }
                }
                reports.extend(guard.handle_event(hub.engine_mut(), &event, now));
            }
            HubEvent::Tick => reports = guard.handle_timeout(hub.engine_mut(), now),
            _ => {}
        }
        for report in reports {
            match report {
                GuardEvent::Ready { device: ready } => {
                    log.push("ready", "the Controllable System is bound");
                    device = Some(ready);
                    status.send_modify(|s| s.ready = true);
                }
                GuardEvent::LimitAccepted { limit, .. } => {
                    log.push(
                        "limit-accepted",
                        if limit.is_active {
                            format!("{} W", limit.watts())
                        } else {
                            "deactivated".into()
                        },
                    );
                    answer(
                        &mut waiting,
                        |w| w.is_active == limit.is_active,
                        &Answer::Accepted(limit),
                    );
                }
                GuardEvent::LimitRefused { limit, error, .. } => {
                    log.push("limit-refused", format!("error {}", error.number()));
                    answer(
                        &mut waiting,
                        |w| w.is_active == limit.is_active,
                        &Answer::Refused(error.number()),
                    );
                }
                GuardEvent::PeerUnresponsive {
                    outstanding: Unanswered::Limit,
                    ..
                } => {
                    log.push("unresponsive", "a limit write went unanswered");
                    answer(&mut waiting, |_| true, &Answer::Unresponsive);
                }
                GuardEvent::PeerUnresponsive { outstanding, .. } => {
                    log.push("unresponsive", format!("{outstanding:?}"));
                }
                GuardEvent::PeerHeartbeatLost { .. } => {
                    log.push("heartbeat-lost", "the household's heartbeat stopped");
                }
                GuardEvent::LimitUnavailable { .. } => {
                    log.push("limit-unavailable", "the household lists no writable limit");
                }
                _ => {}
            }
        }
    }
}

/// Answer the oldest waiting limit that `matches`.
fn answer(
    waiting: &mut Vec<(LimitWrite, oneshot::Sender<Answer>)>,
    matches: impl Fn(&LimitWrite) -> bool,
    answer: &Answer,
) {
    if let Some(i) = waiting.iter().position(|(w, _)| matches(w)) {
        let (_, reply) = waiting.remove(i);
        let _ = reply.send(answer.clone());
    }
}
