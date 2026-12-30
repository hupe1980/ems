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
use eebus::spine::{Engine, LocalDevice, LocalEntity};
use eebus::tls::ShipTls;
use eebus::usecases::limitation::{
    self, Direction, EnergyGuardActor, Failsafe, FailsafeValue, FailsafeValues, GuardEvent, Hold,
    LimitWrite, NextWrite, Unanswered,
};
use eebus::usecases::{lpc, lpp};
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
    /// The guard holds the write past the caller's deadline: it goes out in
    /// this many seconds, for this reason. The requirement stands.
    Held(f64, Hold),
}

/// What became of the failsafe values.
#[derive(Debug, Clone, PartialEq)]
pub enum FailsafeAnswer {
    /// Both values are in force on the household: acknowledged or reported.
    InForce,
    /// The household refused one value with this SPINE error number.
    Refused(FailsafeValue, u32),
    /// The household describes no failsafe keys.
    Unavailable,
    /// A failsafe write went unanswered through SPINE's whole escalation.
    Unresponsive,
    /// No limit has been acknowledged this session. The guard writes the
    /// failsafe values after one (implementation guide §2.11); the
    /// requirement stands.
    AwaitingLimit,
    /// The guard holds a changed value past the caller's deadline: it goes
    /// out in this many seconds, for this reason. The requirement stands.
    Held(f64, Hold),
    /// No Controllable System to write to.
    NotReady,
}

/// A request from the test.
pub enum Command {
    /// Dial the household here, and again whenever the session drops.
    Dial(SocketAddr),
    /// Listen for the household here; answers the address bound.
    Listen(SocketAddr, oneshot::Sender<Result<SocketAddr, String>>),
    /// Write a limit (active, or deactivated to clear one); the deadline is
    /// how long the caller waits for it.
    Limit(LimitWrite, core::time::Duration, oneshot::Sender<Answer>),
    /// Require the failsafe values; the deadline is how long the caller waits.
    Failsafe(
        Failsafe,
        core::time::Duration,
        oneshot::Sender<FailsafeAnswer>,
    ),
    /// When the limit last required goes out: `None` when nothing holds it.
    NextWrite(oneshot::Sender<Option<(f64, Hold)>>),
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
    /// Start the box's task on the current runtime. With `feed_in` the box is
    /// the Energy Guard of LPP as well as of LPC, as one that also serves § 9
    /// EEG is; it never limits the feed-in itself.
    #[must_use]
    pub fn start(identity: Identity, trust: Trust, feed_in: bool) -> Self {
        let ski = identity.ski;
        let (commands, inbox) = mpsc::unbounded_channel();
        let (status, watcher) = watch::channel(Status::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(run(
            identity,
            trust,
            feed_in,
            inbox,
            status,
            Arc::clone(&events),
        ));
        Self {
            commands,
            status: watcher,
            events,
            ski,
        }
    }
}

/// The failsafe values the box writes on commissioning: the § 14a minimum of one
/// controllable device `[BK6-22-300 A1 4.5.2]` for the shortest Failsafe Duration
/// Minimum `[LPC-922]`. A test that requires other values overrides them.
fn opening_failsafe() -> FailsafeValues {
    FailsafeValues::new(core::time::Duration::from_hours(2)).consumption(4_200)
}

/// `wanted` as the values the guard requires of the consumption direction.
fn consumption_values(wanted: Failsafe) -> FailsafeValues {
    FailsafeValues::new(wanted.duration_minimum).consumption(wanted.limit)
}

fn guard(feed_in: bool) -> (Engine, EnergyGuardActor) {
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
    let mut failsafe = opening_failsafe();
    if feed_in {
        engine.add_use_case([1], 1, &lpp::ENERGY_GUARD);
        failsafe = failsafe.production(0);
    }
    let actor = EnergyGuardActor::new(client, diagnosis, failsafe, core::time::Duration::ZERO)
        .expect("the opening failsafe values are in range");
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

/// Failsafe values required and not yet in force.
struct PendingFailsafe {
    wanted: Failsafe,
    reply: oneshot::Sender<FailsafeAnswer>,
}

/// What holds the peer's next limit write, and for how many seconds more.
fn held(
    guard: &EnergyGuardActor,
    peer: &eebus::model::AddressDevice,
    now: core::time::Duration,
) -> Option<(f64, Hold)> {
    match guard.next_limit_write(peer, Direction::Consumption, now) {
        NextWrite::Held { until, by } => Some((until.saturating_sub(now).as_secs_f64(), by)),
        _ => None,
    }
}

/// Whether a limit write to the peer is in flight, or goes out within `deadline`.
fn opening_limit_underway(
    guard: &EnergyGuardActor,
    peer: &eebus::model::AddressDevice,
    now: core::time::Duration,
    deadline: core::time::Duration,
) -> bool {
    match guard.next_limit_write(peer, Direction::Consumption, now) {
        NextWrite::AwaitingAnswer | NextWrite::Due => true,
        NextWrite::Held { until, .. } => until.saturating_sub(now) <= deadline,
        _ => false,
    }
}

/// Whether a failsafe value still waits for the session's first acknowledged limit.
fn awaiting_limit(
    guard: &EnergyGuardActor,
    peer: &eebus::model::AddressDevice,
    now: core::time::Duration,
) -> bool {
    let next = guard.next_failsafe_write(peer, Direction::Consumption, now);
    [next.limit, next.duration_minimum].contains(&NextWrite::AwaitingLimit)
}

#[expect(clippy::too_many_lines, reason = "one event loop, read top to bottom")]
async fn run(
    identity: Identity,
    trust: Trust,
    feed_in: bool,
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
    let (engine, mut guard) = guard(feed_in);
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
                    Command::Limit(limit, deadline, reply) => {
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
                        if guard.require(&peer, Direction::Consumption, Some(limit)).is_err() {
                            let _ = reply.send(Answer::Refused(u32::MAX));
                            continue;
                        }
                        // The guard's own decision, so the refusal backoff and
                        // the subscription grace count as well as §2.10.
                        if let Some((seconds, by)) = held(&guard, &peer, now)
                            && seconds > deadline.as_secs_f64()
                        {
                            log.push("limit-held", format!("{by:?}, {seconds:.0} s"));
                            let _ = reply.send(Answer::Held(seconds, by));
                            continue;
                        }
                        waiting.push((limit, reply));
                    }
                    Command::Failsafe(wanted, deadline, reply) => {
                        let Some(peer) = device.clone() else {
                            let _ = reply.send(FailsafeAnswer::NotReady);
                            continue;
                        };
                        if guard.require_failsafe(&peer, consumption_values(wanted)).is_err() {
                            let _ = reply.send(FailsafeAnswer::Unavailable);
                            continue;
                        }
                        log.push("failsafe-required", wanted.to_string());
                        // A value already in force is not written again, so
                        // its answer is the state, not a write's result.
                        if guard.applied_failsafe(&peer, Direction::Consumption) == Some(wanted) {
                            let _ = reply.send(FailsafeAnswer::InForce);
                            continue;
                        }
                        // The guard's own schedule: what waits for a limit
                        // (§2.11) or a value's five minutes (§2.10) is said now
                        // rather than timed out.
                        let next = guard.next_failsafe_write(&peer, Direction::Consumption, now);
                        let schedule = [next.limit, next.duration_minimum];
                        // The guard sends its opening limit itself (§2.11); while
                        // that write is due or in flight, the values follow it.
                        if schedule.contains(&NextWrite::AwaitingLimit)
                            && !opening_limit_underway(&guard, &peer, now, deadline)
                        {
                            log.push("failsafe-held", "awaiting an acknowledged limit");
                            let _ = reply.send(FailsafeAnswer::AwaitingLimit);
                            continue;
                        }
                        let longest = schedule
                            .iter()
                            .filter_map(|n| match *n {
                                NextWrite::Held { until, by } => {
                                    Some((until.saturating_sub(now).as_secs_f64(), by))
                                }
                                _ => None,
                            })
                            .max_by(|a, b| a.0.total_cmp(&b.0));
                        if let Some((seconds, by)) = longest
                            && seconds > deadline.as_secs_f64()
                        {
                            log.push("failsafe-held", format!("{by:?}, {seconds:.0} s"));
                            let _ = reply.send(FailsafeAnswer::Held(seconds, by));
                            continue;
                        }
                        failsafe = Some(PendingFailsafe { wanted, reply });
                    }
                    Command::NextWrite(reply) => {
                        let _ = reply.send(device.as_ref().and_then(|peer| held(&guard, peer, now)));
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
                if let Some(pending) = failsafe.take() {
                    let _ = pending.reply.send(FailsafeAnswer::NotReady);
                }
            }
            HubEvent::PeerDiscovered { device: found, .. } => {
                for (direction, name) in [(lpc::DIRECTION, "LPC"), (lpp::DIRECTION, "LPP")] {
                    if direction == lpp::DIRECTION && !feed_in {
                        continue;
                    }
                    let Some(peer) = hub
                        .engine()
                        .peer(&found)
                        .and_then(|remote| limitation::locate(remote, direction))
                    else {
                        log.push(
                            "discovered",
                            format!("no Controllable System for {name} on this peer"),
                        );
                        continue;
                    };
                    match guard.attach(hub.engine_mut(), peer, now) {
                        Ok(()) => {
                            log.push("discovered", format!("a Controllable System for {name}"));
                        }
                        Err(error) => log.push("discovered", format!("not served: {error}")),
                    }
                }
            }
            HubEvent::Spine(event) => {
                reports.extend(guard.handle_event(hub.engine_mut(), &event, now));
            }
            HubEvent::Tick => reports = guard.handle_timeout(hub.engine_mut(), now),
            _ => {}
        }
        for report in reports {
            // The test speaks about consumption alone; what the feed-in side
            // reports is evidence, never an answer.
            if report.direction() == lpp::DIRECTION {
                if let Some(said) = feed_in_report(&report) {
                    log.push("feed-in", said);
                }
                continue;
            }
            match report {
                GuardEvent::Ready { device: ready, .. } => {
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
                    // Values waiting on the opening limit wait for nothing now.
                    if let (Some(pending), Some(peer)) = (&failsafe, &device)
                        && awaiting_limit(&guard, peer, now)
                        && guard.applied_failsafe(peer, Direction::Consumption)
                            != Some(pending.wanted)
                    {
                        settle(&mut failsafe, FailsafeAnswer::AwaitingLimit);
                    }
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
                GuardEvent::PeerUnresponsive {
                    outstanding: Unanswered::Failsafe,
                    ..
                } => {
                    log.push("unresponsive", "a failsafe write went unanswered");
                    settle(&mut failsafe, FailsafeAnswer::Unresponsive);
                }
                GuardEvent::PeerUnresponsive { outstanding, .. } => {
                    log.push("unresponsive", format!("{outstanding:?}"));
                }
                GuardEvent::FailsafeAccepted { value, .. } => {
                    log.push("failsafe-accepted", value.to_string());
                }
                GuardEvent::FailsafeRefused { value, error, .. } => {
                    log.push(
                        "failsafe-refused",
                        format!("{value}: error {}", error.number()),
                    );
                    settle(
                        &mut failsafe,
                        FailsafeAnswer::Refused(value, error.number()),
                    );
                }
                GuardEvent::FailsafeUnavailable { .. } => {
                    log.push(
                        "failsafe-unavailable",
                        "the household describes no failsafe keys",
                    );
                    settle(&mut failsafe, FailsafeAnswer::Unavailable);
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
        if let (Some(pending), Some(peer)) = (&failsafe, &device)
            && guard.applied_failsafe(peer, Direction::Consumption) == Some(pending.wanted)
        {
            settle(&mut failsafe, FailsafeAnswer::InForce);
        }
    }
}

/// What the LPP side reported, in words.
fn feed_in_report(report: &GuardEvent) -> Option<String> {
    Some(match report {
        GuardEvent::Ready { .. } => "the Controllable System is bound".into(),
        GuardEvent::LimitAccepted { .. } => "limit accepted".into(),
        GuardEvent::LimitRefused { error, .. } => {
            format!("limit refused: error {}", error.number())
        }
        GuardEvent::FailsafeAccepted { value, .. } => format!("failsafe accepted: {value}"),
        GuardEvent::FailsafeRefused { value, error, .. } => {
            format!("failsafe refused: {value}: error {}", error.number())
        }
        GuardEvent::PeerUnresponsive { outstanding, .. } => format!("unanswered: {outstanding:?}"),
        GuardEvent::PeerHeartbeatLost { .. } => "the household's heartbeat stopped".into(),
        _ => return None,
    })
}

/// Answer the failsafe values waiting, if any.
fn settle(pending: &mut Option<PendingFailsafe>, answer: FailsafeAnswer) {
    if let Some(pending) = pending.take() {
        let _ = pending.reply.send(answer);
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
