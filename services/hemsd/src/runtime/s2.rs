//! Being managed by a Customer Energy Manager, and not only describing what
//! could be.
//!
//! `ems-flex` holds the whole of S2 (EN 50491-12-2) and holds it sans-I/O:
//! which control type each asset belongs to, the description a manager is sent,
//! the session that has the conversation, and the arithmetic that reads an
//! instruction back into watts. **This is the socket under it**, and being
//! driveable is the half that matters: S2's argument is that a device which says
//! what it can do can be planned by software that has never heard of it, and a
//! device that says so and then declines the consequence has made the argument
//! and kept the benefit for itself.
//!
//! The socket and nothing else. Every decision is `ems-flex`'s and
//! every *control* decision is the arbiter's — the same seam `runtime/ship.rs`
//! keeps for EEBUS, for the same reason: there is exactly one copy of the S2
//! state machine in the product, and it is the one the unit tests drive.
//!
//! # The path names the resource, because the wire does not
//!
//! S2 puts **one Resource Manager on one connection**: `ResourceManagerDetails`
//! identifies a single resource and the CEM selects a single control type for
//! it. A household is several resources, and no S2 message carries a resource
//! identifier — so one connection cannot carry a whole house, and something
//! outside the protocol has to say which resource a connection is about.
//!
//! The WebSocket path is that something: a manager opens `ws://<box>/s2/<asset>`
//! for each resource it drives, under the asset identifier the household's own
//! configuration already uses. The alternative — a listening port per resource —
//! is the same information expressed as a firewall rule, and it changes whenever
//! a household buys a battery. It rides on the shell's own listener, so the box
//! binds one socket and `matched-path` labels the route rather than every
//! asset's name.
//!
//! # It does not obey; it asks
//!
//! A decoded instruction becomes a [`ems_realtime::CemRequest`] in a map the
//! control loop reads, and the arbiter treats it as one more voice with an
//! opinion — above the plan the box makes for itself, below the person in the
//! kitchen, and below the guard absolutely. A manager cannot raise a § 14a
//! ceiling by asking nicely, because what it writes is a *desire* and
//! `[BK6-22-300 A1 4.6 S. 3]` is applied after every desire in the system.
//!
//! # Who may connect, and what that bounds
//!
//! A manager presents a credential the household issued it **by name**, which it
//! can list and withdraw (`runtime::access`). This route is inside
//! the same gate as every other one the daemon adds.
//!
//! The ranking is what bounds the worst case: everything a connected manager
//! does goes through the guard, so it cannot exceed a § 14a ceiling, a fuse, a
//! § 9 EEG cap or a device rating, cannot outlast its instruction's expiry, and
//! cannot overrule a person who presses *pause*. What it can do is spend a
//! household's money badly inside those bounds — which is why the surface is
//! **off by default**.
//!
//! # A manager that stops talking stops deciding
//!
//! Every request expires. A crashed manager, a cut cable or a lapsed certificate
//! would otherwise hold this household wherever it last said for as long as the
//! box runs — the § 14a failsafe's own failure with the ownership reversed. On
//! expiry the asset returns to the box's own plan with nothing to cancel, which
//! is how a household override behaves and for the same reason.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::{IntoResponse as _, Response};
use ems_core::prelude::{Asset, AssetId, Envelope, Site};
use ems_realtime::CemRequest;
use time::OffsetDateTime;
use tokio::sync::RwLock;

use crate::runtime::transport::Shared;

/// How the box lets a Customer Energy Manager drive it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct S2Settings {
    /// Whether the `/s2/{asset}` surface exists at all.
    ///
    /// **Off by default**, and that is a statement rather than caution. A
    /// household that has not connected a manager gains nothing from a socket
    /// that accepts one, and the box's own planner is what it is for. Turning it
    /// on is the household saying it has delegated the optimising to somebody
    /// else — which is a decision, and decisions are configuration.
    pub enabled: bool,
    /// How long an instruction is believed, in seconds.
    ///
    /// A quarter of an hour by default: one market interval, which is the grain
    /// a manager plans on and therefore the longest a silence can be mistaken
    /// for an intention. See the module note for why this is not optional.
    pub instruction_for_secs: u64,
    /// How often the household's own measurements are published to a connected
    /// manager, in seconds.
    ///
    /// Five. S2 owes a manager a status while the connection is up, and a
    /// manager planning against a fill level it last saw a minute ago is a
    /// manager planning against a different house.
    pub report_every_secs: u64,
}

impl Default for S2Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            instruction_for_secs: 15 * 60,
            report_every_secs: 5,
        }
    }
}

impl S2Settings {
    fn instruction_for(&self) -> time::Duration {
        time::Duration::seconds(i64::try_from(self.instruction_for_secs).unwrap_or(i64::MAX))
    }
}

/// What a connected manager is asking of this household, shared with the
/// control loop.
///
/// One lock over the whole map rather than one per asset: the control loop reads
/// all of it once a tick and a session writes one entry when an instruction
/// arrives, so the contended case is a read against a write that happens a few
/// times a quarter hour.
#[derive(Debug, Clone, Default)]
pub struct Cem {
    held: Arc<RwLock<Held>>,
}

/// An instruction this box accepted, and whether the manager has been told what
/// became of it.
#[derive(Debug, Clone)]
struct Outstanding {
    /// The instruction's own identifier, which is what an `InstructionStatusUpdate`
    /// is about.
    id: s2_kit::types::Id,
    /// What was asked, and until when it may be believed: the lease.
    request: CemRequest,
    /// A `PEBC` envelope's steps, each in force for its own interval and never
    /// past the lease. Empty for a power.
    steps: Vec<ems_flex::EnvelopeStep>,
    aborted_by: Option<String>,
    /// Whether the manager has already been told this one was overridden.
    ///
    /// Once, not once a second: a § 14a reduction lasts minutes and a status
    /// update every tick would be a Resource Manager shouting.
    told: bool,
}

impl Outstanding {
    /// What this instruction asks of the household at `now`, if anything.
    ///
    /// An envelope is a timeline: the step in force now, bounded by the lease.
    /// After its last step it bounds nothing, and the entry goes.
    fn current(&self, now: OffsetDateTime) -> Option<CemRequest> {
        let request = if self.steps.is_empty() {
            self.request
        } else {
            let step = self
                .steps
                .iter()
                .find(|step| step.from <= now && now < step.until)?;
            CemRequest::envelope(step.envelope, step.until.min(self.request.until))
        };
        request.is_live(now).then_some(request)
    }
}

/// The state behind [`Cem`].
#[derive(Debug, Default)]
struct Held {
    outstanding: BTreeMap<AssetId, Outstanding>,
    /// Assets a manager has selected a control type for, and the session that
    /// decides for each. A manager that reconnects before its old socket is
    /// seen to be dead has two sessions on one asset, and the newer one counts.
    active: BTreeMap<AssetId, u64>,
    /// The last session number given out.
    sessions: u64,
    /// Instructions this Resource Manager refused — an unknown actuator, a
    /// factor outside `[0, 1]`, a mode nobody described.
    ///
    /// Counted rather than only logged, because it is invisible from the
    /// manager's side: every one of them was answered politely, and a CEM that
    /// keeps addressing an actuator this household does not have is a
    /// commissioning fault nobody would otherwise see.
    refused: u64,
    /// Instructions this Resource Manager accepted and the arbiter cannot act
    /// on — an SG Ready mode, a programme start.
    ///
    /// The honest name for a boundary rather than a silence. The arbiter decides
    /// a *power* per asset; a relay state and the placement of a dishwasher
    /// programme are decided elsewhere (by the driver and by the planner
    /// respectively), and a manager driving those is being acknowledged and not
    /// carried out. A number that starts climbing is the feature somebody wants
    /// next, and it says so out loud instead of being invisible.
    unactioned: u64,
}

impl Cem {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What each manager is asking for now, as the arbiter wants it.
    ///
    /// Expired entries are dropped on the way past rather than swept on a timer
    /// of their own — the same rule [`crate::runtime::overrides::Overrides`]
    /// follows, and for the same reason: a sweep is a second place for the two
    /// to disagree about what *now* is.
    pub async fn active(&self, now: OffsetDateTime) -> BTreeMap<AssetId, CemRequest> {
        self.instructions(now)
            .await
            .into_iter()
            .map(|(asset, (_, request))| (asset, request))
            .collect()
    }

    pub(super) async fn instructions(
        &self,
        now: OffsetDateTime,
    ) -> BTreeMap<AssetId, (s2_kit::types::Id, CemRequest)> {
        let mut held = self.held.write().await;
        held.outstanding
            .retain(|_, entry| entry.current(now).is_some());
        held.outstanding
            .iter()
            .filter(|(_, entry)| entry.aborted_by.is_none())
            .filter_map(|(asset, entry)| Some((asset.clone(), (entry.id, entry.current(now)?))))
            .collect()
    }

    /// What the surface should say about itself.
    pub async fn status(&self, now: OffsetDateTime) -> CemStatus {
        let mut held = self.held.write().await;
        held.outstanding
            .retain(|_, entry| entry.current(now).is_some());
        CemStatus {
            connected: held.active.keys().map(ToString::to_string).collect(),
            instructing: held
                .outstanding
                .iter()
                .filter(|(_, entry)| entry.aborted_by.is_none())
                .map(|(asset, _)| asset.to_string())
                .collect(),
            overridden: held
                .outstanding
                .iter()
                .filter_map(|(asset, entry)| Some((asset.to_string(), entry.aborted_by.clone()?)))
                .collect(),
            refused: held.refused,
            unactioned: held.unactioned,
        }
    }

    /// A number for a session that is starting, higher than every earlier one.
    async fn next_session(&self) -> u64 {
        let mut held = self.held.write().await;
        held.sessions += 1;
        held.sessions
    }

    async fn instruct(
        &self,
        asset: AssetId,
        by: u64,
        request: CemRequest,
        steps: Vec<ems_flex::EnvelopeStep>,
        id: s2_kit::types::Id,
    ) {
        let mut held = self.held.write().await;
        if held.active.get(&asset) != Some(&by) {
            return;
        }
        held.outstanding.insert(
            asset,
            Outstanding {
                id,
                request,
                steps,
                aborted_by: None,
                told: false,
            },
        );
    }

    /// Abort only the instruction evaluated by the control tick. A replacement
    /// may arrive while the gateway is applying the previous request.
    pub async fn abort(&self, asset: &AssetId, id: s2_kit::types::Id, reason: &str) {
        let mut held = self.held.write().await;
        if let Some(entry) = held.outstanding.get_mut(asset)
            && entry.id == id
            && entry.aborted_by.is_none()
        {
            entry.aborted_by = Some(reason.to_owned());
        }
    }

    /// The instruction this asset owes the manager an abort for, if it owes one.
    ///
    /// Takes it: the answer is given once per instruction, not once per tick.
    async fn owed_abort(&self, asset: &AssetId) -> Option<(s2_kit::types::Id, String)> {
        let mut held = self.held.write().await;
        let outstanding = held.outstanding.get_mut(asset)?;
        let rule = outstanding.aborted_by.as_ref()?.clone();
        if outstanding.told {
            return None;
        }
        outstanding.told = true;
        Some((outstanding.id, rule))
    }

    /// This session decides for the asset from now on, unless a newer one does.
    async fn opened(&self, asset: &AssetId, by: u64) {
        let mut held = self.held.write().await;
        let owner = held.active.entry(asset.clone()).or_insert(by);
        if *owner < by {
            *owner = by;
            held.outstanding.remove(asset);
        }
    }

    /// Whether a newer session has taken this asset over.
    async fn superseded(&self, asset: &AssetId, by: u64) -> bool {
        let held = self.held.read().await;
        held.active.get(asset).is_some_and(|owner| *owner > by)
    }

    /// A session ended: the manager stops deciding for that asset **now**
    /// rather than when its last instruction would have expired.
    ///
    /// A closed connection is a manager that has said something, and what it has
    /// said is that it is no longer managing. Letting the last instruction run
    /// out its quarter hour would keep a household at a setpoint chosen by a
    /// process that is gone.
    async fn closed(&self, asset: &AssetId, by: u64) {
        let mut held = self.held.write().await;
        if held.active.get(asset) == Some(&by) {
            held.active.remove(asset);
            held.outstanding.remove(asset);
        }
    }

    async fn refused(&self) {
        self.held.write().await.refused += 1;
    }

    async fn unactioned(&self) {
        self.held.write().await.unactioned += 1;
    }
}

/// What the local API says about the managers connected to this box.
#[derive(Debug, Clone, Default, serde::Serialize, schemars::JsonSchema)]
pub struct CemStatus {
    /// Assets a manager has opened a session on and chosen a control type for.
    pub connected: Vec<String>,
    /// Assets with an unexpired manager instruction still in force.
    pub instructing: Vec<String>,
    /// Reason an instruction was aborted. Kept until replacement, expiry or disconnect.
    pub overridden: std::collections::BTreeMap<String, String>,
    /// Instructions refused since the box started.
    pub refused: u64,
    /// Instructions accepted that the arbiter does not act on.
    pub unactioned: u64,
}

/// Everything a session needs that is not in the message.
#[derive(Clone)]
pub struct Surface {
    site: Arc<Site>,
    registry: Shared,
    cem: Cem,
    settings: S2Settings,
}

impl Surface {
    /// The S2 surface of one household.
    #[must_use]
    pub fn new(site: Arc<Site>, registry: Shared, cem: Cem, settings: S2Settings) -> Self {
        Self {
            site,
            registry,
            cem,
            settings,
        }
    }
}

/// The route a manager connects to.
///
/// Merged into the shell's own router, so the S2 surface is on the socket the
/// box already binds.
pub fn router(surface: Surface) -> axum::Router {
    axum::Router::new()
        .route("/s2/{asset}", axum::routing::get(upgrade))
        .with_state(surface)
}

/// Accept the WebSocket, or refuse an asset this household does not have.
///
/// The session runs inside a span carrying the **subject** of the credential
/// that opened it — `cem:<name>` for a connected manager, `site:<id>` for the
/// household's own — so every line the session logs, every instruction among
/// them, says who sent it. The bearer layer resolved the credential already and
/// hands it on; a session with none (a router mounted without the layer, which
/// `main` never builds) is logged as `unattributed` rather than as nobody.
async fn upgrade(
    State(surface): State<Surface>,
    Path(asset): Path<String>,
    caller: Option<axum::Extension<ems_service::auth::Authority>>,
    lease: Option<axum::Extension<super::access::Lease>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Ok(id) = AssetId::new(&asset) else {
        return (
            axum::http::StatusCode::NOT_FOUND,
            format!("`{asset}` is not a valid asset identifier"),
        )
            .into_response();
    };
    if surface.site.asset(&id).is_none() {
        return (
            axum::http::StatusCode::NOT_FOUND,
            format!("this household has no asset called `{id}`"),
        )
            .into_response();
    }
    let subject = caller.map_or_else(
        || "unattributed".to_owned(),
        |axum::Extension(authority)| authority.subject().to_owned(),
    );
    let span = tracing::info_span!("s2", asset = %id, %subject);
    let lease = lease.map(|axum::Extension(lease)| lease);
    upgrade.on_upgrade(move |socket| {
        tracing::Instrument::instrument(serve(surface, id, socket, lease), span)
    })
}

/// One connection, for as long as it lasts.
///
/// The pump is four lines and the order of them is the protocol: whatever the
/// session has queued goes out, one message comes in, the session is told about
/// it, and whatever it produced goes out on the next turn. The **Resource
/// Manager speaks first** — S2 makes its handshake the one that must carry a
/// version list — so [`ems_flex::Session::open`] is called before anything is
/// read.
///
/// It ends with the credential that opened it, and when the manager opens a newer
/// session on the same asset.
async fn serve(
    surface: Surface,
    asset: AssetId,
    mut socket: WebSocket,
    lease: Option<super::access::Lease>,
) {
    let now = OffsetDateTime::now_utc();
    let Some(mut session) = session_for(&surface.site, &asset, now) else {
        tracing::warn!(%asset, "this asset has no S2 description, so there is nothing to manage");
        return;
    };
    tracing::info!(%asset, control_type = ?session.control_type(), "a Customer Energy Manager connected");
    session.open(now);
    let number = surface.cem.next_session().await;
    let withdrawn = async {
        match &lease {
            Some(lease) => lease.withdrawn().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(withdrawn);

    let mut reports = tokio::time::interval(std::time::Duration::from_secs(
        surface.settings.report_every_secs.max(1),
    ));
    reports.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        // Everything queued, before anything is awaited: a handshake that sat in
        // an outbox until the peer happened to say something would be a session
        // neither side opens.
        while let Some(out) = session.poll_transmit() {
            if socket
                .send(WsMessage::Text(axum::extract::ws::Utf8Bytes::from(
                    out.text,
                )))
                .await
                .is_err()
            {
                break;
            }
        }

        // An acknowledgement that is overdue, or a scheduled instruction that is
        // due. Wall-clock, so never more than a report interval: a clock stepped
        // forward must not turn the next wake into a long sleep.
        let wake = session.poll_timeout().map_or(MAX_WAKE, |at| {
            std::time::Duration::try_from(at - OffsetDateTime::now_utc())
                .unwrap_or(std::time::Duration::ZERO)
                .min(MAX_WAKE)
        });

        tokio::select! {
            () = &mut withdrawn => {
                tracing::info!(%asset, "the credential this session opened with was withdrawn");
                break;
            }
            incoming = socket.recv() => {
                let now = OffsetDateTime::now_utc();
                match incoming {
                    // A frame that is not an S2 message is answered and reported
                    // by the session, not dropped: a manager speaking a dialect of
                    // the schema learns which property it got wrong.
                    Some(Ok(WsMessage::Text(text))) => session.on_text(text.as_str(), now),
                    // A close frame, a ping/pong the library already answered, or
                    // a binary frame S2's JSON binding does not use.
                    Some(Ok(WsMessage::Close(_))) | None => session.transport_closed(now),
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        tracing::info!(%asset, %error, "the manager's connection ended");
                        session.transport_closed(now);
                    }
                }
            }
            () = tokio::time::sleep(wake) => session.on_timeout(OffsetDateTime::now_utc()),
            _ = reports.tick() => {
                if surface.cem.superseded(&asset, number).await {
                    tracing::info!(%asset, "a newer session decides for this asset");
                    break;
                }
                let now = OffsetDateTime::now_utc();
                let report = report_of(&surface, &asset, now).await;
                session.report(&report, now);
                // …and the answer to the question an `Accepted` leaves open.
                // S2 answers an instruction twice on purpose — "I read it" is
                // about the wire and "I will do it" is about the household — and
                // this is the second answer arriving late, which is the only
                // honest time for it: a network operator's reduction lands after
                // the instruction was accepted, and a manager that is never told
                // is a manager selling flexibility the grid has taken back.
                if let Some((instruction, rule)) = surface.cem.owed_abort(&asset).await {
                    tracing::info!(
                        %asset, %rule,
                        "telling the manager its instruction was overridden"
                    );
                    session.instruction_became(
                        instruction,
                        s2_kit::types::common::InstructionStatus::Aborted,
                        now,
                    );
                }
            }
        }

        if apply(
            &surface,
            &asset,
            number,
            session.drain(),
            OffsetDateTime::now_utc(),
        )
        .await
        {
            break;
        }
    }

    surface.cem.closed(&asset, number).await;
    tracing::info!(%asset, "the Customer Energy Manager's session ended");
}

/// The longest the S2 loop sleeps without looking at its session's deadlines.
const MAX_WAKE: std::time::Duration = std::time::Duration::from_secs(1);

/// The session this household would offer for one asset.
///
/// Built per connection rather than kept, because a description is a statement
/// about *now*: a charge point with a car on it is a store and the same charge
/// point without one is an envelope, and a manager that reconnects after the car
/// left must be told about the charge point that is actually there.
fn session_for(site: &Site, asset: &AssetId, now: OffsetDateTime) -> Option<ems_flex::Session> {
    let modes = BTreeMap::new();
    let context = ems_flex::DescribeContext::new(now, now + time::Duration::days(1), &modes);
    ems_flex::sessions_for(site, &context)
        .into_iter()
        .find(|s| s.asset() == asset)
}

/// What the household knows about one resource.
async fn report_of(surface: &Surface, asset: &AssetId, now: OffsetDateTime) -> ems_flex::Report {
    let observed = {
        let mut registry = surface.registry.lock().await;
        registry.observe(None, now)
    };
    let Some(measurement) = observed.state.asset(asset) else {
        // A resource nobody metered reports nothing rather than reporting zero —
        // the same rule the guard applies to a silent device, and the same
        // reason: a manager told a battery is at 0 kWh will plan to fill it.
        return ems_flex::Report::default();
    };
    ems_flex::Report {
        power: measurement.power,
        fill: fill_of(surface.site.asset(asset), measurement),
    }
}

/// How full a store is, in the unit its own S2 description declared.
///
/// Every description states its `fill_level_range` in kilowatt-hours — of
/// electricity for a battery, of heat for a tank — so this has to produce the
/// same unit or a manager will plan against a number that is not on the scale it
/// was given.
///
/// **The charge point is not here**, and that is a consequence of how it is
/// described rather than an omission. A wallbox becomes an S2 *store* only when
/// a car with a departure time is on it ([`ems_flex::DescribeContext`]), and
/// this surface describes one without — so it is offered as a `PEBC` envelope,
/// which a manager bounds rather than fills, and an envelope has no fill level
/// to report. Offering it as a store would mean answering *how many
/// kilowatt-hours is it holding*, and a state of charge with no pack size behind
/// it cannot: the capacity is the planner's input, not the site's.
fn fill_of(asset: Option<&Asset>, measurement: &ems_core::prelude::Measurement) -> Option<f64> {
    match asset? {
        Asset::Battery(b) => Some(measurement.soc?.fraction() * b.capacity.kwh()),
        Asset::Dhw(t) => Some(t.stored_heat(measurement.temperature_c?).kwh()),
        _ => None,
    }
}

/// Turn what the session decided into what the arbiter reads.
///
/// Returns whether the session is over.
async fn apply(
    surface: &Surface,
    asset: &AssetId,
    number: u64,
    events: Vec<ems_flex::SessionEvent>,
    now: OffsetDateTime,
) -> bool {
    use ems_flex::{Instructed, SessionEvent};
    let until = now + surface.settings.instruction_for();
    let mut closed = false;
    for event in events {
        match event {
            SessionEvent::Ready(control) => {
                tracing::info!(%asset, ?control, "the manager selected a control type");
                surface.cem.opened(asset, number).await;
            }
            SessionEvent::Instructed {
                wanted,
                instruction,
                ..
            } => match wanted {
                Instructed::Power(power) => {
                    tracing::info!(%asset, %power, "the manager asked for a power");
                    surface
                        .cem
                        .instruct(
                            asset.clone(),
                            number,
                            CemRequest::power(power, until),
                            Vec::new(),
                            instruction,
                        )
                        .await;
                }
                Instructed::Envelope(envelope_instruction) => {
                    match envelope_of(&surface.site, asset, &envelope_instruction, now) {
                        Some((first, steps)) => {
                            tracing::info!(%asset, envelope = ?first, steps = steps.len(), "the manager sent an envelope");
                            surface
                                .cem
                                .instruct(
                                    asset.clone(),
                                    number,
                                    CemRequest::envelope(first, until),
                                    steps,
                                    instruction,
                                )
                                .await;
                        }
                        None => surface.cem.unactioned().await,
                    }
                }
                // Acknowledged on the wire and not acted on here: see
                // [`Held::unactioned`] for where each of these is decided
                // instead, and why counting it is the honest answer.
                Instructed::SgReady(_) | Instructed::Start(_) => {
                    tracing::info!(
                        %asset,
                        "the manager sent an instruction the arbiter does not act on"
                    );
                    surface.cem.unactioned().await;
                }
            },
            SessionEvent::Refused { reason, .. } => {
                tracing::warn!(%asset, %reason, "an instruction from the manager was refused");
                surface.cem.refused().await;
            }
            SessionEvent::Released => {
                // The same clearing a closed connection gets, and for the same
                // reason: a manager has said something, and what it has said is
                // that it is no longer managing this resource. The *connection*
                // stays up — it may want the measurements, and it may select
                // again — so this is deliberately not `closed = true`.
                tracing::info!(%asset, "the manager handed the resource back");
                surface.cem.closed(asset, number).await;
            }
            SessionEvent::Noted(note) => tracing::info!(%asset, %note, "S2"),
            SessionEvent::Closed(reason) => {
                if matches!(reason, s2_kit::session::CloseReason::TransportClosed) {
                    tracing::info!(%asset, "the manager's connection closed");
                } else {
                    tracing::warn!(%asset, %reason, "the S2 session ended");
                }
                closed = true;
            }
        }
    }
    closed
}

/// The interval a `PEBC` instruction leaves this asset at `now`, in the load
/// convention, and every step of it.
fn envelope_of(
    site: &Site,
    asset: &AssetId,
    instruction: &s2_kit::types::pebc::Instruction,
    now: OffsetDateTime,
) -> Option<(Envelope, Vec<ems_flex::EnvelopeStep>)> {
    let asset = site.asset(asset)?;
    let mode = asset.meta().phases.default_mode();
    let steps = ems_flex::envelope_steps(instruction, asset, mode).ok()?;
    let first = steps
        .iter()
        .find(|step| step.from <= now && now < step.until)?
        .envelope;
    Some((first, steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ems_core::prelude::{Envelope, Power};
    use time::macros::datetime;

    const T0: OffsetDateTime = datetime!(2026-06-01 12:00 UTC);

    fn ceiling(kw: f64) -> Envelope {
        Envelope::new(Power::ZERO, Power::from_kw(kw))
    }

    /// Two quarter hours of envelope, held under a lease of `lease` minutes.
    fn held(lease: i64) -> Outstanding {
        let step = |from: i64, kw| ems_flex::EnvelopeStep {
            from: T0 + time::Duration::minutes(from),
            until: T0 + time::Duration::minutes(from + 15),
            envelope: ceiling(kw),
        };
        Outstanding {
            id: s2_kit::types::Id::generate(),
            request: CemRequest::envelope(ceiling(4.2), T0 + time::Duration::minutes(lease)),
            steps: vec![step(0, 4.2), step(15, 1.4)],
            aborted_by: None,
            told: false,
        }
    }

    #[tokio::test]
    async fn a_dead_socket_does_not_take_the_managers_new_session_with_it() {
        let cem = Cem::new();
        let car = AssetId::new("car").expect("valid");
        let now = OffsetDateTime::now_utc();
        let ask = |by| {
            cem.instruct(
                car.clone(),
                by,
                CemRequest::power(Power::from_kw(4.0), now + time::Duration::minutes(15)),
                Vec::new(),
                s2_kit::types::Id::generate(),
            )
        };
        let old = cem.next_session().await;
        cem.opened(&car, old).await;
        ask(old).await;
        assert_eq!(cem.instructions(now).await.len(), 1);

        let new = cem.next_session().await;
        cem.opened(&car, new).await;
        assert!(cem.superseded(&car, old).await);
        assert!(!cem.superseded(&car, new).await);
        ask(old).await;
        assert!(
            cem.instructions(now).await.is_empty(),
            "the old one decides nothing"
        );

        ask(new).await;
        cem.closed(&car, old).await;
        assert_eq!(cem.instructions(now).await.len(), 1);
        cem.closed(&car, new).await;
        assert!(cem.instructions(now).await.is_empty());
    }

    #[test]
    fn an_envelope_is_followed_step_by_step_and_never_past_its_lease() {
        let entry = held(60);
        let at = |m| {
            entry
                .current(T0 + time::Duration::minutes(m))
                .map(|r| r.envelope)
        };
        assert_eq!(at(5), Some(Some(ceiling(4.2))));
        assert_eq!(
            at(20),
            Some(Some(ceiling(1.4))),
            "the second step, not the first held on"
        );
        assert_eq!(
            at(31),
            None,
            "after its last step an envelope bounds nothing"
        );

        let short = held(20);
        assert_eq!(
            short.current(T0 + time::Duration::minutes(25)),
            None,
            "a manager that stops talking stops deciding, whatever its envelope said"
        );
    }
}
