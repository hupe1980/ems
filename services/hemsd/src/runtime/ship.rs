//! The session a § 14a limit actually arrives over.
//!
//! `ems-drv/eebus` is the Controllable System: it runs the LPC state machine,
//! owns a SPINE engine, and takes and gives SPINE datagrams as bytes — which is
//! exactly what a SHIP data frame carries. This is the layer underneath: TCP,
//! TLS 1.2 with mutual authentication, the WebSocket upgrade, the SHIP
//! handshake, and the framing.
//!
//! Nothing about the protocol is decided here. What crosses the seam is a
//! datagram, so a limit that arrives in `crates/ems-drv/tests/eebus_spine.rs`
//! arrives on a real box, and there is exactly one copy of the § 14a state
//! machine in the product.
//!
//! # The household listens; the Steuerbox dials
//!
//! The Energy Guard is the network operator's box and it is the side that
//! connects — it browses for Controllable Systems and opens a session to the
//! ones it has been told to trust. So this binds a listener and accepts, rather
//! than dialling out to an address a household would have to be told.
//!
//! # The identity has to survive a reboot
//!
//! SHIP's whole trust model is a list of SKIs, and a SKI follows the *key*. An
//! installer reads this box's SKI off a screen and gives it to the metering
//! point operator; field reports make that exchange the most common § 14a
//! commissioning failure there is. A box that generated a fresh key on every
//! boot would make it fail again on every boot, so the key is kept in the box's
//! own store and the certificate is re-issued from it.
//!
//! The trust store is kept with it, for the mirror-image reason: a household
//! that had to re-pair its Steuerbox after a power cut is a household whose §
//! 14a compliance depends on somebody being at home.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use eebus::cert::{self, CertParams, Identity};
use eebus::runtime::{
    ConnectionError, KEEPALIVE_INTERVAL, Node, PONG_TIMEOUT, ShipConnection, TrustStore,
    TrustedPeer,
};
use eebus::ship::Ski;
use eebus::tls::ShipTls;
use ems_core::prelude::AssetId;
use ems_drv::LinkState;
use ems_service::Shutdown;
use tokio::sync::Mutex;
use tokio::task::{AbortHandle, JoinSet};

use crate::drivers::{Attached, DriverId};
use crate::runtime::transport::{Shared, wake_in};
use crate::store::{Store, StoredIdentity};

/// How the box presents itself on the EEBUS network.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ShipSettings {
    /// Where to accept a Steuerbox, `host:port`.
    ///
    /// `None` leaves the Controllable System running its clock and hearing
    /// nothing, which is a household whose § 14a driver is configured and whose
    /// session is not.
    pub listen: Option<String>,
    /// The SHIP ID this node announces, `<IANA PEN>_<vendor product id>`.
    ///
    /// It is the certificate's common name and what a peer sees before it has
    /// anything else to go on. It is **not** the identity — that is the SKI, and
    /// the SKI follows the key.
    pub ship_id: String,
    /// The SKIs this box will exchange data with.
    ///
    /// A peer that is not here may still connect and complete TLS — it has to,
    /// so that its SKI can be shown to a user — and is held short of the data
    /// phase. Adding one is what "an installer approved this Steuerbox" means.
    ///
    /// Merged with whatever the store already trusts, so a pairing done through
    /// a screen is not undone by a deployment that did not know about it.
    pub trust: Vec<String>,
    /// Whether to announce this box on the local network as `_ship._tcp`.
    ///
    /// SHIP § 6 is how an Energy Guard *finds* a Controllable System: the
    /// household listens, so without an announcement a Steuerbox has to be
    /// given an address by hand, and a certification lab asks for the
    /// DNS-SD record set as a prerequisite. On by default, because a box nobody
    /// can discover is a box an installer has to configure twice.
    ///
    /// Off is a real configuration and not a foot-gun: a box on a segmented
    /// network, or one reached through a router, is announced by something else
    /// or not at all.
    pub announce: bool,
}

impl Default for ShipSettings {
    fn default() -> Self {
        Self {
            listen: None,
            // hems has no IANA Private Enterprise Number, and inventing one
            // would be claiming somebody else's. The `n:` form of a SPINE
            // address is the honest equivalent and this is its SHIP counterpart.
            ship_id: "hems_hems-1".into(),
            trust: Vec::new(),
            announce: true,
        }
    }
}

/// Why a SHIP session could not be started.
#[derive(Debug, thiserror::Error)]
pub enum ShipError {
    /// The identity could not be created or read back.
    #[error("the box's EEBUS identity is not usable: {0}")]
    Identity(String),
    /// A configured SKI is not one.
    #[error("`{0}` is not a SKI: forty hexadecimal characters, as printed on the peer")]
    NotASki(String),
    /// The listener could not be bound.
    #[error("the SHIP listener could not bind to {address}: {source}")]
    Listen {
        /// Where.
        address: String,
        /// Why not.
        source: std::io::Error,
    },
}

/// The box's own SHIP identity, created once and then read back.
///
/// Returns the node, the SKI an installer has to hand the metering point
/// operator, and the key and certificate as they are stored — which the trust
/// surface needs in order to write the identity row back after a pairing.
///
/// # Errors
/// [`ShipError::Identity`] where the key cannot be generated, stored or read,
/// and [`ShipError::NotASki`] where a configured peer is not a SKI.
pub async fn identity(
    settings: &ShipSettings,
    store: Option<&Arc<Mutex<Store>>>,
    now: time::OffsetDateTime,
) -> Result<(Node, Ski, KeptPem), ShipError> {
    let stored = match store {
        Some(store) => store
            .lock()
            .await
            .eebus_identity()
            .map_err(|e| ShipError::Identity(e.to_string()))?,
        None => None,
    };

    // A kept identity is restored byte for byte: the SKI follows the key, and
    // the certificate's fingerprint — what SHIP's Pairing Service trusts and
    // the pairing QR code prints — follows the certificate. It is re-issued
    // from the kept key only where there is no certificate to restore (a store
    // written before one was kept) or the configured SHIP ID has changed, which
    // is a deliberate renaming; the SKI survives both.
    let params = CertParams::new(settings.ship_id.clone());
    let identity = match &stored {
        Some(StoredIdentity {
            ship_id,
            key_pem,
            certificate_pem: Some(certificate),
            ..
        }) if *ship_id == settings.ship_id => Identity::from_pem(certificate, key_pem)
            .map_err(|e| ShipError::Identity(format!("the stored identity: {e}")))?,
        Some(kept) => {
            let key = cert::key_from_pem(&kept.key_pem)
                .map_err(|e| ShipError::Identity(format!("the stored key: {e}")))?;
            cert::self_signed_with(params, key).map_err(|e| ShipError::Identity(e.to_string()))?
        }
        None => cert::self_signed(params).map_err(|e| ShipError::Identity(e.to_string()))?,
    };
    let ski = identity.ski;

    // What the store already trusts, plus what the configuration names. The
    // union rather than either alone: a pairing done through a screen must not
    // be undone by a deployment that did not know about it, and a Steuerbox
    // named in the file must not need a screen.
    let trust = match &stored {
        Some(kept) => TrustStore::from_json(&kept.trusted).unwrap_or_default(),
        None => TrustStore::new(),
    };
    for configured in &settings.trust {
        let ski: Ski = configured
            .parse()
            .map_err(|_| ShipError::NotASki(configured.clone()))?;
        trust.remember(TrustedPeer::new(ski).at_time(rfc3339(now)));
    }

    if let Some(store) = store {
        let keep = StoredIdentity {
            ship_id: settings.ship_id.clone(),
            key_pem: identity.key_pem(),
            certificate_pem: Some(identity.certificate_pem()),
            trusted: trust.to_json().unwrap_or_else(|_| "[]".into()),
        };
        store
            .lock()
            .await
            .put_eebus_identity(&keep, now)
            .map_err(|e| ShipError::Identity(e.to_string()))?;
    } else {
        // A box with no store gets a fresh SKI on every boot, which means
        // re-pairing on every boot. Safe, useless, and silent unless said.
        tracing::warn!(
            "no store is configured, so this box's EEBUS identity is new on every \
             start and its Steuerbox will have to be paired again each time"
        );
    }

    let kept = KeptPem {
        key: identity.key_pem(),
        certificate: identity.certificate_pem(),
    };
    Ok((
        Node::new(settings.ship_id.clone(), ShipTls::new(identity), trust),
        ski,
        kept,
    ))
}

/// A peer whose handshake is waiting for somebody to say yes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct Waiting {
    /// Forty hexadecimal characters, as printed on the peer.
    pub ski: String,
    /// The SHA-256 fingerprint of its whole certificate — what a QR code carries.
    pub fingerprint: String,
}

/// Trusting a peer, and un-trusting it, while the box is running.
///
/// § 14a commissioning is one exchange of forty hex digits in each direction,
/// and field reports make it the single most common thing that goes wrong. A
/// SKI can be approved without a restart, which would cost the § 14a session
/// and the plan.
///
/// It costs nothing to make safe, because SHIP already did the hard part: an
/// unapproved peer completes TLS — which *proves* its SKI rather than taking
/// its word — and is held in the pending state, and an approval added meanwhile
/// lets that same waiting handshake through. The installer reads the SKI off
/// the Steuerbox, approves it, and the session that was already waiting
/// completes.
///
/// Persisted immediately, for the reason the key is: a pairing that did not
/// survive a power cut is a household whose § 14a compliance depends on somebody
/// being at home.
#[derive(Clone)]
pub struct Trust {
    node: Arc<Node>,
    store: Option<Arc<Mutex<Store>>>,
    ship_id: String,
    /// The box's own private key, as it is stored.
    ///
    /// Carried rather than read back from the node, which has no way to give it
    /// up — and rightly: a key an API could ask for is a key an API can leak.
    /// It is here because the stored identity is one row, so writing the trust
    /// store back means writing the key with it.
    kept: KeptPem,
    /// The household's own devices, which are in the node's trust store so that
    /// this box can dial them, and are no control box.
    devices: BTreeSet<Ski>,
}

/// The box's key and certificate as the store keeps them, carried so a write of
/// the identity row after a pairing writes them back unchanged.
#[derive(Clone)]
pub struct KeptPem {
    key: String,
    certificate: String,
}

impl KeptPem {
    /// The certificate, PEM. Public, unlike the key: it is what the box
    /// presents to every peer anyway.
    #[must_use]
    pub fn certificate_pem(&self) -> &str {
        &self.certificate
    }
}

impl core::fmt::Debug for KeptPem {
    /// Never the key: see [`StoredIdentity`]'s `Debug`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("KeptPem { .. }")
    }
}

impl Trust {
    /// The trust surface over a running box's own identity.
    #[must_use]
    pub fn new(
        node: Arc<Node>,
        store: Option<Arc<Mutex<Store>>>,
        ship_id: String,
        kept: KeptPem,
        devices: BTreeSet<Ski>,
    ) -> Self {
        Self {
            node,
            store,
            ship_id,
            kept,
            devices,
        }
    }

    /// The certificate this box presents, DER.
    #[must_use]
    pub fn certificate_der(&self) -> Option<Vec<u8>> {
        cert::der_from_pem(&self.kept.certificate).ok()
    }

    /// Sign a commissioning record's JWS signing input with the box's identity
    /// key, ES256.
    ///
    /// The one thing besides a TLS handshake this key signs, and narrow on
    /// purpose: the caller is [`crate::runtime::handover::jws`], whose input
    /// always begins with its own fixed protected header. The key itself never
    /// leaves this type.
    #[must_use]
    pub fn sign_record(&self, signing_input: &[u8]) -> Option<Vec<u8>> {
        let key = cert::key_from_pem(&self.kept.key).ok()?;
        crate::runtime::webpush::sign_es256(&key.serialize_der(), signing_input).ok()
    }

    /// Whether the store holds the certificate this box is presenting — which
    /// is what makes its SKI and fingerprint the ones a restart restores.
    ///
    /// `false` on a box with no store, and on one whose store holds something
    /// else: either way the next start presents an identity nobody has paired.
    pub async fn identity_is_kept(&self) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        store
            .lock()
            .await
            .eebus_identity()
            .ok()
            .flatten()
            .and_then(|kept| kept.certificate_pem)
            .is_some_and(|certificate| certificate == self.kept.certificate)
    }

    /// The peers whose handshake is **waiting on a decision right now**, with the
    /// SKI an installer has to compare against the label on the box.
    ///
    /// An unapproved peer completes TLS — so its SKI is *proved* rather than
    /// claimed — and SHIP holds it in the pending state precisely so a person
    /// can read it. Without this the SKI has to come off the Steuerbox instead,
    /// which works and is the step field reports name as the most common
    /// commissioning failure in the whole installation.
    ///
    /// The fingerprint is the other identity SHIP knows a node by, and the one a
    /// QR code carries as `FPH256`; a peer may be admitted on either.
    #[must_use]
    pub fn waiting(&self) -> Vec<Waiting> {
        self.node
            .pending_peers()
            .into_iter()
            .map(|peer| Waiting {
                ski: peer.ski.to_display_string(),
                fingerprint: peer.fingerprint.to_string(),
            })
            .collect()
    }

    /// Turn a waiting peer down, so it learns it was refused rather than timing
    /// out.
    ///
    /// Says nothing about the future — the peer may ask again — and nothing at
    /// all about a peer that is not currently waiting.
    ///
    /// # Errors
    /// [`ShipError::NotASki`] where the text is not one.
    pub fn refuse(&self, ski: &str) -> Result<(), ShipError> {
        let parsed: Ski = ski
            .parse()
            .map_err(|_| ShipError::NotASki(ski.to_owned()))?;
        self.node.refuse_pairing(parsed);
        tracing::info!(ski = %parsed.to_display_string(), "a waiting peer was refused");
        Ok(())
    }

    /// The SKIs of the control boxes this box takes limits from.
    #[must_use]
    pub fn peers(&self) -> Vec<String> {
        self.control_boxes()
            .map(|peer| peer.ski().to_display_string())
            .collect()
    }

    fn control_boxes(&self) -> impl Iterator<Item = TrustedPeer> {
        self.node
            .trust_store()
            .peers()
            .into_iter()
            .filter(|peer| !self.devices.contains(&peer.ski()))
    }

    /// Approve a peer, and remember it across a reboot.
    ///
    /// # Errors
    /// [`ShipError::NotASki`] where the text is not one — forty hexadecimal
    /// characters, as printed on the peer. Refused rather than stored, because a
    /// mistyped SKI is a peer that will never connect and nothing that says why.
    pub async fn approve(&self, ski: &str, now: time::OffsetDateTime) -> Result<(), ShipError> {
        let parsed: Ski = ski
            .parse()
            .map_err(|_| ShipError::NotASki(ski.to_owned()))?;
        self.node
            .trust_store()
            .remember(TrustedPeer::new(parsed).at_time(rfc3339(now)));
        tracing::info!(ski = %parsed.to_display_string(), "a peer was approved");
        self.persist(now).await
    }

    /// Withdraw approval, and forget it across a reboot.
    ///
    /// The peer's session is **not** torn down here, and that is deliberate: the
    /// § 14a session is how a reduction arrives, and dropping it the instant
    /// somebody revokes a SKI would take the household out of contact with its
    /// network operator on a keystroke. It cannot reconnect, which is what
    /// revocation means.
    ///
    /// # Errors
    /// [`ShipError::NotASki`] where the text is not one.
    pub async fn forget(&self, ski: &str, now: time::OffsetDateTime) -> Result<(), ShipError> {
        let parsed: Ski = ski
            .parse()
            .map_err(|_| ShipError::NotASki(ski.to_owned()))?;
        self.node.trust_store().forget(&parsed);
        tracing::warn!(
            ski = %parsed.to_display_string(),
            "a peer was un-trusted and will not be able to reconnect"
        );
        self.persist(now).await
    }

    /// Write the trust store back to the box's own database.
    async fn persist(&self, now: time::OffsetDateTime) -> Result<(), ShipError> {
        let Some(store) = &self.store else {
            // A box with no store is one whose identity is new on every boot
            // anyway, which is already logged at start-up. Approving still works
            // for as long as the process lives.
            return Ok(());
        };
        // Without the devices: the configuration names those, and one it no
        // longer names would come back as a control box.
        let trusted = TrustStore::restored(self.control_boxes())
            .to_json()
            .map_err(|e| ShipError::Identity(e.to_string()))?;
        let keep = StoredIdentity {
            ship_id: self.ship_id.clone(),
            key_pem: self.kept.key.clone(),
            certificate_pem: Some(self.kept.certificate.clone()),
            trusted,
        };
        store
            .lock()
            .await
            .put_eebus_identity(&keep, now)
            .map_err(|e| ShipError::Identity(e.to_string()))
    }
}

/// Announce this box on the local network, so a Steuerbox can find it.
///
/// SHIP § 6: `_ship._tcp` with the TXT record set — the SHIP ID, the WebSocket
/// path, the SKI, and what a person would read on a pairing screen. Without it
/// the household is reachable only by an address somebody typed, which is the
/// one thing a network operator's box does not have.
///
/// Failure is a **warning and not a refusal**. A box on a network with no
/// multicast, in a container without host networking, or one whose mDNS
/// responder is already taken by the operating system, is a box that still
/// accepts every session a Steuerbox opens to its address. Refusing to start
/// would trade a working § 14a installation for a missing convenience.
fn announce(settings: &ShipSettings, ski: &Ski, port: u16) -> Option<eebus::mdns::Mdns> {
    if !settings.announce {
        return None;
    }
    let ship_id: eebus::ship::ShipId = settings.ship_id.parse().ok()?;
    let record = eebus::ship::ShipTxtRecord::new(ship_id, *ski)
        .with_brand("hems")
        // What a pairing screen shows beside the SKI. `EnergyManagementSystem`
        // rather than a device kind: `[A1 4.4.b]` is the whole household
        // addressed through one manager, and announcing a heat pump would send
        // an Energy Guard looking for one device's limit.
        .with_device_type("EnergyManagementSystem");
    let mut mdns = match eebus::mdns::Mdns::new() {
        Ok(mdns) => mdns,
        Err(error) => {
            tracing::warn!(%error, "this box cannot announce itself on the local network");
            return None;
        }
    };
    // Every address the responder can find. A box with one interface announces
    // one; a box on a wired and a wireless network announces both, and a
    // Steuerbox reaches it on whichever it shares.
    let addresses = local_addresses();
    if let Err(error) = mdns.announce(&settings.ship_id, &record, port, &addresses) {
        tracing::warn!(%error, "this box cannot announce itself on the local network");
        return None;
    }
    tracing::info!(
        ship_id = %settings.ship_id,
        %ski,
        port,
        "announced as _ship._tcp"
    );
    Some(mdns)
}

/// The addresses this box can be reached on.
///
/// A record announcing an address a Steuerbox cannot reach is worse than no
/// record: the peer resolves the service, dials, and fails — where an absent
/// announcement at least sends an installer to type the right one. So this is
/// every address of every interface that is up, **less** the ones nothing on the
/// household network can route to.
///
/// Loopback is the exception, and only when there is nothing else. A box that
/// has not been given an address yet — DHCP still running, cable not in — would
/// otherwise announce nothing at all, and a Steuerbox simulator on the same
/// machine is exactly how this gets tested.
fn local_addresses() -> Vec<std::net::IpAddr> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let routable: Vec<std::net::IpAddr> = interfaces
        .iter()
        .map(if_addrs::Interface::ip)
        .filter(|ip| !ip.is_loopback() && !is_link_local(*ip))
        .collect();
    if routable.is_empty() {
        vec![std::net::IpAddr::from([127, 0, 0, 1])]
    } else {
        routable
    }
}

/// Whether an address is one only this link can reach.
///
/// `169.254.0.0/16` is what a machine gives itself when DHCP did not answer, and
/// `fe80::/10` is IPv6's equivalent. Announcing either tells a peer to dial an
/// address that works only if it happens to be on the same wire *and* guesses
/// the scope, which is not something a Steuerbox does.
fn is_link_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_link_local(),
        std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// Accept Steuerbox sessions and move datagrams, until the process stops.
///
/// One session at a time is deliberate: a Controllable System has exactly one
/// Energy Guard (LPC implementation guide § 3.8), and accepting a second while
/// one is open is how two boxes end up writing limits to the same household.
/// Handshakes are another matter. A peer nobody has approved may wait half an
/// hour for a person, so they run beside this loop, and the first approved peer
/// to finish ends the rest.
///
/// `devices` are the household's own EEBUS devices, which this box dials. They
/// share its trust store and are approved for that alone: a heat pump that found
/// the announcement and dialled back would hold the control box's one session.
///
/// The announcement follows the session. SHIP asks a node to **stop announcing
/// while it cannot accept another connection**, so the record is withdrawn for
/// the length of a session and put back when it ends.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    node: Arc<Node>,
    listener: tokio::net::TcpListener,
    registry: Shared,
    on: Attached,
    settings: ShipSettings,
    devices: BTreeSet<Ski>,
    health: ems_service::Health,
    shutdown: Shutdown,
) {
    let ski = node.ski();
    let Attached { driver, asset } = on;
    let port = listener.local_addr().map_or(0, |a| a.port());
    let mut mdns = announce(&settings, &ski, port);
    while let Some((from, connection)) =
        next_steuerbox(&node, &listener, &registry, driver, &devices, &shutdown).await
    {
        // The negotiated version is worth a line, because 1.0 and 1.1 differ in
        // a way that shows up much later: only 1.1 carries `accessMethods.id`,
        // which is what a peer would be dialled back with. An installer reading
        // a log after a failed reconnect is owed the fact here rather than
        // inferring it.
        tracing::info!(
            %from,
            peer = %connection.peer(),
            ship_version = connection.ship_version().map(|v| v.to_string()).as_deref().unwrap_or("unknown"),
            "a Steuerbox completed the SHIP handshake"
        );
        // The one slot is taken, so nothing should be told this box is free.
        withdraw(&mut mdns);
        health.good("grid", time::OffsetDateTime::now_utc());
        session(connection, &registry, driver, &asset, &shutdown, SHIP).await;
        health.bad("grid", "the Steuerbox disconnected");
        registry
            .lock()
            .await
            .on_link(driver, LinkState::Down, time::OffsetDateTime::now_utc());
        tracing::info!(%from, "the SHIP session ended");
        if shutdown.is_triggered() {
            return;
        }
        mdns = announce(&settings, &ski, port);
    }
    withdraw(&mut mdns);
}

/// How many handshakes run at once.
///
/// Past it the oldest gives way to the newest: whoever fills the slots with
/// connections nobody approves must not be able to keep the Steuerbox out.
const HANDSHAKES: usize = 16;

/// How long to wait after the listener failed, which it does without a pause
/// when the process has run out of file descriptors.
const ACCEPT_AGAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// Wait for an approved Steuerbox. `None` once the process stops.
///
/// The driver's clock runs meanwhile. A Steuerbox whose connection has closed is
/// exactly the one whose heartbeat has stopped: left unticked here, the machine
/// would sit in `Limited` for ever, never reaching the failsafe of `[LPC-911]`
/// or the end of the limit.
///
/// Returning drops the handshakes still running, which closes their sockets.
async fn next_steuerbox(
    node: &Arc<Node>,
    listener: &tokio::net::TcpListener,
    registry: &Shared,
    driver: DriverId,
    devices: &BTreeSet<Ski>,
    shutdown: &Shutdown,
) -> Option<(std::net::SocketAddr, ShipConnection)> {
    let now = time::OffsetDateTime::now_utc;
    let mut handshakes = JoinSet::new();
    let mut running: VecDeque<AbortHandle> = VecDeque::new();
    loop {
        let wait = wake_in(registry.lock().await.deadline_of(driver), now());
        tokio::select! {
            () = shutdown.clone().wait() => return None,
            () = tokio::time::sleep(wait) => registry.lock().await.on_timeout_of(driver, now()),
            accepted = listener.accept() => match accepted {
                Ok((stream, from)) => {
                    running.retain(|handshake| !handshake.is_finished());
                    if running.len() == HANDSHAKES
                        && let Some(oldest) = running.pop_front()
                    {
                        tracing::warn!("too many EEBUS handshakes at once, the oldest was dropped");
                        oldest.abort();
                    }
                    running.push_back(
                        handshakes.spawn(handshake(Arc::clone(node), stream, from)),
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "a SHIP connection could not be accepted");
                    tokio::time::sleep(ACCEPT_AGAIN).await;
                }
            },
            // Without a handshake this branch is off; one dropped above ends
            // here too, as a cancelled task.
            Some(finished) = handshakes.join_next() => {
                let Ok((from, outcome)) = finished else { continue };
                match outcome {
                    Ok(connection) if devices.contains(&connection.peer()) => {
                        tracing::info!(
                            %from,
                            peer = %connection.peer(),
                            "one of the household's own devices dialled this box, which dials it itself"
                        );
                        // Off the loop: the peer has two seconds to confirm.
                        tokio::spawn(connection.close(
                            eebus::ship::ConnectionCloseReason::Unspecific,
                            CLOSE_WITHIN,
                        ));
                    }
                    Ok(connection) => return Some((from, connection)),
                    // Worth a line rather than silence: the ordinary cause is a
                    // Steuerbox whose SKI nobody has approved yet, and that is
                    // the commissioning step that most often goes wrong.
                    Err(error) => {
                        tracing::warn!(%from, %error, "the SHIP handshake did not complete");
                    }
                }
            }
        }
    }
}

/// One handshake, which is where each end learns the other's SKI and where an
/// untrusted peer is held short of the data phase.
///
/// The SKI reaches the log the moment the peer is held, and not only
/// `/v1/pairing`: an installer with a terminal and no browser is the ordinary
/// case in a cellar, and this is the number they compare with the label on the
/// Steuerbox.
async fn handshake(
    node: Arc<Node>,
    stream: tokio::net::TcpStream,
    from: std::net::SocketAddr,
) -> (
    std::net::SocketAddr,
    Result<ShipConnection, ConnectionError>,
) {
    let held = |peer: eebus::runtime::PendingPeer| {
        tracing::warn!(
            ski = %peer.ski.to_display_string(),
            fingerprint = %peer.fingerprint,
            "a peer is waiting to be approved — compare this SKI with the \
             label on the device, then POST it to /v1/pairing"
        );
    };
    let outcome = node.accept_reporting(stream, Some(Box::new(held))).await;
    (from, outcome)
}

/// Stop announcing, and say nothing where there was nothing to stop.
fn withdraw(mdns: &mut Option<eebus::mdns::Mdns>) {
    if let Some(mut responder) = mdns.take()
        && let Err(error) = responder.withdraw()
    {
        tracing::warn!(%error, "the mDNS announcement could not be withdrawn");
    }
}

/// Dial a device on the household's own network, and keep dialling.
///
/// The mirror of [`run`], and the whole difference is who opens the socket. § 14a
/// is a network operator reaching *this* box, so the box listens; a hot-water
/// circuit is a device on the household's own network, so the box dials. The
/// datagram pump above the handshake is the same one either way, which is what
/// keeps there being one copy of it.
///
/// It reconnects for ever with a bounded backoff, because a device on a
/// household's own network is not a request that can fail: a heat pump on a
/// switched socket, a bridge somebody unplugged and a Wi-Fi access point that
/// rebooted all come back, and a task that gave up on the third attempt would
/// leave the planner with a tank it can no longer see.
///
/// The peer's SKI is **required** and is the whole of the trust decision. TLS
/// proves a peer's SKI rather than taking its word, so a box that dialled
/// whatever answered on the address would take a tank temperature from anything
/// on the network that offered one — and the plan would then heat against it.
pub async fn dial(
    node: Arc<Node>,
    address: String,
    peer: Ski,
    registry: Shared,
    on: Attached,
    shutdown: Shutdown,
) {
    let Attached { driver, asset } = on;
    node.trust_store().trust(peer);
    let mut backoff = RECONNECT_MIN;
    loop {
        if shutdown.is_triggered() {
            return;
        }
        let connection = tokio::select! {
            biased;
            () = shutdown.clone().wait() => return,
            result = node.connect(address.clone()) => result,
        };
        match connection {
            Ok(connection) => {
                backoff = RECONNECT_MIN;
                tracing::info!(
                    %address,
                    peer = %connection.peer(),
                    %asset,
                    "dialled an EEBUS device"
                );
                session(connection, &registry, driver, &asset, &shutdown, SHIP).await;
                registry.lock().await.on_link(
                    driver,
                    LinkState::Down,
                    time::OffsetDateTime::now_utc(),
                );
            }
            Err(error) => {
                // At `debug`, not `warn`. A device that is off overnight is the
                // ordinary case, and an hourly warning about it is how a log
                // stops being read.
                tracing::debug!(%address, %error, "the EEBUS device could not be dialled");
                registry.lock().await.on_link(
                    driver,
                    LinkState::Down,
                    time::OffsetDateTime::now_utc(),
                );
            }
        }
        tokio::select! {
            biased;
            () = shutdown.clone().wait() => return,
            () = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(RECONNECT_MAX);
    }
}

/// How long to wait before dialling again, at first and at most.
const RECONNECT_MIN: std::time::Duration = std::time::Duration::from_secs(2);
const RECONNECT_MAX: std::time::Duration = std::time::Duration::from_secs(60);

/// One session: datagrams in, datagrams out, until it closes.
///
/// The driver's own deadline is what wakes it when nothing arrives — that is
/// where the heartbeat timeout lives, and it is the only path to the failsafe of
/// `[LPC-911]`.
async fn session(
    mut connection: ShipConnection,
    registry: &Shared,
    driver: DriverId,
    asset: &AssetId,
    shutdown: &Shutdown,
    alive: KeepAlive,
) {
    let now = || time::OffsetDateTime::now_utc();
    registry.lock().await.on_link(driver, LinkState::Up, now());

    let mut pinged = false;
    let mut ping_at = tokio::time::Instant::now() + alive.interval;
    loop {
        // Everything the driver wants to say goes out first, so a device that
        // has just been woken by its own timer is heard without waiting for the
        // peer to speak.
        loop {
            let outgoing = registry.lock().await.poll_transmit_of(driver);
            let Some(bytes) = outgoing else { break };
            let datagram = match serde_json::from_slice(&bytes) {
                Ok(datagram) => datagram,
                Err(error) => {
                    tracing::error!(%asset, %error, "the driver produced something that is not a datagram");
                    continue;
                }
            };
            // Queued, and written by `recv` below: waiting here for a peer that
            // has stopped reading would stop the driver's clock with it.
            if let Err(error) = connection.queue(&datagram) {
                tracing::warn!(%asset, %error, "the SHIP session could not be written to");
                return;
            }
        }

        let wait = wake_in(registry.lock().await.deadline_of(driver), now());

        // `recv` is cancel-safe (eebus 0.13.1): a deadline that fires while it
        // waits loses nothing. Before that it awaited a flush after taking a
        // message off the socket, and a timer firing there lost the datagram —
        // on this link, possibly the limit write the § 14a evidence is about.
        tokio::select! {
            biased;
            () = shutdown.clone().wait() => {
                let _ = connection
                    .close(eebus::ship::ConnectionCloseReason::Unspecific, CLOSE_WITHIN)
                    .await;
                return;
            }
            received = connection.recv() => match received {
                Ok(datagram) => {
                    let bytes = match serde_json::to_vec(&datagram) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            tracing::warn!(%asset, %error, "a datagram could not be handed to the driver");
                            continue;
                        }
                    };
                    let mut guard = registry.lock().await;
                    if let Err(error) = guard.on_bytes(driver, &bytes, now()) {
                        // A datagram the driver cannot read is a peer bug, not
                        // an outage: the session survives, because dropping it
                        // would take the household's § 14a link down for one
                        // malformed message.
                        tracing::warn!(%asset, %error, "a SPINE datagram could not be read");
                    }
                }
                Err(error) => {
                    tracing::info!(%asset, %error, "the SHIP session closed");
                    return;
                }
            },
            () = tokio::time::sleep(wait) => {
                registry.lock().await.on_timeout_of(driver, now());
            }
            // SHIP § 10.4. A peer that lost its power closes nothing, and the
            // socket alone notices only after many minutes. Until then the box
            // that has started again would find its place taken by itself.
            () = tokio::time::sleep_until(ping_at) => {
                if connection.awaiting_pong() {
                    tracing::warn!(%asset, "the peer no longer answers, the SHIP session is over");
                    return;
                }
                if pinged {
                    pinged = false;
                    ping_at += alive.interval.saturating_sub(alive.answer);
                } else if let Err(error) = connection.queue_ping() {
                    tracing::warn!(%asset, %error, "the SHIP session could not be written to");
                    return;
                } else {
                    pinged = true;
                    ping_at += alive.answer;
                }
            }
        }
    }
}

/// How often a peer is asked whether it is still there, and how long it may take
/// to answer.
#[derive(Debug, Clone, Copy)]
struct KeepAlive {
    interval: std::time::Duration,
    answer: std::time::Duration,
}

/// SHIP § 10.4.
const SHIP: KeepAlive = KeepAlive {
    interval: KEEPALIVE_INTERVAL,
    answer: PONG_TIMEOUT,
};

/// How long a peer has to confirm that a session is over.
const CLOSE_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// An instant in the form `TrustedPeer` records.
fn rfc3339(at: time::OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod announcement_tests {
    use super::*;

    /// An announcement is only useful if a peer can dial what it says.
    ///
    /// A record naming an address nothing on the household network can route to
    /// is worse than no record: the Steuerbox resolves the service, dials, and
    /// fails — where an absent announcement at least sends an installer to type
    /// the right address. So the filter is over what a peer could reach, and it
    /// is exercised here rather than being trusted, because the failure is
    /// invisible from the box's own side.
    #[test]
    fn an_address_no_peer_could_reach_is_not_announced() {
        use std::net::IpAddr;

        // What DHCP gives a machine that got no answer.
        assert!(is_link_local("169.254.13.7".parse::<IpAddr>().unwrap()));
        assert!(is_link_local("fe80::1".parse::<IpAddr>().unwrap()));
        // …and what an ordinary household network gives one.
        assert!(!is_link_local("192.168.1.42".parse::<IpAddr>().unwrap()));
        assert!(!is_link_local("10.0.0.5".parse::<IpAddr>().unwrap()));
        assert!(!is_link_local("fd00::1".parse::<IpAddr>().unwrap()));
    }

    /// A box with no network still announces something.
    ///
    /// Never empty, and that matters: `mdns-sd` given no addresses registers a
    /// service nothing can resolve, which looks exactly like a working
    /// announcement from this side.
    #[test]
    fn a_box_with_nowhere_to_be_reached_falls_back_to_loopback() {
        let announced = local_addresses();
        assert!(
            !announced.is_empty(),
            "a service registered with no addresses is one nothing can resolve"
        );
    }

    /// Announcing is the default, because a box nobody can discover is a box an
    /// installer has to configure twice.
    #[test]
    fn discovery_is_on_unless_it_is_turned_off() {
        assert!(ShipSettings::default().announce);
        let off: ShipSettings =
            toml::from_str("announce = false").expect("a partial section fills its defaults");
        assert!(!off.announce);
        assert_eq!(off.ship_id, ShipSettings::default().ship_id);
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    /// Both ends of an open session: a box, and the Steuerbox it has approved.
    async fn an_open_session() -> (ShipConnection, ShipConnection) {
        let node = |name: &str| {
            let certificate = cert::self_signed(CertParams::new(name)).unwrap();
            Node::new(name, ShipTls::new(certificate), TrustStore::new())
        };
        let (here, there) = (node("hems_keepalive"), node("n:dso_Steuerbox"));
        here.trust_store().trust(there.ski());
        there.trust_store().trust(here.ski());
        let listener = here.listen("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (accepted, dialled) = tokio::join!(
            async { here.accept(listener.accept().await.unwrap().0).await },
            there.connect(address)
        );
        (accepted.unwrap(), dialled.unwrap())
    }

    const QUICK: KeepAlive = KeepAlive {
        interval: std::time::Duration::from_millis(400),
        answer: std::time::Duration::from_millis(300),
    };

    /// Whether the session is over within `limit`.
    async fn ends_within(connection: ShipConnection, limit: std::time::Duration) -> bool {
        let household = crate::Household::build(&crate::HouseholdConfig::default()).unwrap();
        let asset = AssetId::new("netzanschluss").unwrap();
        let mut registry = crate::drivers::Registry::new();
        let lpc = ems_drv::eebus::Lpc::new(
            asset.clone(),
            ems_drv::eebus::Use::Lpc,
            ems_core::prelude::Power::from_kw(10.5),
            std::time::Duration::from_hours(2),
            time::OffsetDateTime::now_utc(),
        );
        let driver = registry.register(Box::new(lpc), &household.site).unwrap();
        let registry = Arc::new(Mutex::new(registry));
        let (signal, _trigger) = Shutdown::channel();
        let session = session(connection, &registry, driver, &asset, &signal, QUICK);
        tokio::time::timeout(limit, session).await.is_ok()
    }

    #[tokio::test]
    async fn a_steuerbox_that_lost_its_power_gives_its_place_back() {
        let (here, _there) = Box::pin(an_open_session()).await;
        // The other end is still open and nobody reads it, which is what a peer
        // without power looks like from here.
        let limit = std::time::Duration::from_secs(10);
        assert!(Box::pin(ends_within(here, limit)).await);
    }

    #[tokio::test]
    async fn a_steuerbox_with_nothing_to_say_keeps_its_session() {
        let (here, mut there) = Box::pin(an_open_session()).await;
        let peer = tokio::spawn(async move { while there.recv().await.is_ok() {} });
        assert!(!Box::pin(ends_within(here, QUICK.interval * 6)).await);
        peer.abort();
    }
}
