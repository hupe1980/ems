//! A network operator's Steuerbox limits the household, over a real socket.
//!
//! This is the last seam. `crates/ems-drv/tests/eebus_spine.rs` proves the
//! protocol with the datagrams moved by hand; this one puts TCP, TLS 1.2 with
//! mutual authentication, a WebSocket upgrade and the SHIP handshake underneath
//! and runs `hemsd`'s own listener on top — so what is being asserted is that a
//! § 14a reduction reaches the guard of a running box.
//!
//! The Energy Guard here is `eebus`'s own actor, which is what a certifiable
//! Steuerbox is: writing a second one for the test would test the second one.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eebus::model::{DeviceType, EntityType};
use eebus::runtime::{Hub, HubEvent, Node, TrustStore, TrustedPeer};
use eebus::spine::{Engine, LocalDevice, LocalEntity};
use eebus::tls::ShipTls;
use eebus::usecases::limitation::{
    self, Direction, EnergyGuardActor, FailsafeValue, FailsafeValues, GuardEvent, LimitWrite,
};
use eebus::usecases::lpc;
use ems_core::prelude::{AssetId, Power};
use ems_service::Shutdown;
use hemsd::drivers::{Attached, DriverId, Registry};
use tokio::sync::Mutex;

/// The household's own § 14a driver, in a registry, as `hemsd run` builds it.
/// Settings that announce nothing.
///
/// Two reasons, and the second is the one that would bite: a `cargo test` that
/// registered a `_ship._tcp` service on the developer's own network is a side
/// effect nobody asked for, and two tests running at once would both announce
/// under the same instance name.
fn quiet() -> hemsd::runtime::ship::ShipSettings {
    hemsd::runtime::ship::ShipSettings {
        announce: false,
        ..hemsd::runtime::ship::ShipSettings::default()
    }
}

fn household() -> (Arc<Mutex<Registry>>, DriverId, AssetId, hemsd::Household) {
    let household = hemsd::Household::build(&hemsd::HouseholdConfig::default())
        .expect("the reference household");
    let asset = AssetId::new("netzanschluss").expect("a valid identifier");
    let mut registry = Registry::new();
    let driver = registry
        .register(
            Box::new(ems_drv::eebus::Lpc::new(
                asset.clone(),
                ems_drv::eebus::Use::Lpc,
                // The household's own § 14a minimum, not a vendor default.
                Power::from_kw(10.5),
                std::time::Duration::from_secs(2 * 3600),
                time::OffsetDateTime::now_utc(),
            )),
            &household.site,
        )
        .expect("a grid driver speaks for the connection point");
    (Arc::new(Mutex::new(registry)), driver, asset, household)
}

/// The network operator's box: an Energy Guard on a `GridGuard` entity, writing
/// the household's own declared failsafe values on commissioning.
fn steuerbox() -> (Engine, EnergyGuardActor) {
    steuerbox_with(
        FailsafeValues::new(core::time::Duration::from_secs(2 * 3600)).consumption(10_500),
    )
}

/// The same box with the failsafe values `failsafe`.
fn steuerbox_with(failsafe: FailsafeValues) -> (Engine, EnergyGuardActor) {
    let mut device = LocalDevice::new("n:dso", "Steuerbox-1", DeviceType::ElectricitySupplySystem)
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
    let actor = EnergyGuardActor::new(client, diagnosis, failsafe, core::time::Duration::ZERO)
        .expect("in-range failsafe values");
    (engine, actor)
}

#[tokio::test]
async fn a_steuerbox_over_tls_reduces_a_running_household() {
    let (registry, driver, asset, _household) = household();

    // ── The box, as `hemsd run` starts it ───────────────────────────────────
    //
    // No store, so the identity is fresh — which is the case the daemon warns
    // about and is exactly right here: what matters is that the SKI it produces
    // is the one the Steuerbox has to trust.
    let settings = hemsd::runtime::ship::ShipSettings {
        listen: Some("127.0.0.1:0".into()),
        ..hemsd::runtime::ship::ShipSettings::default()
    };
    let (node, box_ski, _key) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("a box can always make itself an identity");
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");

    // ── Commissioning: the installer approves each end to the other ─────────
    let guard_trust = TrustStore::new();
    let guard_node = Node::new(
        "n:dso_Steuerbox-1",
        ShipTls::new(
            eebus::cert::self_signed(eebus::cert::CertParams::new("n:dso_Steuerbox-1"))
                .expect("a certificate"),
        ),
        guard_trust.clone(),
    );
    guard_trust.remember(TrustedPeer::new(box_ski));
    node.trust_store()
        .remember(TrustedPeer::new(guard_node.ski()));

    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::ship::run(
        Arc::new(node),
        listener,
        Arc::clone(&registry),
        Attached {
            driver,
            asset: asset.clone(),
        },
        // No announcement: the test dials a port it already knows, and a box
        // that registered itself on the developer's own network for the length
        // of a `cargo test` is a side effect nobody asked for.
        quiet(),
        BTreeSet::new(),
        ems_service::Health::new(),
        signal,
    ));

    // ── The Steuerbox dials, discovers, binds and writes 4,2 kW ─────────────
    let (engine, mut guard) = steuerbox();
    let mut hub = Hub::new(guard_node, engine);
    // `dial` is a request rather than a round trip since `eebus` 0.4: the hub
    // owns the connection and says so with `HubEvent::Connected`, which is also
    // where the negotiated SHIP version arrives. Bounded, because an unanswered
    // handshake is a defect and a test that waits for ever reports it as a hang
    // rather than a failure.
    hub.dial(address);
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            match hub.next().await.expect("the hub keeps running") {
                HubEvent::Connected { version, .. } => break version,
                HubEvent::HandshakeFailed { error, .. } => {
                    panic!("the SHIP handshake: {error}")
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the handshake has to finish");

    let exchange_started = std::time::Instant::now();
    let mut required = Some(LimitWrite::active(4_200.0));
    let mut accepted = false;
    for _ in 0..256 {
        let now = hub.now();
        let event = match tokio::time::timeout(std::time::Duration::from_secs(10), hub.next()).await
        {
            Ok(Ok(event)) => event,
            _ => break,
        };
        let mut reports = Vec::new();
        match event {
            HubEvent::PeerDiscovered { device, .. } => {
                let remote = hub.engine().peer(&device).expect("the peer just heard");
                let peer = limitation::locate(remote, lpc::DIRECTION)
                    .expect("the household plays the Controllable System");
                guard
                    .attach(hub.engine_mut(), peer, now)
                    .expect("the guard serves consumption");
                if let Some(limit) = required.take() {
                    guard
                        .require(&device, Direction::Consumption, Some(limit))
                        .expect("a finite, non-negative limit");
                }
            }
            HubEvent::Spine(event) => {
                reports.extend(guard.handle_event(hub.engine_mut(), &event, now));
            }
            HubEvent::Tick => reports = guard.handle_timeout(hub.engine_mut(), now),
            HubEvent::Disconnected { .. } => break,
            _ => {}
        }
        for report in reports {
            if let GuardEvent::LimitAccepted { limit, .. } = report {
                assert!((limit.watts() - 4_200.0).abs() < 1.0);
                accepted = true;
            }
        }
        if accepted {
            break;
        }
        hub.wake_at(guard.poll_timeout());
    }

    assert!(
        accepted,
        "the network operator has to get an acknowledgement — under § 14a it is \
         the evidence the reduction was received"
    );

    // ── …and it reaches the guard of the running box ────────────────────────
    //
    // The whole point. Everything above is protocol; this is the number the
    // household is actually held to.
    let mut arrived = None;
    for _ in 0..100 {
        let ceiling = registry
            .lock()
            .await
            .observe(None, time::OffsetDateTime::now_utc())
            .limits
            .steuve_ceiling;
        if ceiling.is_some() && ceiling != Some(Power::from_kw(10.5)) {
            arrived = ceiling;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(registry.lock().await.last_lpc_heartbeat(&asset).is_some());
    assert!(
        exchange_started.elapsed() < limitation::HEARTBEAT_PERIOD,
        "the online guard took more than a heartbeat period to restore its limit"
    );
    trigger.trigger();

    assert_eq!(
        arrived,
        Some(Power::from_kw(4.2)),
        "a limit written by a Steuerbox over TLS has to become the ceiling the \
         guard enforces — this is the seam between `the logic is right` and `the \
         house is managed`"
    );
    assert!(
        !registry
            .lock()
            .await
            .observe(None, time::OffsetDateTime::now_utc())
            .limits
            .in_failsafe,
        "and it has to be recorded as the operator asking rather than as the \
         household restraining itself, because those are different events in \
         the Nachweis of `[A1 7.2]`"
    );
}

#[tokio::test]
async fn an_untrusted_steuerbox_completes_tls_and_is_held_short_of_the_data_phase() {
    // SHIP's whole trust model. A peer nobody has approved *has* to get as far
    // as TLS — that is how its SKI becomes visible to a user at all — and must
    // not be able to write a limit. A box that accepted one would let anybody on
    // the household's network reduce the house.
    let (registry, driver, asset, _household) = household();
    let settings = hemsd::runtime::ship::ShipSettings {
        ship_id: "hems_untrusted-test".into(),
        ..hemsd::runtime::ship::ShipSettings::default()
    };
    let (node, _, _key) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");

    // Nobody is trusted, in either direction.
    let stranger = Node::new(
        "n:dso_Stranger-1",
        ShipTls::new(
            eebus::cert::self_signed(eebus::cert::CertParams::new("n:dso_Stranger-1"))
                .expect("a certificate"),
        ),
        TrustStore::new(),
    );

    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::ship::run(
        Arc::new(node),
        listener,
        Arc::clone(&registry),
        Attached { driver, asset },
        quiet(),
        BTreeSet::new(),
        ems_service::Health::new(),
        signal,
    ));

    let (engine, mut guard) = steuerbox();
    let mut hub = Hub::new(stranger, engine);
    // TLS and the WebSocket succeed; SHIP holds the peer in the pending state —
    // which for an untrusted peer may mean the handshake never completes at all,
    // so this is bounded and either outcome is acceptable. What is *not*
    // acceptable is a limit arriving, and that is what is asserted below.
    hub.dial(address);
    let connected = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match hub.next().await {
                Ok(HubEvent::Connected { .. }) => break true,
                Ok(HubEvent::HandshakeFailed { .. }) | Err(_) => break false,
                Ok(_) => {}
            }
        }
    })
    .await;

    if matches!(connected, Ok(true)) {
        // Give it every chance to get somewhere, then check it did not.
        for _ in 0..32 {
            let now = hub.now();
            match tokio::time::timeout(std::time::Duration::from_millis(200), hub.next()).await {
                Ok(Ok(HubEvent::Spine(event))) => {
                    let _ = guard.handle_event(hub.engine_mut(), &event, now);
                }
                Ok(Ok(HubEvent::Tick)) => {
                    let _ = guard.handle_timeout(hub.engine_mut(), now);
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
    }
    trigger.trigger();

    let limits = registry
        .lock()
        .await
        .observe(None, time::OffsetDateTime::now_utc())
        .limits;
    assert!(
        limits.steuve_ceiling.is_none() || limits.in_failsafe,
        "an unapproved peer must not be able to put a limit on the household: \
         either nothing arrived, or what is in force is the box's own failsafe"
    );
}

/// The TLS handshake of a peer with this client certificate, as the peer sees it
/// end.
async fn handshake(
    config: rustls::ClientConfig,
    address: std::net::SocketAddr,
) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address)?;
        socket.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
        let name = rustls::pki_types::ServerName::from(address.ip());
        let mut session =
            rustls::ClientConnection::new(Arc::new(config), name).map_err(std::io::Error::other)?;
        while session.is_handshaking() {
            session.complete_io(&mut socket)?;
        }
        Ok(())
    })
    .await
    .expect("the handshake thread")
}

/// Evidence for the pairing itself: the SKI of a paired Steuerbox is public — it
/// is in its mDNS record — so a certificate that merely *states* it must not pass
/// for the Steuerbox.
#[tokio::test]
async fn a_certificate_that_states_the_steuerboxs_ski_over_another_key_is_refused() {
    let (registry, driver, asset, _household) = household();
    let settings = hemsd::runtime::ship::ShipSettings {
        ship_id: "hems_impostor-test".into(),
        ..hemsd::runtime::ship::ShipSettings::default()
    };
    let (node, _, _key) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");

    let steuerbox = ShipTls::new(
        eebus::cert::self_signed(eebus::cert::CertParams::new("n:dso_Steuerbox-1"))
            .expect("a certificate"),
    );
    node.trust_store()
        .remember(TrustedPeer::new(steuerbox.ski()));
    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::ship::run(
        Arc::new(node),
        listener,
        Arc::clone(&registry),
        Attached { driver, asset },
        quiet(),
        BTreeSet::new(),
        ems_service::Health::new(),
        signal,
    ));

    let genuine = rustls::ClientConfig::clone(&steuerbox.client_config().expect("a client"));

    // The same client, with a certificate of its own key that states the SKI of
    // the Steuerbox: RFC 5280 § 4.2.1.2, an octet string of the twenty bytes.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a key");
    let mut stated = vec![0x04, 20];
    stated.extend_from_slice(steuerbox.ski().as_bytes());
    let mut params = rcgen::CertificateParams::new(Vec::new()).expect("no names");
    params.custom_extensions = vec![rcgen::CustomExtension::from_oid_content(
        &[2, 5, 29, 14],
        stated,
    )];
    let certificate = params.self_signed(&key).expect("a certificate");
    let signer = rustls::crypto::aws_lc_rs::sign::any_supported_type(
        &rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).expect("PKCS#8"),
    )
    .expect("a signing key");
    let mut impostor = genuine.clone();
    impostor.client_auth_cert_resolver = Arc::new(rustls::sign::SingleCertAndKey::from(
        rustls::sign::CertifiedKey::new(vec![certificate.der().clone()], signer),
    ));

    handshake(genuine, address)
        .await
        .expect("the Steuerbox itself gets through TLS");
    let refused = handshake(impostor, address)
        .await
        .expect_err("another key is not the Steuerbox, whatever its certificate states");
    assert!(
        refused.to_string().contains("alert"),
        "refused by the box, not by a timeout: {refused}"
    );
    trigger.trigger();
}

#[tokio::test]
async fn a_steuerbox_approved_while_it_waits_gets_through_without_a_restart() {
    // The § 14a commissioning failure field reports call the most common one
    // there is, closed from this side. An unapproved peer completes TLS — which
    // *proves* its SKI rather than taking its word — and is held in the SHIP
    // pending state; an approval added while it waits lets that same handshake
    // through. So an installer standing in a cellar reads the SKI off the
    // Steuerbox and approves it, and the session that was already waiting
    // completes.
    //
    // The alternative it replaces is the reason this matters: a static list in a
    // TOML file, edited and then restarted — and a box that restarts loses its
    // § 14a session, its plan and its place in the control period.
    let (registry, driver, asset, _household) = household();
    let settings = hemsd::runtime::ship::ShipSettings {
        ship_id: "hems_pairing-test".into(),
        ..quiet()
    };
    let (node, box_ski, key_pem) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    let node = Arc::new(node);
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");

    let guard_trust = TrustStore::new();
    let guard_node = Node::new(
        "n:dso_Steuerbox-2",
        ShipTls::new(
            eebus::cert::self_signed(eebus::cert::CertParams::new("n:dso_Steuerbox-2"))
                .expect("a certificate"),
        ),
        guard_trust.clone(),
    );
    // The operator's end has been given this box's SKI. This box has *not* been
    // given the operator's, which is the state an installer is actually in.
    guard_trust.remember(TrustedPeer::new(box_ski));
    let guard_ski = guard_node.ski();

    let trust = hemsd::runtime::ship::Trust::new(
        Arc::clone(&node),
        None,
        settings.ship_id.clone(),
        key_pem,
        BTreeSet::new(),
    );
    assert!(
        trust.peers().is_empty(),
        "nobody has been approved yet, which is the whole point"
    );

    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::ship::run(
        node,
        listener,
        Arc::clone(&registry),
        Attached { driver, asset },
        settings,
        BTreeSet::new(),
        ems_service::Health::new(),
        signal,
    ));

    // The Steuerbox dials into a box that does not know it. It is held pending
    // rather than refused — that is what makes an approval possible at all.
    let (engine, _guard) = steuerbox();
    let mut hub = Hub::new(guard_node, engine);
    hub.dial(address);

    // …and while it is waiting, somebody approves it.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    trust
        .approve(
            &guard_ski.to_display_string(),
            time::OffsetDateTime::now_utc(),
        )
        .await
        .expect("a SKI read off the Steuerbox");

    let connected = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            match hub.next().await {
                Ok(HubEvent::Connected { .. }) => break true,
                Ok(HubEvent::HandshakeFailed { .. }) | Err(_) => break false,
                Ok(_) => {}
            }
        }
    })
    .await;

    trigger.trigger();
    assert_eq!(
        connected,
        Ok(true),
        "the handshake that was already waiting completed, with no restart"
    );
    assert_eq!(
        trust.peers(),
        vec![guard_ski.to_display_string()],
        "and the approval is what the box will remember"
    );
}

#[tokio::test]
async fn a_mistyped_ski_is_refused_rather_than_stored() {
    // A SKI is forty hexadecimal characters read off a label by somebody in a
    // cellar. One typed wrongly and stored is a peer that will never connect and
    // nothing anywhere that says why — so it is refused at the point where a
    // person can still fix it.
    let settings = hemsd::runtime::ship::ShipSettings {
        ship_id: "hems_typo-test".into(),
        ..quiet()
    };
    let (node, _ski, key_pem) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    let trust = hemsd::runtime::ship::Trust::new(
        Arc::new(node),
        None,
        settings.ship_id.clone(),
        key_pem,
        BTreeSet::new(),
    );

    let err = trust
        .approve("not a ski", time::OffsetDateTime::now_utc())
        .await
        .expect_err("thirty-nine characters and a space is not a SKI");
    assert!(
        matches!(err, hemsd::runtime::ship::ShipError::NotASki(_)),
        "{err}"
    );
    assert!(trust.peers().is_empty(), "and nothing was stored");
}

#[tokio::test]
async fn a_failsafe_the_operator_writes_survives_the_next_power_cut() {
    // `[LPC-021]` makes the failsafe the operator's to change, and §2.15 of the
    // implementation guide makes accepting the change mandatory — because a
    // device stuck on a factory default cannot protect anything. What that
    // implies, and what this asserts, is that the new value has to outlive the
    // process: the failsafe is precisely what restrains the household when there
    // is *no* session, and a box that came back from a power cut on its own
    // configuration file would have quietly undone the operator's write.
    //
    // That is `ATC_LPC_COM_PT_CSInit_003` on the certification list: the
    // driver's `CsEvent` has to reach something that can write the value down.
    let (registry, driver, asset, _household) = household();
    let store = hemsd::store::Store::in_memory().expect("a store");

    let settings = hemsd::runtime::ship::ShipSettings {
        listen: Some("127.0.0.1:0".into()),
        ..hemsd::runtime::ship::ShipSettings::default()
    };
    let (node, box_ski, _key) =
        hemsd::runtime::ship::identity(&settings, None, time::OffsetDateTime::now_utc())
            .await
            .expect("a box can always make itself an identity");
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");

    let guard_trust = TrustStore::new();
    let guard_node = Node::new(
        "n:dso_Steuerbox-2",
        ShipTls::new(
            eebus::cert::self_signed(eebus::cert::CertParams::new("n:dso_Steuerbox-2"))
                .expect("a certificate"),
        ),
        guard_trust.clone(),
    );
    guard_trust.remember(TrustedPeer::new(box_ski));
    node.trust_store()
        .remember(TrustedPeer::new(guard_node.ski()));

    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::ship::run(
        Arc::new(node),
        listener,
        Arc::clone(&registry),
        Attached {
            driver,
            asset: asset.clone(),
        },
        quiet(),
        BTreeSet::new(),
        ems_service::Health::new(),
        signal,
    ));

    // ── The operator writes a new failsafe: 7 kW for four hours ─────────────
    //
    // Neither is the configured value, so a box that reported the configuration
    // back would pass nothing here.
    const WRITTEN_W: f64 = 7_000.0;
    const WRITTEN_FOR: core::time::Duration = core::time::Duration::from_secs(4 * 3600);

    // The box carries them from the start and writes them on commissioning.
    let (engine, mut guard) =
        steuerbox_with(FailsafeValues::new(WRITTEN_FOR).consumption(WRITTEN_W));
    let mut hub = Hub::new(guard_node, engine);
    hub.dial(address);
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            match hub.next().await.expect("the hub keeps running") {
                HubEvent::Connected { .. } => break,
                HubEvent::HandshakeFailed { error, .. } => {
                    panic!("the SHIP handshake: {error}")
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the handshake has to finish");

    // The guard writes the failsafe values at the peer's own `keyId`s, and only
    // after an acknowledged limit write (IG §2.11), so this one requires a
    // deactivated limit as well.
    let mut accepted = (false, false);
    for _ in 0..256 {
        let now = hub.now();
        let event = match tokio::time::timeout(std::time::Duration::from_secs(10), hub.next()).await
        {
            Ok(Ok(event)) => event,
            _ => break,
        };
        let mut reports = Vec::new();
        match event {
            HubEvent::PeerDiscovered { device, .. } => {
                let remote = hub.engine().peer(&device).expect("the peer just heard");
                let found = limitation::locate(remote, lpc::DIRECTION)
                    .expect("the household plays the Controllable System");
                guard
                    .attach(hub.engine_mut(), found, now)
                    .expect("the guard serves consumption");
                guard
                    .require(
                        &device,
                        Direction::Consumption,
                        Some(LimitWrite::deactivated()),
                    )
                    .expect("a deactivation is a valid limit");
            }
            HubEvent::Spine(event) => {
                reports.extend(guard.handle_event(hub.engine_mut(), &event, now));
            }
            HubEvent::Tick => reports = guard.handle_timeout(hub.engine_mut(), now),
            HubEvent::Disconnected { .. } => break,
            _ => {}
        }
        for report in reports {
            match report {
                GuardEvent::FailsafeAccepted {
                    value: FailsafeValue::Limit(_),
                    ..
                } => accepted.0 = true,
                GuardEvent::FailsafeAccepted {
                    value: FailsafeValue::DurationMinimum(_),
                    ..
                } => accepted.1 = true,
                GuardEvent::FailsafeRefused { value, error, .. } => {
                    panic!("the household refused {value}: {error:?}")
                }
                GuardEvent::FailsafeUnavailable { .. } => {
                    panic!("the household describes no failsafe keys")
                }
                _ => {}
            }
        }
        hub.wake_at(guard.poll_timeout());
        if accepted == (true, true) && reported(&registry).await.is_some() {
            break;
        }
    }
    assert_eq!(
        accepted,
        (true, true),
        "the household has to accept both failsafe values"
    );

    // ── …and it reaches something that can write it down ────────────────────
    let mut seen = None;
    for _ in 0..100 {
        if let Some(found) = reported(&registry).await {
            seen = Some(found);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    trigger.trigger();

    let seen = seen.expect(
        "a failsafe the operator wrote has to leave the state machine: until it does, \
         nothing in the box can keep it",
    );
    assert!((seen.power.get() - WRITTEN_W).abs() < 1.0);
    assert_eq!(seen.minimum, time::Duration::hours(4));

    // ── The power cut ───────────────────────────────────────────────────────
    store
        .put_eebus_failsafe(
            "consumption",
            &hemsd::store::StoredFailsafe {
                watts: seen.power.get(),
                minimum_s: seen.minimum.whole_seconds(),
            },
            seen.at,
        )
        .expect("the store takes it");

    let settings = hemsd::Settings {
        drivers: vec![hemsd::config::DriverSettings::EebusLpc(
            hemsd::config::EebusSettings {
                asset: "netzanschluss".into(),
                // The configured value, which is what a box that forgot would
                // come back holding.
                failsafe_kw: Some(4.2),
                failsafe_hours: 2,
                spine_vendor: None,
                spine_unique: None,
            },
        )],
        ..hemsd::Settings::default()
    };
    let started = time::OffsetDateTime::now_utc();
    let restarted =
        hemsd::runtime::assemble(&settings, Some(&store), started).expect("the box comes back up");
    // One tick, because the driver comes up in `Init` and `[LPC-911]`'s failsafe
    // is what it holds there — a state it reports on its first timeout, not on
    // being constructed.
    let ceiling = {
        let mut guard = restarted.registry.lock().await;
        guard.on_timeout(started + time::Duration::seconds(1));
        guard
            .observe(None, started + time::Duration::seconds(1))
            .limits
            .steuve_ceiling
    };
    assert_eq!(
        ceiling,
        Some(Power::new(WRITTEN_W)),
        "a box that came back on its configured 4,2 kW would have undone a write \
         the operator is entitled to make, and restrained the household to the \
         wrong number with nobody talking to it"
    );
}

/// The failsafe the box's own driver has reported, if any.
async fn reported(registry: &Arc<Mutex<Registry>>) -> Option<ems_drv::Failsafe> {
    let mut guard = registry.lock().await;
    let _ = guard.observe(None, time::OffsetDateTime::now_utc());
    guard
        .failsafe()
        .get(&ems_drv::LimitDirection::Consumption)
        .copied()
}

#[tokio::test]
async fn a_restart_presents_the_same_certificate_and_not_only_the_same_ski() {
    // SHIP's Pairing Service trusts a certificate **fingerprint**, and the
    // pairing QR code prints it. Re-issuing the certificate from the kept key
    // keeps the SKI and changes the fingerprint, so a box that did so on every
    // start would be a stranger to whatever paired it by fingerprint.
    use hemsd::store::{Store, StoredIdentity};

    let path = std::env::temp_dir().join(format!("hems-identity-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let store = Arc::new(Mutex::new(Store::open(&path).expect("a store")));
    let settings = hemsd::runtime::ship::ShipSettings {
        ship_id: "hems_restart-test".into(),
        ..quiet()
    };
    let now = time::OffsetDateTime::now_utc();
    let start = || hemsd::runtime::ship::identity(&settings, Some(&store), now);

    let (_, first_ski, first) = start().await.expect("the first start");
    let (_, second_ski, second) = start().await.expect("a restart");
    assert_eq!(first_ski, second_ski);
    assert_eq!(first.certificate_pem(), second.certificate_pem());

    // A store written before the certificate was kept: the next start issues
    // one from the kept key — same SKI — and every start after presents it.
    let mut legacy = store.lock().await.eebus_identity().unwrap().expect("kept");
    legacy.certificate_pem = None;
    store.lock().await.put_eebus_identity(&legacy, now).unwrap();
    let (_, upgraded_ski, upgraded) = start().await.expect("the first start after the upgrade");
    let (_, _, after) = start().await.expect("the start after that");
    assert_eq!(upgraded_ski, first_ski, "the SKI follows the key");
    assert_eq!(upgraded.certificate_pem(), after.certificate_pem());
    let kept: StoredIdentity = store.lock().await.eebus_identity().unwrap().expect("kept");
    assert_eq!(
        kept.certificate_pem.as_deref(),
        Some(after.certificate_pem())
    );

    drop(store);
    let _ = std::fs::remove_file(&path);
}

/// A box listening as `hemsd run` starts it, which has approved `approved` and
/// dials `devices` itself.
struct Listening {
    address: std::net::SocketAddr,
    ski: eebus::ship::Ski,
    node: Arc<Node>,
    trigger: ems_service::shutdown::ShutdownTrigger,
    task: tokio::task::JoinHandle<()>,
}

async fn listening(approved: &[&Node], devices: &[&Node]) -> Listening {
    let (registry, driver, asset, _household) = household();
    listening_with(registry, driver, asset, approved, devices).await
}

async fn listening_with(
    registry: Arc<Mutex<Registry>>,
    driver: DriverId,
    asset: AssetId,
    approved: &[&Node],
    devices: &[&Node],
) -> Listening {
    let (node, ski, _key) =
        hemsd::runtime::ship::identity(&quiet(), None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    for peer in approved.iter().chain(devices) {
        node.trust_store().trust(peer.ski());
    }
    let node = Arc::new(node);
    let listener = node.listen("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("its address");
    let (signal, trigger) = Shutdown::channel();
    let task = tokio::spawn(hemsd::runtime::ship::run(
        Arc::clone(&node),
        listener,
        registry,
        Attached { driver, asset },
        quiet(),
        devices.iter().map(|d| d.ski()).collect(),
        ems_service::Health::new(),
        signal,
    ));
    Listening {
        address,
        ski,
        node,
        trigger,
        task,
    }
}

/// A driver for the connection point that counts how often it is woken.
#[derive(Debug)]
struct Clock {
    asset: AssetId,
    woken: Arc<AtomicUsize>,
}

impl ems_drv::Driver for Clock {
    fn asset(&self) -> &AssetId {
        &self.asset
    }
    fn capabilities(&self) -> ems_drv::DriverCapabilities {
        ems_drv::DriverCapabilities::grid()
    }
    fn on_bytes(&mut self, _: &[u8], _: time::OffsetDateTime) -> Result<(), ems_drv::DriverError> {
        Ok(())
    }
    fn on_timeout(&mut self, _: time::OffsetDateTime) {
        self.woken.fetch_add(1, Ordering::Relaxed);
    }
    fn command(
        &mut self,
        _: &ems_core::prelude::Command,
        _: time::OffsetDateTime,
    ) -> Result<(), ems_drv::DriverError> {
        Ok(())
    }
    fn poll_event(&mut self) -> Option<ems_drv::DriverEvent> {
        None
    }
    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn poll_deadline(&self) -> Option<time::OffsetDateTime> {
        None
    }
}

fn peer(name: &str) -> Node {
    let certificate =
        eebus::cert::self_signed(eebus::cert::CertParams::new(name)).expect("a certificate");
    Node::new(name, ShipTls::new(certificate), TrustStore::new())
}

/// Dials until somebody hangs up.
fn dialling(node: Node, to: &Listening) -> tokio::task::JoinHandle<bool> {
    node.trust_store().trust(to.ski);
    let address = to.address;
    tokio::spawn(async move { node.connect(address).await.is_ok() })
}

/// Until `count` peers wait for somebody to approve them.
async fn held(to: &Listening, count: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while to.node.pending_peers().len() < count {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the strangers are held");
}

const SOON: std::time::Duration = std::time::Duration::from_secs(10);

/// SHIP lets an unapproved peer wait for a person, prolonged for as long as it
/// likes. The Steuerbox must not wait with it.
#[tokio::test]
async fn a_waiting_stranger_does_not_keep_the_steuerbox_out() {
    let steuerbox = peer("n:dso_Steuerbox-3");
    let home = listening(&[&steuerbox], &[]).await;
    let strangers = [
        dialling(peer("n:x_Stranger-1"), &home),
        dialling(peer("n:x_Stranger-2"), &home),
    ];
    held(&home, 2).await;

    steuerbox.trust_store().trust(home.ski);
    let session = tokio::time::timeout(SOON, steuerbox.connect(home.address))
        .await
        .expect("the Steuerbox gets in while they wait");
    assert!(session.is_ok(), "{session:?}");

    // One Energy Guard at a time: the others are sent away.
    for stranger in strangers {
        let connected = tokio::time::timeout(SOON, stranger).await;
        assert!(!connected.expect("the stranger is dropped").unwrap());
    }
    assert!(home.node.pending_peers().is_empty());
    home.trigger.trigger();
}

/// The clock of the § 14a state machine and the end of the process are not the
/// stranger's to hold up either.
#[tokio::test]
async fn a_waiting_stranger_stops_neither_the_clock_nor_a_shutdown() {
    let woken = Arc::new(AtomicUsize::new(0));
    let mut registry = Registry::new();
    let (_, _, asset, household) = household();
    let driver = registry
        .register(
            Box::new(Clock {
                asset: asset.clone(),
                woken: Arc::clone(&woken),
            }),
            &household.site,
        )
        .expect("a grid driver");
    let home = listening_with(Arc::new(Mutex::new(registry)), driver, asset, &[], &[]).await;
    let _stranger = dialling(peer("n:x_Stranger-3"), &home);
    held(&home, 1).await;

    let before = woken.load(Ordering::Relaxed);
    tokio::time::timeout(SOON, async {
        while woken.load(Ordering::Relaxed) < before + 2 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the driver is woken while a peer waits");

    home.trigger.trigger();
    tokio::time::timeout(SOON, home.task)
        .await
        .expect("the listener ends while a peer waits")
        .unwrap();
}

/// A heat pump finds the box's announcement and dials it. The box has approved
/// it, as the device it dials itself, and not as a control box.
#[tokio::test]
async fn a_device_of_the_household_does_not_take_the_steuerboxs_place() {
    let steuerbox = peer("n:dso_Steuerbox-4");
    let pump = peer("i:1_HeatPump-1");
    let home = listening(&[&steuerbox], &[&pump]).await;

    pump.trust_store().trust(home.ski);
    if let Ok(mut session) = pump.connect(home.address).await {
        let ended = tokio::time::timeout(SOON, session.recv()).await;
        assert!(ended.expect("the box hangs up").is_err());
    }
    steuerbox.trust_store().trust(home.ski);
    let session = tokio::time::timeout(SOON, steuerbox.connect(home.address)).await;
    assert!(session.expect("the Steuerbox gets in").is_ok());
    home.trigger.trigger();
}

/// Whoever fills every handshake with connections nobody approves must not keep
/// the Steuerbox out.
#[tokio::test]
async fn a_crowd_of_silent_connections_does_not_keep_the_steuerbox_out() {
    let steuerbox = peer("n:dso_Steuerbox-5");
    let home = listening(&[&steuerbox], &[]).await;
    let mut crowd = Vec::new();
    for _ in 0..40 {
        crowd.push(tokio::net::TcpStream::connect(home.address).await.unwrap());
    }
    steuerbox.trust_store().trust(home.ski);
    // Well inside the ten seconds after which eebus drops a silent socket.
    let within = std::time::Duration::from_secs(5);
    let session = tokio::time::timeout(within, steuerbox.connect(home.address)).await;
    assert!(session.expect("the Steuerbox gets in").is_ok());
    home.trigger.trigger();
}

/// A heat pump is in the trust store so that it can be dialled. It is not a
/// control box on any screen, nor in the record an installer signs off.
#[tokio::test]
async fn a_dialled_device_is_not_listed_as_a_control_box() {
    let (node, _, key) =
        hemsd::runtime::ship::identity(&quiet(), None, time::OffsetDateTime::now_utc())
            .await
            .expect("an identity");
    let (pump, steuerbox) = (
        peer("i:1_HeatPump-2").ski(),
        peer("n:dso_Steuerbox-6").ski(),
    );
    node.trust_store().trust(pump);
    node.trust_store().trust(steuerbox);
    let trust = hemsd::runtime::ship::Trust::new(
        Arc::new(node),
        None,
        "hems_list-test".into(),
        key,
        BTreeSet::from([pump]),
    );
    assert_eq!(trust.peers(), [steuerbox.to_display_string()]);
}
