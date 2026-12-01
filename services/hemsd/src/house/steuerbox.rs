//! The network operator's box: an EEBUS Energy Guard that dials the household
//! and writes the reference day's § 14a reduction at the reference day's time.
//!
//! The same `EnergyGuardActor` `eebus` ships in its own Steuerbox example; what
//! is added here is the schedule, a [`Limit`] the box writes through
//! `flexibility`'s EEBUS converter.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eebus::cert::{self, CertParams, Identity};
use eebus::model::{DeviceType, EntityType};
use eebus::runtime::{Hub, HubEvent, Node, TrustStore};
use eebus::spine::{Engine, LocalDevice, LocalEntity};
use eebus::tls::ShipTls;
use eebus::usecases::limitation::{self, EnergyGuardActor, GuardEvent, LimitWrite};
use eebus::usecases::lpc;
use flexibility::Limit;
use flexibility::jiff::Timestamp;
use time::OffsetDateTime;
use tokio::sync::watch;

use super::Clock;

const SHIP_ID: &str = "n:hems-house_Steuerbox-1";

/// What the Steuerbox has seen of the household so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Seen {
    /// The SHIP session is up.
    pub connected: bool,
    /// The last limit the household acknowledged, watts.
    pub accepted_w: Option<f64>,
}

/// The Steuerbox's certificate and key, kept in `path` so its SKI — which the
/// box's configuration names — survives a restart of the house.
///
/// # Errors
/// Where the file cannot be read, parsed or written.
pub fn identity(path: Option<&std::path::Path>) -> anyhow::Result<Identity> {
    use anyhow::Context as _;
    use std::io::{ErrorKind, Write as _};

    let issue = || {
        cert::self_signed(CertParams::new(SHIP_ID))
            .map_err(|e| anyhow::anyhow!("the Steuerbox certificate: {e}"))
    };
    let Some(path) = path else {
        return issue();
    };
    let read = || -> anyhow::Result<Option<Identity>> {
        use std::io::Read as _;
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shared_permissions = file.metadata()?.permissions().mode() & 0o077;
            anyhow::ensure!(
                shared_permissions == 0,
                "the Steuerbox identity must be readable only by its owner"
            );
        }
        let mut pem = String::new();
        file.read_to_string(&mut pem)?;
        let key = pem
            .find("-----BEGIN PRIVATE KEY-----")
            .context("missing Steuerbox private key")?;
        let (certificate, key) = pem.split_at(key);
        Identity::from_pem(certificate, key)
            .map(Some)
            .map_err(|e| anyhow::anyhow!("invalid Steuerbox identity: {e}"))
    };
    if let Some(kept) = read().with_context(|| path.display().to_string())? {
        return Ok(kept);
    }
    let fresh = issue()?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut pending = tempfile::NamedTempFile::new_in(parent)?;
    write!(pending, "{}{}", fresh.certificate_pem(), fresh.key_pem())?;
    pending.as_file().sync_all()?;
    match pending.persist_noclobber(path) {
        Ok(_) => Ok(fresh),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            read()?.context("the concurrently created Steuerbox identity is unavailable")
        }
        Err(e) => Err(e.error.into()),
    }
}

fn guard() -> (Engine, EnergyGuardActor) {
    let mut device = LocalDevice::new(
        "n:hems-house",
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

/// The instant `at`, for `flexibility`, which counts in `jiff`. Both crates span
/// the years ±9999, so the fallback is unreachable for a reference day.
pub(super) fn instant(at: OffsetDateTime) -> Timestamp {
    Timestamp::from_nanosecond(at.unix_timestamp_nanos()).unwrap_or(Timestamp::MIN)
}

/// What the grid requires at `now`: the reduction while it is in force, for
/// what is left of it, and no limit outside it.
fn required(reduction: Option<&Limit>, now: OffsetDateTime) -> LimitWrite {
    let now = instant(now);
    match reduction {
        Some(limit) if limit.window().from() <= now && now < limit.window().until() => {
            match flexibility::eebus::write(limit, now) {
                Ok((_, write)) => write,
                Err(error) => {
                    tracing::warn!(%error, "the Steuerbox cannot write its reduction");
                    LimitWrite::deactivated()
                }
            }
        }
        _ => LimitWrite::deactivated(),
    }
}

/// Dial `household`, trust it, and hold it to `reduction` until `silenced` —
/// after which the box goes quiet, heartbeat included.
pub(super) async fn run(
    identity: Identity,
    household: SocketAddr,
    reduction: Option<Limit>,
    clock: Clock,
    seen: watch::Sender<Seen>,
    silenced: Arc<AtomicBool>,
) {
    let (engine, mut guard) = guard();
    let node = Node::new(SHIP_ID, ShipTls::new(identity), TrustStore::new());
    let mut hub = Hub::new(node, engine);
    let mut connected = false;
    let mut attached = None;
    let mut written: Option<bool> = None;
    let mut redial = core::time::Duration::ZERO;

    loop {
        if silenced.load(Ordering::Relaxed) {
            return;
        }
        let now = hub.now();
        if !connected && now >= redial {
            hub.dial(household);
            redial = now + core::time::Duration::from_secs(3);
        }
        hub.wake_at(guard.poll_timeout());
        hub.wake_at(now + core::time::Duration::from_secs(1));

        let Ok(event) = hub.next().await else {
            tracing::error!("the Steuerbox's hub stopped");
            return;
        };
        let now = hub.now();
        let mut reports = Vec::new();
        match event {
            // A simulator trusts the one household it was pointed at.
            HubEvent::TrustRequested { peer, .. } => hub.approve(peer.ski),
            HubEvent::Connected { ski, .. } => {
                connected = true;
                let _ = hub.remember(ski, household);
                seen.send_modify(|s| s.connected = true);
                tracing::info!("the Steuerbox is connected to the household");
            }
            HubEvent::Disconnected { .. } => {
                connected = false;
                attached = None;
                written = None;
                seen.send_modify(|s| s.connected = false);
            }
            HubEvent::PeerDiscovered { device, .. } => {
                if let Some(peer) = hub
                    .engine()
                    .peer(&device)
                    .and_then(|remote| limitation::locate(remote, lpc::DIRECTION))
                {
                    guard.attach(hub.engine_mut(), peer, now);
                    attached = Some(device);
                    written = None;
                }
            }
            HubEvent::Spine(event) => {
                reports.extend(guard.handle_event(hub.engine_mut(), &event, now));
            }
            HubEvent::Tick => reports = guard.handle_timeout(hub.engine_mut(), now),
            _ => {}
        }

        // Write on each edge of the reduction, and once after every (re)attach.
        let limit = required(reduction.as_ref(), clock.now());
        if let Some(device) = &attached
            && written != Some(limit.is_active)
        {
            match guard.require(device, Some(limit), now) {
                Ok(()) => written = Some(limit.is_active),
                Err(error) => tracing::warn!(%error, "the Steuerbox refused its own limit"),
            }
        }

        for report in reports {
            if let GuardEvent::LimitAccepted { limit, .. } = report {
                tracing::info!(
                    watts = limit.watts(),
                    active = limit.is_active,
                    "limit accepted"
                );
                seen.send_modify(|s| s.accepted_w = limit.is_active.then_some(limit.watts()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_identity_keeps_its_ski_and_is_the_owners_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identity.pem");
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        identity(Some(&path)).unwrap().ski.to_string()
                    })
                })
                .collect();
            let ids: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert!(ids.windows(2).all(|pair| pair[0] == pair[1]));
        });
        let first = identity(Some(&path)).unwrap();
        let again = identity(Some(&path)).expect("read back");
        assert_eq!(
            first.ski, again.ski,
            "the SKI the box's configuration names"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("written")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(identity(Some(&path)).is_err());
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(identity(Some(&path)).unwrap().ski, first.ski);
        }
        std::fs::write(&path, "incomplete credential").unwrap();
        assert!(identity(Some(&path)).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "incomplete credential"
        );
    }

    #[test]
    fn the_limit_is_written_for_what_is_left_of_the_reduction() {
        use time::macros::datetime;
        let from = datetime!(2026-01-15 17:00 UTC);
        let until = datetime!(2026-01-15 18:30 UTC);
        let teatime = Limit::consumption_cap(
            flexibility::Window::new(instant(from), instant(until)).unwrap(),
            flexibility::kw!(4.2),
            flexibility::Provenance::new("steuerbox", "§ 14a", instant(from)),
        );
        assert!(!required(Some(&teatime), datetime!(2026-01-15 16:00 UTC)).is_active);
        let during = required(Some(&teatime), datetime!(2026-01-15 18:00 UTC));
        assert!(during.is_active);
        assert_eq!(during.watts(), 4_200.0);
        assert_eq!(during.duration, Some(core::time::Duration::from_mins(30)));
        assert!(!required(Some(&teatime), until).is_active);
        assert!(!required(None, datetime!(2026-01-15 18:00 UTC)).is_active);
    }
}
