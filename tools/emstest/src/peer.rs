//! A Controllable System for the kit's own tests: what a HEMS's § 14a side is
//! on the wire, from `eebus`'s actor, with a policy the test sets.
//!
//! Private API. It lets the suite prove the box against an independent
//! implementation of the other end, in the wheel users install, without a HEMS.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use eebus::cert::Identity;
use eebus::model::{DeviceType, EntityType};
use eebus::runtime::{Hub, HubEvent, Node, TrustStore};
use eebus::ship::Ski;
use eebus::spine::{Engine, LocalDevice, LocalEntity};
use eebus::tls::ShipTls;
use eebus::usecases::limitation::{
    self, ControllableSystem, ControllableSystemActor, CsConfig, CsEvent, CsFeatures,
    LocalDecision, RejectReason,
};
use eebus::usecases::lpc;
use tokio::sync::mpsc;

/// What the peer has seen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    /// A SHIP session is up.
    pub connected: bool,
    /// The last limit it accepted: active, watts.
    pub limit: Option<(bool, f64)>,
    /// How many limits it refused.
    pub refused: u32,
}

/// What the test asks of the peer.
pub enum Command {
    /// Dial a box here.
    Dial(SocketAddr),
    /// Stop.
    Stop,
}

/// The running peer.
pub struct Peer {
    /// Commands.
    pub commands: mpsc::UnboundedSender<Command>,
    /// What it saw.
    pub seen: Arc<Mutex<Seen>>,
    /// Its SKI.
    pub ski: Ski,
    /// Where it listens.
    pub address: SocketAddr,
}

/// Start a peer listening on `listen`, trusting `trust` (or the first peer),
/// refusing every active limit below `refuse_below` watts.
///
/// # Errors
/// The port cannot be bound.
#[allow(clippy::too_many_lines)] // one actor: its setup, then the loop it runs
pub async fn start(
    identity: Identity,
    listen: SocketAddr,
    trust: Option<Ski>,
    refuse_below: f64,
) -> Result<Peer, String> {
    let ski = identity.ski;
    let store = TrustStore::new();
    if let Some(ski) = trust {
        store.trust(ski);
    }
    let mut device = LocalDevice::new(
        "n:emstest-peer",
        "HEMS-1",
        DeviceType::EnergyManagementSystem,
    )
    .map_err(|e| e.to_string())?;
    device
        .add_entity(
            LocalEntity::new([1], EntityType::CEM)
                .with_feature(limitation::load_control_feature(1))
                .with_feature(limitation::device_configuration_feature(2))
                .with_feature(limitation::device_diagnosis_feature(3))
                .with_feature(limitation::device_diagnosis_client_feature(4)),
        )
        .map_err(|e| e.to_string())?;
    let mut engine = Engine::new(device);
    engine.add_use_case([1], 1, &lpc::CONTROLLABLE_SYSTEM);
    let features = CsFeatures {
        load_control: engine.device().address_of(&[1], 1),
        device_configuration: engine.device().address_of(&[1], 2),
        device_diagnosis: engine.device().address_of(&[1], 3),
        device_diagnosis_client: engine.device().address_of(&[1], 4),
    };
    let mut hub = Hub::new(
        Node::new("n:emstest-peer_HEMS-1", ShipTls::new(identity), store),
        engine,
    );
    let now = hub.now();
    let system = ControllableSystem::new(
        CsConfig::new(4_200.0, core::time::Duration::from_secs(7_200)),
        now,
    )
    .map_err(|e| e.to_string())?;
    let mut actor = ControllableSystemActor::builder(features)
        .serving(lpc::DIRECTION, system)
        .install(hub.engine_mut(), now)
        .map_err(|e| e.to_string())?;
    let address = hub.listen(listen).await.map_err(|e| e.to_string())?;
    let (commands, mut inbox) = mpsc::unbounded_channel();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let shared = Arc::clone(&seen);
    let first = trust.is_none();
    tokio::spawn(async move {
        let mut approved = false;
        loop {
            hub.wake_at(actor.poll_timeout());
            let event = tokio::select! {
                command = inbox.recv() => match command {
                    Some(Command::Dial(address)) => { hub.dial(address); continue; }
                    Some(Command::Stop) | None => return,
                },
                event = hub.next() => event,
            };
            let Ok(event) = event else { return };
            let now = hub.now();
            let mut decided = Vec::new();
            match event {
                HubEvent::TrustRequested { peer, .. } if first && !approved => {
                    approved = true;
                    hub.approve(peer.ski);
                }
                HubEvent::TrustRequested { peer, .. } => hub.refuse(peer.ski),
                HubEvent::Connected { .. } => {
                    shared
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .connected = true;
                }
                HubEvent::Disconnected { .. } => {
                    shared
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .connected = false;
                }
                HubEvent::Spine(event) => {
                    decided = actor.handle_event_with(hub.engine_mut(), &event, now, |_, write| {
                        if write.is_active && write.watts() < refuse_below {
                            LocalDecision::Reject(RejectReason::SelfProtection)
                        } else {
                            LocalDecision::Apply
                        }
                    });
                }
                HubEvent::Tick => decided = actor.handle_timeout(hub.engine_mut(), now),
                _ => {}
            }
            for event in decided {
                let CsEvent::LimitDecided { write, outcome, .. } = event else {
                    continue;
                };
                let mut seen = shared.lock().unwrap_or_else(PoisonError::into_inner);
                if outcome.is_accepted() {
                    seen.limit = Some((write.is_active, write.watts()));
                } else {
                    seen.refused += 1;
                }
            }
        }
    });
    Ok(Peer {
        commands,
        seen,
        ski,
        address,
    })
}
