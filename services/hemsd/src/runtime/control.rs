//! Guard and arbiter, once a control period, against a real clock.
//!
//! The simulated day runs this same pair a minute at a time in virtual time.
//! What changes here is only where the numbers come from — the drivers rather
//! than a scenario — and the fact that the loop can fall behind, which is the
//! one failure a simulated day cannot have.
//!
//! # The order is the guard's, and nothing here may reorder it
//!
//! 1. Everything the drivers have said is drained into `SiteState` and
//!    `GridLimits`: what the house is doing, and what the network operator is
//!    asking for.
//! 2. The arbiter decides, which internally runs the guard first and narrows
//!    every desire into what the grid, the fuses and the hardware leave open.
//! 3. The setpoints go back to the drivers.
//!
//! Step 2 is `ems-realtime`'s and takes time as a parameter, so the property
//! that no input can make it exceed a grid limit is a unit test rather than a
//! hope about this file. What this file adds is the clock and the sockets.
//!
//! # Falling behind is a measurement, not a panic
//!
//! A control period is a promise the guard's arithmetic depends on: "stop
//! discharging once the reserve is reached" is turned into a bound on *power*
//! by assuming the value will be held for one period. A loop that took two
//! periods over a tick would break that assumption silently. So the tick is
//! scheduled on an interval that **skips** rather than bursts, and the overruns
//! are counted — [`Status::overruns`] is the number, and it belongs on a screen.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use ems_core::prelude::{AssetId, Energy, Power, Site, Slot, ThermalMode, UserOverride};
use ems_realtime::guard::GuardConfig;
use ems_realtime::{Arbiter, ArbiterConfig, PhaseState, Tick};
use ems_service::{Health, Shutdown};
use time::OffsetDateTime;
use tokio::sync::Mutex;

/// How often this household has been reduced, and when.
///
/// Counted over the box's own `[A1 7.2]` record. Only a **network operator's**
/// reduction counts: a record opened because the manager was holding *itself* at
/// its failsafe value is a fact about a lost heartbeat, and reporting it here
/// would tell a household the operator intervened on a day nobody did.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct Exposure {
    /// How many days of record the figures are drawn from.
    ///
    /// The denominator, on the report. A share whose denominator is invisible
    /// cannot be wrong, which is the lesson the forecast scores learned.
    pub days_of_record: i64,
    /// Hours the household was reduced for, over that record.
    pub hours_reduced: f64,
    /// The quarter hour of the local day it happens in most often — `None`
    /// where it has never happened.
    ///
    /// The single most useful sentence a household can be told about § 14a:
    /// *your operator reduces you at teatime, four times in five.*
    pub busiest_quarter_hour: Option<u32>,
    /// How often a reduction is in force in that quarter hour, in `[0, 1]`.
    pub busiest_frequency: f64,
    /// The ceiling typically commanded there.
    pub typical_ceiling_kw: Option<f64>,
}

use crate::config::ControlSettings;
use crate::drivers::Observed;
use crate::runtime::transport::Shared;

/// What the control loop has decided, as a screen would show it.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// Device-confirmed setting and last confirmation time for the managed pack.
    pub storage_feedback: Option<(AssetId, ems_drv::StorageFeedback)>,
    /// Device writes are disabled by the commissioning configuration.
    pub shadow: bool,
    /// When the last tick ran.
    pub at: Option<OffsetDateTime>,
    /// What every asset was last told, in watts.
    pub commanded: BTreeMap<AssetId, Power>,
    /// The assets no driver has been heard from.
    ///
    /// Each of these is a device the guard is being conservative about, and
    /// being conservative costs the household money — so it is a number the
    /// household is entitled to see rather than one buried in a log line.
    pub silent: Vec<AssetId>,
    /// Devices whose available power is a nameplate rather than a reading.
    pub assumed_available: Vec<AssetId>,
    /// Controllable devices whose **consumption** the guard had to assume,
    /// because nothing measured them.
    ///
    /// P5's other half. The guard cannot refuse: a missing measurement still has
    /// to produce a number, so a silent controllable device is taken to be
    /// drawing its nameplate power — the safe answer and an expensive one. Every
    /// watt assumed here is § 14a budget spent on a device that may be doing
    /// nothing, and the household's car charges more slowly for it.
    ///
    /// Distinct from `assumed_available`, which is the *generation* side and
    /// comes from the drivers — an inverter that cannot say what it could
    /// produce. Two faults with two remedies, so reporting one of them is
    /// reporting neither.
    pub assumed_nominal: Vec<AssetId>,
    /// Devices that answered their last setpoint and did not act on it, with
    /// what they said about it.
    ///
    /// The seam this whole loop is otherwise blind at. A driver that reports a
    /// refusal is easy; a device that acknowledges a write, stores the
    /// setpoint and never switches it on answers exactly like one that obeyed,
    /// and the disagreement surfaces hours later as a meter that will not
    /// match the plan. It is separate from `silent` on purpose: a silent device
    /// is a network fault, and one of these is a device that has to be
    /// commanded some other way.
    pub disobedient: std::collections::BTreeMap<AssetId, String>,
    /// Controllable assets no driver speaks for.
    ///
    /// The arbiter decides a setpoint for each of these on every tick and has
    /// nowhere to send it. It is a configuration fact rather than a fault, so it
    /// is a number here rather than a log line repeated every second — but it is
    /// the first thing to look at when a device is not doing what the screen
    /// says it was told to.
    pub undriven: Vec<AssetId>,
    /// Last measurement timestamps including devices that are now silent.
    pub last_measured: BTreeMap<AssetId, OffsetDateTime>,
    /// Operator feed-in instruction before applying other export constraints.
    pub feed_in_ceiling: Option<Power>,
    /// The § 14a ceiling in force, if any.
    pub steuve_ceiling: Option<Power>,
    /// How much the controllable devices may draw in total, surplus included.
    pub steuve_budget: Option<Power>,
    /// The netzwirksamer Leistungsbezug measured now, `[A1 2.3]`.
    pub netzwirksam: Option<Power>,
    /// How far the measured grid power is from the sum of the measured assets.
    ///
    /// A residual that is not near zero means a meter is missing or mis-signed,
    /// which is the commissioning fault that is hardest to see from a working
    /// screen: every individual number looks plausible.
    pub balance_residual: Option<Power>,
    /// How long the box has been running without a plan, in minutes.
    ///
    /// The seam this daemon is most likely to be quietly broken at. A box that
    /// never plans looks exactly like one that plans badly, and the difference
    /// is a whole tariff's worth of money.
    pub minutes_without_a_plan: i64,
    /// How many ticks took longer than a control period.
    pub overruns: u64,
    /// How exposed this household is to § 14a control, from its own record.
    ///
    /// `None` until the box has looked. It is the household's own question —
    /// *how often does my operator actually reduce me, and when* — and the box
    /// is the only thing that can answer it: `[A1 8.4]`'s publication is a
    /// monthly aggregate per Netzbereich with no timestamps in it, so the only
    /// window-shaped record of what happened to **this** connection is the
    /// `[A1 7.2]` evidence the box keeps for two years anyway.
    ///
    /// It is reported and **not planned against**, and that is a measurement
    /// rather than a reservation: planning around it was built, measured on four
    /// scenarios and removed, because a § 14a reduction lands in the evening
    /// peak — which is exactly where a dynamic tariff has already told the plan
    /// not to be.
    pub exposure: Option<Exposure>,
    /// What a connected Customer Energy Manager is doing, where one is
    /// connected. Empty on a box with no S2 surface.
    pub cem: crate::runtime::s2::CemStatus,
    /// Assets whose setpoint the **guard** is holding, named by the rule doing
    /// it.
    ///
    /// Every asset, not only the managed ones: it is the answer to *why is my
    /// car charging slowly*, which is the commonest question a household has and
    /// the one a screen of watts cannot answer. `runtime::s2` reads it to tell a
    /// Customer Energy Manager that its instruction was overridden.
    pub overriding: BTreeMap<AssetId, String>,
    /// Why each asset was told what it was told — the reason its setpoint
    /// carries, for the household page to render as a sentence.
    pub reasons: BTreeMap<AssetId, ems_core::setpoint::Reason>,
    /// What the grid meter read this tick: positive draws from the grid.
    pub grid: Option<Power>,
    /// The minimum power the household is owed under a reduction, `[A1 4.5]`.
    pub minimum: Option<Power>,
    /// Whether the box is in failsafe: no heartbeat from the network
    /// operator's control box, so the stored failsafe value stands in.
    pub in_failsafe: bool,
    /// The last day the box closed, as it reported it to the fleet.
    pub last_day: Option<crate::month::ClosedDay>,
    /// What each asset's own meter read this tick, and its state of charge
    /// where it has one.
    pub readings: BTreeMap<AssetId, (Option<Power>, Option<f64>)>,
    /// What the plan in force expects the horizon to cost, euros.
    ///
    /// The plan's own arithmetic, and every term of the objective is a term of
    /// it — the battery wear, the discomfort and the service the plan decided
    /// not to deliver as well as the electricity. A saving that left them out
    /// would be a discount the plan helped itself to.
    pub plan_expected_eur: Option<f64>,
    /// What the same horizon would cost with no energy manager, euros.
    pub plan_baseline_eur: Option<f64>,
    /// What the roof has been doing against its own baseline.
    ///
    /// Updated on the local-day boundary, because a performance ratio is a daily
    /// figure. `None` until the box has closed its first day.
    pub roof_health: Option<ems_forecast::Health>,
}

/// The household this loop is deciding for, and the two facts about it that are
/// settled before the first tick.
///
/// One struct rather than three parameters because none of them changes while
/// the box runs, and threading three constants through every call is how a
/// fourth gets added in the wrong order.
#[derive(Debug, Clone)]
pub struct Managed {
    /// Commissioned battery requiring a fresh decision to renew its control.
    pub storage_control: Option<AssetId>,
    /// Observe device telemetry and keep all planned actions hypothetical.
    pub shadow: bool,
    /// The only flexible device on this site, if any, is solar generation.
    pub can_replay: bool,
    /// A single battery whose grid purchases and returned energy can be distinguished.
    pub can_trace_storage: bool,
    /// The installation.
    pub site: Site,
    /// Which asset is the meter at the connection point.
    ///
    /// Named rather than inferred: `[A1 2.3]` is measured there and nowhere
    /// else, and deducing the most important fact in the system from an asset
    /// kind is how a second `MeterRole::GridConnection` on a sub-panel silently
    /// becomes the connection point.
    pub grid_meter: Option<AssetId>,
    /// The controllable assets no driver speaks for, as found at start-up.
    pub undriven: Vec<AssetId>,
    /// Which asset the roof is, where the household has one.
    pub pv: Option<AssetId>,
    /// The storage system, whose own flows MiSpeL counts apart — where the
    /// household has one.
    pub battery: Option<AssetId>,
    /// The charge point, likewise.
    pub evse: Option<AssetId>,
    /// The heat pump, whose draw and room temperature are what identify the
    /// building — where the household has one and something is measuring it.
    pub heat_pump: Option<AssetId>,
    /// How the network operator addresses this site, `[A1 4.4]` — which the
    /// evidence record has to state, because the minimum a reduction may not go
    /// below depends on it.
    pub control_mode: ems_grid::para14a::ControlMode,
    /// What the geometric model said the roof would make in each slot, shared
    /// with the planner that computed it.
    ///
    /// The corrector is taught against **this**, not against a fresh clear-sky
    /// number: the residual it exists to learn is the roof's, and comparing a
    /// cloudy afternoon with a clear-sky model would teach it the weather.
    pub modelled_pv: Arc<tokio::sync::RwLock<BTreeMap<Slot, f64>>>,
    /// The bands the standing plan was made against, for the box to score
    /// itself once each slot has happened.
    ///
    /// The forecast that was **acted on**, not a fresh one: a score of a band
    /// nobody planned against says nothing about the plan.
    pub bands: Arc<tokio::sync::RwLock<crate::runtime::day::PublishedBands>>,
    /// The outdoor temperature the plan was made against, by slot.
    ///
    /// The house is learned from it. Same argument as `modelled_pv`: a loop
    /// that fetched its own weather on the slot boundary would identify the
    /// building against one series and plan it against another.
    pub outdoor: Arc<tokio::sync::RwLock<BTreeMap<Slot, f64>>>,
    /// The irradiance on the building's glazing the plan was made against, by
    /// slot, W/m² — what the solar aperture is identified against.
    pub window: Arc<tokio::sync::RwLock<BTreeMap<Slot, f64>>>,
}

/// The state this loop shares with the rest of the box.
///
/// Four handles, and each is shared with exactly one other task: the drivers
/// with their transports, the status with the HTTP surface, the plan and the
/// learning with the planner. Bundled because they are always passed together
/// and a loop that took them one by one is a loop somebody eventually passes in
/// the wrong order.
pub struct Live {
    /// The drivers, shared with their transport tasks.
    pub registry: Shared,
    /// What the last tick decided, for the API and the health surface.
    pub status: Arc<Mutex<Status>>,
    /// The plan in force, published by the planner.
    pub plan: Arc<tokio::sync::RwLock<Option<ems_core::prelude::Plan>>>,
    /// Effective prices used to annotate metered quarters. Missing spot or
    /// support values remain unknown while measured energy is recorded.
    pub prices: Arc<tokio::sync::RwLock<Option<ems_tariff::PriceStack>>>,
    /// What the box has learned about its own roof and household.
    pub learned: Arc<Mutex<crate::runtime::planner::Learned>>,
    /// The box's own two years, where it has one.
    pub store: Option<Arc<Mutex<crate::store::Store>>>,
    /// The one-second measurement series, where the box keeps one.
    ///
    /// Separate from `store` and not behind the same lock: it is written on
    /// every tick and the evidence record is written on a state change, so
    /// sharing a lock would make the rarer and more important write wait behind
    /// the commonest one.
    pub series: Option<Arc<crate::series::Series>>,
    /// What the household itself has asked for, shared with the HTTP surface.
    pub overrides: crate::runtime::overrides::Overrides,
    /// The household’s car price cap is enforced even during fallback.
    pub goals: crate::home::Goals,
    /// What a connected Customer Energy Manager has asked for, shared with the
    /// S2 surface.
    ///
    /// Empty and inert on a box with no manager, which is the default: the
    /// arbiter reads an empty map and every asset keeps the plan the box made
    /// for itself.
    pub cem: crate::runtime::s2::Cem,
}

/// Run the guard and the arbiter until the process is asked to stop.
pub async fn run(
    managed: Managed,
    shared: Live,
    settings: ControlSettings,
    health: Health,
    shutdown: Shutdown,
) {
    let Live {
        registry,
        status,
        plan,
        prices,
        learned,
        store,
        series,
        overrides,
        goals,
        cem,
    } = shared;
    let arbiter = Arbiter::new(ArbiterConfig {
        guard: GuardConfig {
            // The guard needs the period as arithmetic and not only as a
            // schedule: a bound on a state is a bound on a rate only once you
            // know how long the rate is held for.
            tick_period: settings.tick_period(),
            ..GuardConfig::default()
        },
        ..ArbiterConfig::default()
    });

    let period = std::time::Duration::from_secs(settings.tick_period_s.max(1));
    let mut ticker = tokio::time::interval(period);
    // Skip rather than burst. The default behaviour of a tokio interval is to
    // fire immediately for every missed tick, which after a pause would run the
    // guard several times against the same measurements and then command a
    // device from a decision that was already stale — the opposite of catching
    // up.
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let started = OffsetDateTime::now_utc();

    let mut carried = carried_from(started);
    let mut last_tick: Option<std::time::Instant> = None;
    if let Some(store) = &store {
        catch_up(
            &mut *store.lock().await,
            &managed.site.id.to_string(),
            started,
        );
        match store.lock().await.closed_days() {
            Ok(mut days) => carried.last_day = days.pop(),
            Err(error) => tracing::warn!(%error, "the latest closed receipt could not be read"),
        }
    }

    loop {
        tokio::select! {
            biased;
            () = shutdown.clone().wait() => {
                tracing::info!("the control loop is stopping");
                return;
            }
            _ = ticker.tick() => {}
        }
        let now = OffsetDateTime::now_utc();
        let began = std::time::Instant::now();
        let dt = last_tick.map_or(period, |last| held_for(began - last, period));
        last_tick = Some(began);

        // The same rule, one voice down: an instruction a manager has stopped
        // renewing drops out here rather than being cancelled, and the asset
        // goes back to the box's own plan. See `runtime::s2`.
        let instructions = cem.instructions(now).await;
        let instructed = instructions
            .iter()
            .map(|(asset, (_, request))| (asset.clone(), *request))
            .collect();
        let held = plan.read().await;
        let (screen, silent) = tick(
            &arbiter,
            &managed,
            &registry,
            &overrides,
            &goals,
            instructed,
            cem.status(now).await,
            held.as_ref(),
            &learned,
            &prices,
            store.as_ref(),
            series.as_deref(),
            &mut carried,
            dt,
            now,
        )
        .await;
        drop(held);

        let elapsed = began.elapsed();
        if elapsed > period {
            carried.overruns += 1;
            tracing::warn!(
                took_ms = elapsed.as_millis(),
                period_ms = period.as_millis(),
                "a control tick took longer than its period"
            );
        }
        tell_the_manager(&cem, instructions, &screen).await;
        report_health(&health, &screen, silent, now);
        *status.lock().await = screen;
    }
}

/// How long the last tick's readings stand for.
///
/// The time that really passed, so a tick that ran late loses no energy, and
/// one period where it was longer than a reading can speak for: a box that was
/// suspended for an hour did not measure that hour.
fn held_for(elapsed: Duration, period: Duration) -> Duration {
    if elapsed <= (period * 3).max(Duration::from_secs(10)) {
        elapsed
    } else {
        period
    }
}

/// What the loop carries between ticks, on the tick it starts.
///
/// A constructor rather than an initialiser in the middle of `run`: it is
/// thirty lines of zeroes with two facts in it — the slot and the local day
/// the box woke up in — and burying them in the loop that uses them is how the
/// two get out of step with the boundary that resets the rest.
fn carried_from(started: OffsetDateTime) -> Carried {
    Carried {
        last_day: None,
        roof_health: None,
        exposure: None,
        exposure_at: None,
        previous: BTreeMap::new(),
        phases: BTreeMap::new(),
        thermal: BTreeMap::new(),
        delivered: BTreeMap::new(),
        delivered_slot: Slot::containing(started),
        slot_price: None,
        replay: super::day::replay::Capture::default(),
        storage_trace: super::day::storage::Capture::default(),
        local_day: ems_core::calendar::local_day(started),
        // A box that has just started did not watch the earlier part of today,
        // and saying so is the difference between "nothing went wrong" and
        // "nobody was looking".
        unplanned: crate::runtime::day::Unplanned::resumed(),
        clipping: crate::runtime::day::Clipping::default(),
        feed_in: crate::runtime::day::FeedIn::default(),
        scored: crate::runtime::day::Scored::default(),
        overruns: 0,
        pv_wh: 0.0,
        pv_seen: Duration::ZERO,
        load_wh: 0.0,
        indoor_c_sum: 0.0,
        indoor_seen: Duration::ZERO,
        outdoor_c_sum: 0.0,
        outdoor_seen: Duration::ZERO,
        heat_pump_wh: 0.0,
        seen: Duration::ZERO,
        grid_measured_seen: Duration::ZERO,
        grid_draw_wh: 0.0,
        grid_feed_wh: 0.0,
        device_draw_wh: 0.0,
        device_feed_wh: 0.0,
        storage_draw_wh: 0.0,
        storage_feed_wh: 0.0,
        storage_seen: Duration::ZERO,
        failsafe: None,
        evidence: ems_grid::evidence::EvidenceRecorder::new(),
    }
}
/// The quarter hour is over: teach the forecasts, write the registers, close the
/// day if it ended, and reset every tally that is per slot.
///
/// One function because it is one event. The tallies below are reset *together*
/// or not at all — a forecast taught from a slot whose meters have already been
/// cleared is a forecast taught from nothing — and a list of assignments in the
/// middle of the control loop is a list somebody will add a field to and forget.
#[allow(clippy::too_many_arguments)]
async fn close_the_quarter_hour(
    managed: &Managed,
    learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
    carried: &mut Carried,
    slot: Slot,
    now: OffsetDateTime,
) {
    teach(managed, learned, carried).await;
    let replay = carried.replay.close();
    register(managed.shadow, carried, store, replay).await;
    // After the register, because the day being closed is built from the rows
    // this loop has written — including the one that was just written.
    close_the_day(managed, learned, carried, store, now).await;
    carried.delivered.clear();
    carried.seen = Duration::ZERO;
    carried.grid_measured_seen = Duration::ZERO;
    carried.pv_wh = 0.0;
    carried.pv_seen = Duration::ZERO;
    carried.load_wh = 0.0;
    carried.indoor_c_sum = 0.0;
    carried.indoor_seen = Duration::ZERO;
    carried.outdoor_c_sum = 0.0;
    carried.outdoor_seen = Duration::ZERO;
    carried.heat_pump_wh = 0.0;
    carried.grid_draw_wh = 0.0;
    carried.grid_feed_wh = 0.0;
    carried.device_draw_wh = 0.0;
    carried.device_feed_wh = 0.0;
    carried.storage_draw_wh = 0.0;
    carried.storage_feed_wh = 0.0;
    carried.storage_seen = Duration::ZERO;
    carried.storage_trace = super::day::storage::Capture::default();
    if ems_core::calendar::local_day(carried.delivered_slot.start())
        != ems_core::calendar::local_day(slot.start())
    {
        carried.replay = super::day::replay::Capture::default();
    }
    carried.delivered_slot = slot;
    carried.slot_price = None;
}

/// Which rule is holding each commanded value, where one is.
///
/// The same reason chain a setpoint carries (P7), summarised per asset: the
/// answer to *why is my car charging slowly*, which is the commonest question a
/// household has and the one a screen of watts cannot answer.
fn binding_rules(decision: &ems_realtime::Decision) -> BTreeMap<AssetId, String> {
    decision
        .commanded
        .iter()
        .filter_map(|(asset, value)| {
            Some((
                asset.clone(),
                decision.verdict.binding_at(asset, *value)?.to_string(),
            ))
        })
        .collect()
}

/// What the guard took back from a connected Customer Energy Manager, so the S2
/// session can tell it.
///
/// Computed from the decision this tick actually made rather than from the
/// request, because an instruction the guard happens to agree with is not
/// overridden — and a manager told its instruction was refused on every
/// § 14a-quiet afternoon would learn to ignore the message.
async fn tell_the_manager(
    cem: &crate::runtime::s2::Cem,
    instructions: BTreeMap<AssetId, (s2_kit::types::Id, ems_realtime::CemRequest)>,
    screen: &Status,
) {
    for (asset, (id, request)) in instructions {
        let reason = if screen.undriven.contains(&asset) {
            "no device driver can apply this instruction"
        } else if let Some(reason) = screen.disobedient.get(&asset) {
            reason
        } else if let Some(reason) = screen.overriding.get(&asset)
            && screen
                .commanded
                .get(&asset)
                .is_some_and(|delivered| conflicts_with_request(&request, *delivered))
        {
            reason
        } else {
            continue;
        };
        cem.abort(&asset, id, reason).await;
    }
}

/// Say whether the box is managing the house, in the two ways it can fail to.
///
/// Liveness is the loop; readiness is whether the house is actually being
/// measured and actually obeying. A box whose every driver is silent is running
/// perfectly and managing nothing, and a probe that could not tell those apart
/// is a probe nobody should route on.
///
/// They are **two** checks because they are two faults with two remedies. A
/// silent device is not being heard from and that is a network problem; a
/// disobedient one is answering its socket perfectly well and not doing what it
/// is told, which is a device that has to be commanded some other way. Reporting
/// the second as the first sends an installer to the wrong end of the house.
/// Nor does the second flap: a device that stops answering goes stale and is
/// counted as silent instead.
fn report_health(health: &Health, screen: &Status, silent: usize, now: OffsetDateTime) {
    if silent == 0 {
        health.good("drivers", now);
    } else {
        health.bad(
            "drivers",
            format!("{silent} of the configured devices are not being heard from"),
        );
    }

    if screen.disobedient.is_empty() {
        health.good("commands", now);
    } else {
        let refusing: Vec<String> = screen
            .disobedient
            .iter()
            .map(|(asset, why)| format!("{asset}: {why}"))
            .collect();
        health.bad("commands", refusing.join("; "));
    }
}

/// Observe one tick for the § 14a evidence record, and keep whatever it closed.
///
/// The netzwirksamer Leistungsbezug it records is the **guard's own** figure.
/// That is not a convenience: `[A1 2.3]` measures what the controllable devices
/// draw *from the grid*, so a battery discharging into the wallbox is kilowatts
/// that never crossed the connection point — and a second derivation of that
/// quantity for the Nachweis would be a second chance to report a reduction as
/// breached on a day it was respected.
///
/// A closed record is written straight through. It is a handful of rows a few
/// times a day, and holding it in memory until some later flush is how the one
/// document a network operator asks for is lost to a power cut.
async fn record(
    managed: &Managed,
    carried: &mut Carried,
    observed: &Observed,
    decision: &ems_realtime::arbiter::Decision,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
    now: OffsetDateTime,
) {
    let assets: Vec<AssetId> = decision
        .verdict
        .steuve
        .iter()
        .flat_map(|s| s.assets.iter().cloned())
        .collect();
    carried.evidence.observe(
        ems_grid::evidence::Observation {
            ceiling: observed.limits.steuve_ceiling,
            rule: if observed.limits.in_failsafe {
                ems_core::setpoint::GuardRule::Failsafe
            } else {
                ems_core::setpoint::GuardRule::Lpc
            },
            mode: managed.control_mode,
            minimum_power: decision.verdict.minimum_power,
            netzwirksam: decision.verdict.netzwirksam,
            applied: !decision.setpoints.is_empty(),
        },
        &assets,
        now,
    );

    // Taken rather than read, because the store is the record and the recorder
    // is a buffer: one that kept a copy of everything it had ever built would
    // hold every minute-resolution trace of two years in memory for nothing.
    let closed = carried.evidence.take_closed();
    if closed.is_empty() {
        return;
    }
    for event in &closed {
        tracing::info!(
            rule = ?event.rule,
            ceiling_kw = event.strictest_ceiling().kw(),
            compliant = event.fully_compliant(),
            "a control event closed"
        );
    }

    let Some(store) = store else {
        // Loud, because a § 14a household with nowhere to write its evidence is
        // one that cannot answer the question `[A1 7.3]` gives an operator two
        // years to ask.
        tracing::error!(
            events = closed.len(),
            "a control event closed and this box has no store configured, so the \
             record `[A1 7.2]` asks for has nowhere to go"
        );
        return;
    };
    let mut held = store.lock().await;
    for event in &closed {
        if let Err(error) = held.put_control_event(event) {
            tracing::error!(%error, "the § 14a record could not be written");
        }
    }
}

/// Add this tick's share of the quarter hour to what is being accumulated.
///
/// **Measured** rather than commanded, throughout: a forecast trained on what
/// the box asked for would learn its own behaviour, and a settlement computed
/// from what a controller wanted is not a settlement.
///
/// A tick where the grid meter is silent contributes nothing rather than a zero.
/// A house nobody is measuring did not use nothing, and a register that averaged
/// the gaps in would understate a month.
fn meter(managed: &Managed, carried: &mut Carried, observed: &Observed, dt: Duration) {
    let hours = dt.as_secs_f64() / 3600.0;
    meter_the_house(managed, carried, observed, dt);
    let Some(load) = crate::drivers::household_load(observed) else {
        return;
    };
    let measured_pv = managed
        .pv
        .as_ref()
        .and_then(|pv| observed.state.asset(pv))
        .filter(|m| m.quality == metering::QualityFlag::Measured)
        .and_then(|m| m.power)
        .map(Power::outflow);
    let pv = measured_pv.unwrap_or(Power::ZERO);
    carried.pv_wh += pv.get() * hours;
    // Whether anything was *read* — a roof nobody metered did not produce
    // nothing, and the quarter-hour record says `None` rather than nought.
    // Kept apart from `seen`, which is what the *load* teacher
    // saw.
    if measured_pv.is_some() {
        carried.pv_seen += dt;
    }
    carried.load_wh += load.get() * hours;
    carried.seen += dt;

    // …and the registers a settlement is computed from. The connection point in
    // both directions, what the storage system and the charge point drew and
    // gave together — `Z1NB¼`, `Z1NE¼`, `Z2V¼`, `Z2E¼` — and the storage
    // system's own half of that pair, `Z3V¼` and `Z3E¼`.
    if let Some(grid) = observed.state.grid.and_then(|m| m.power) {
        if observed
            .state
            .grid
            .is_some_and(|m| m.quality == metering::QualityFlag::Measured)
        {
            carried.grid_measured_seen += dt;
        }
        carried.grid_draw_wh += grid.inflow().get() * hours;
        carried.grid_feed_wh += grid.outflow().get() * hours;
    }
    for (asset, is_storage) in [(&managed.battery, true), (&managed.evse, false)] {
        let Some(asset) = asset.as_ref() else {
            continue;
        };
        let Some(p) = observed.state.asset(asset).and_then(|m| m.power) else {
            continue;
        };
        carried.device_draw_wh += p.inflow().get() * hours;
        carried.device_feed_wh += p.outflow().get() * hours;
        // `Z3` is a *subset* of `Z2` and is accumulated in the same pass, from
        // the same measurement, so the two cannot come to disagree about a tick
        // one of them saw and the other did not. `[MiSpeL A1 (17)A4]` subtracts
        // them from one another and refuses a settlement where the difference
        // goes negative — which is exactly what two independent passes over two
        // different sample sets would eventually produce.
        if is_storage {
            if managed.can_trace_storage
                && let Some(grid) = observed
                    .state
                    .grid
                    .filter(|m| m.quality == metering::QualityFlag::Measured)
                    .and_then(|m| m.power)
                && let Some(soc) = observed
                    .state
                    .asset(asset)
                    .filter(|m| m.quality == metering::QualityFlag::Measured)
                    .and_then(|m| m.soc)
            {
                let roof = match &managed.pv {
                    None => Some(Power::ZERO),
                    Some(id) => observed
                        .state
                        .asset(id)
                        .filter(|m| m.quality == metering::QualityFlag::Measured)
                        .and_then(|m| m.power),
                };
                if let Some(roof) = roof {
                    carried.storage_trace.observe(grid, roof, p, soc, dt);
                }
            }
            carried.storage_draw_wh += p.inflow().get() * hours;
            carried.storage_feed_wh += p.outflow().get() * hours;
            carried.storage_seen += dt;
        }
    }
}

/// The room, the weather at the wall and the heat that went in: what the
/// building is identified from. None of it comes from the grid meter, so a
/// silent one does not stop it.
fn meter_the_house(managed: &Managed, carried: &mut Carried, observed: &Observed, dt: Duration) {
    if let Some(measured) = managed
        .heat_pump
        .as_ref()
        .and_then(|id| observed.state.asset(id))
    {
        if let Some(indoor_c) = measured.temperature_c {
            carried.indoor_c_sum += indoor_c * dt.as_secs_f64();
            carried.indoor_seen += dt;
        }
        // The weather at *this* building, where the unit has its own sensor —
        // which a heat pump nearly always does, because its defrost logic runs
        // on nothing else.
        if let Some(outdoor_c) = measured.outdoor_c {
            carried.outdoor_c_sum += outdoor_c * dt.as_secs_f64();
            carried.outdoor_seen += dt;
        }
        if let Some(power) = measured.power {
            carried.heat_pump_wh += power.inflow().get() * dt.as_secs_f64() / 3600.0;
        }
    }
}

/// Queue the day's report where a Berlin calendar day has just ended.
///
/// Called on the quarter-hour boundary and does nothing on the other ninety-five
/// of them. The day is built from the rows this loop already wrote rather than
/// from a counter, so a box that restarted at half past eleven still reports the
/// whole day — see [`crate::runtime::day`].
///
/// A failure is logged and not fatal. What is at stake is a fleet dashboard; the
/// household's own `[A1 7.3]` record is already written, and a box that stopped
/// controlling a house because a report could not be queued would have the
/// priorities exactly backwards.
async fn close_the_day(
    managed: &Managed,
    learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
    carried: &mut Carried,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
    now: OffsetDateTime,
) {
    let today = ems_core::calendar::local_day(now);
    if today == carried.local_day {
        return;
    }
    let finished = carried.local_day;
    carried.local_day = today;

    // The roof's own day, closed here because this is the one place that knows a
    // **local** day is over. It is deliberately outside the `store` guard below:
    // a household whose array has stopped should be told whether or not the
    // evidence store is writable, and the two failures are unrelated.
    let roof = learned.lock().await.close_roof_day();
    carried.roof_health = Some(roof);
    if let ems_forecast::Health::Degraded {
        recent,
        baseline,
        days,
    } = roof
    {
        tracing::warn!(
            %finished,
            performance_ratio = recent,
            baseline,
            days,
            "the roof has been below its own baseline for several days — snow, \
             soiling, a new shadow or a failed string"
        );
    }
    let unplanned = carried.unplanned;
    let clipping = carried.clipping;
    let feed_in = carried.feed_in;
    let scored = carried.scored.clone();
    carried.unplanned.roll();
    carried.clipping.roll();
    carried.feed_in.roll();
    carried.scored.roll();

    let Some(store) = store else {
        // No store is already an error the loop reports once at start-up: a
        // § 14a household that cannot keep its two years is the bigger problem,
        // and this one is downstream of it.
        return;
    };

    let mut held = store.lock().await;
    if let Some(closed) = report_the_day(
        &mut held,
        &managed.site.id.to_string(),
        finished,
        unplanned,
        clipping,
        feed_in,
        &scored,
        now,
    ) {
        carried.last_day = Some(closed);
    }
    sweep(&held, now);
}

/// Drop what is past its retention. `[A1 7.3]` keeps an event for two years, and
/// keeping it longer is holding a household's control history for no reason.
fn sweep(store: &crate::store::Store, now: OffsetDateTime) {
    if let Err(error) = store.prune(now) {
        tracing::warn!(%error, "the retention sweep did not run");
    }
}

/// Close the days that ended while this box was off, as far back as a week.
///
/// A box switched off over midnight has recorded a day nobody closed: the
/// household would miss its receipt and the fleet its report, though every
/// register is there.
fn catch_up(store: &mut crate::store::Store, site: &str, now: OffsetDateTime) {
    let closed: std::collections::BTreeSet<time::Date> = match store.closed_days() {
        Ok(days) => days
            .iter()
            .filter_map(crate::month::ClosedDay::date)
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "the closed days could not be read");
            return;
        }
    };
    let today = ems_core::calendar::local_day(now);
    for back in (1..=7).rev() {
        let day = today - time::Duration::days(back);
        if !closed.contains(&day) {
            report_the_day(
                store,
                site,
                day,
                super::day::Unplanned::resumed(),
                super::day::Clipping::default(),
                super::day::FeedIn::default(),
                &super::day::Scored::default(),
                now,
            );
        }
    }
    sweep(store, now);
}

/// Build one finished day from its registers, keep the receipt and queue the
/// report. Returns the receipt, where there is one.
#[allow(clippy::too_many_arguments)]
fn report_the_day(
    store: &mut crate::store::Store,
    site: &str,
    finished: time::Date,
    unplanned: super::day::Unplanned,
    clipping: super::day::Clipping,
    feed_in: super::day::FeedIn,
    scored: &super::day::Scored,
    now: OffsetDateTime,
) -> Option<crate::month::ClosedDay> {
    let mut kept = None;
    let built = crate::runtime::day::report_and_bill(
        store, site, finished, unplanned, clipping, feed_in, scored,
    );
    match built {
        Ok(Some(super::day::ClosedReport {
            day,
            bill,
            comparison,
            comparison_gap,
            arbitrage,
        })) => {
            let mut receipt = crate::month::ClosedDay::of_report(&day);
            receipt.metered_bill = Some(bill);
            receipt.comparison = comparison;
            receipt.comparison_gap = comparison_gap;
            receipt.arbitrage = arbitrage;
            match store.put_closed_day(&receipt) {
                Ok(closed) => kept = closed,
                Err(error) => tracing::warn!(%error, %finished, "the closed day could not be kept"),
            }
            let event = ems_events::envelope::Event::new(
                ems_events::SITE_DAY_REPORTED,
                format!("ems://sites/{site}"),
                // Derived from what the report is *about*, so a box that
                // recomputes a day is correcting one message rather than
                // sending a second.
                format!("{site}:{finished}"),
                now,
                site,
                &day,
            )
            .about(finished.to_string());
            match event.to_bytes() {
                Ok(body) => {
                    if let Err(error) = store.queue_event(
                        &event.id,
                        ems_events::SITE_DAY_REPORTED.as_str(),
                        &body,
                        now,
                    ) {
                        tracing::error!(%error, %finished, "the day report could not be queued");
                    } else {
                        tracing::info!(
                            %finished,
                            imported_kwh = day.imported_kwh,
                            control_events = day.control_events,
                            "the day is closed and queued for the fleet"
                        );
                    }
                }
                Err(error) => tracing::error!(%error, %finished, "the day would not serialise"),
            }
        }
        Ok(None) => tracing::info!(
            %finished,
            "no register for that day, so nothing to report — a box that was off \
             is not a household that used nothing"
        ),
        Err(error) => tracing::error!(%error, %finished, "the day could not be built"),
    }
    kept
}

/// Keep the measured interval even when its tariff or market evidence is missing.
async fn register(
    shadow: bool,
    carried: &Carried,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
    replay: Option<super::day::replay::GridReplay>,
) {
    let (Some(store), true) = (store, !carried.grid_measured_seen.is_zero()) else {
        return;
    };
    let slot = carried.delivered_slot;
    let price = carried.slot_price.as_ref();
    let terms = price
        .filter(|p| {
            p.price_known
                && (p.export_known || carried.grid_feed_wh == 0.0)
                && p.shared_import_ct.is_none()
                && super::day::is_a_quarter(carried.grid_measured_seen)
        })
        .map(|p| crate::month::IntervalTerms {
            import_ct: p.import_ct,
            export_ct: p.export_known.then_some(p.export_ct),
            annual_fixed_eur: p.annual_fixed_eur,
            contract: p.contract.clone(),
        });

    // Watt-hours to kilowatt-hours, at the millionth — four orders of magnitude
    // finer than anything a household meter resolves, and the same tolerance the
    // rest of the settlement arithmetic works to.
    let kwh = |wh: f64| {
        rust_decimal::Decimal::from_f64_retain(wh / 1000.0)
            .unwrap_or_default()
            .round_dp(6)
    };
    let quarter = ems_grid::mispel::QuarterHour {
        slot,
        grid_draw: kwh(carried.grid_draw_wh),
        grid_feed_in: kwh(carried.grid_feed_wh),
        device_consumption: kwh(carried.device_draw_wh),
        device_generation: kwh(carried.device_feed_wh),
        // `Z3V¼`/`Z3E¼` — the storage system on its own, and the pair Basisfall
        // A4 cannot be settled without (`[MiSpeL A1 3.2.4]`). Written whenever
        // the box has actually read the battery's meter this quarter hour, and
        // `None` otherwise: a household on A4 whose store went unmeasured owes
        // its network operator a refusal rather than a zero, because a zero here
        // is a settlement claiming the battery stood still.
        //
        // A site with no battery at all reports `None` for the same reason, and
        // that is the case where `ems_grid::mispel` refuses A4 — correctly, as
        // A4 is *defined* by a separately metered store.
        storage_consumption: (!carried.storage_seen.is_zero())
            .then(|| kwh(carried.storage_draw_wh)),
        storage_generation: (!carried.storage_seen.is_zero()).then(|| kwh(carried.storage_feed_wh)),
        anzulegender_wert: price.and_then(|p| p.support_ct),
        spot_price: price.and_then(|p| p.market_ct),
    };

    // The roof is recorded **beside** the registers rather than inside them: the
    // MiSpeL set is the Festlegung's own and `Z2E¼` is the storage system's
    // generation, not the sun's. `None` would be a box with no production
    // measurement; this one has been accumulating the meter all quarter hour.
    let recorded = crate::store::Recorded {
        registers: quarter,
        watched: shadow,
        replay,
        storage: carried.storage_trace.complete(),
        terms,
        production: (!carried.pv_seen.is_zero()).then(|| kwh(carried.pv_wh)),
    };

    if let Err(error) = store
        .lock()
        .await
        .put_quarter_hour(&recorded, OffsetDateTime::now_utc())
    {
        tracing::warn!(%error, "a quarter-hour register could not be written");
    }
}

/// Hand a completed quarter hour to the models that learn from it.
///
/// Two lessons, and each is only teachable here — on the boundary, because that
/// is the only moment at which a quarter hour is *over*. A sample taken part-way
/// through one teaches a mean of a fraction of a slot, which is the same mistake
/// as reading a meter register mid-interval.
///
/// The **roof**: what the geometric model said this slot should have made,
/// against what the inverter actually delivered. That ratio is the whole of
/// `ems_forecast::residual` — a tree shading the east string, a datasheet that
/// was optimistic, dust on the glass — and it is what turns a *model* into a
/// forecast of **this** roof.
///
/// The **household**: the mean power of its own uninstrumented load, by day type
/// and quarter hour. A Tuesday teaches Tuesdays.
///
/// A slot the box saw none of teaches nothing rather than teaching a zero.
async fn teach(
    managed: &Managed,
    learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
    carried: &mut Carried,
) {
    // The house first, because it is the one of the three that survives a
    // silent grid meter. A household whose meter dropped out for a quarter hour
    // still has a room that got warmer, and the building is identified from
    // that and not from the connection point.
    teach_the_house(managed, learned, carried).await;
    if carried.seen.is_zero() {
        return;
    }
    // The mean over what was actually observed rather than over the whole slot.
    // A box restarted at 12:07 saw half a quarter hour, and dividing its half by
    // a whole would teach the household as half the size it is.
    let covered_hours = carried.seen.as_secs_f64() / 3600.0;
    let pv = carried.pv_wh / covered_hours;
    let load = Power::new(carried.load_wh / covered_hours);

    // The corrector has to be fed the same modelled figure the *forecast* used —
    // the plane-of-array from the weather the box was given — and not a fresh
    // clear-sky number, or it would learn the cloud rather than the roof. Where
    // no weather reached this slot there is nothing to compare against, and only
    // the load is taught.
    let modelled = managed
        .modelled_pv
        .read()
        .await
        .get(&carried.delivered_slot)
        .copied();
    learned.lock().await.observe(
        carried.delivered_slot,
        modelled.filter(|_| carried.pv_seen == carried.seen),
        pv,
        load,
    );

    // The same truth, scored against the band the plan was actually made
    // against. This is the one half of the fleet's forecast picture a box can
    // produce honestly, and without it twenty independent *real* days would
    // never reach `obsd` — so `forecast_is_calibrated` could only ever be true
    // of simulations.
    if carried.has_forecast_actuals() {
        let published = managed.bands.read().await;
        carried
            .scored
            .observe(published.get(&carried.delivered_slot), pv, load.get());
    }
}

/// A lease may be renewed only from the current tick's usable measurements.
pub(crate) fn decide(
    arbiter: &Arbiter,
    tick: Tick<'_>,
    managed_id: Option<&AssetId>,
    mut refresh: BTreeSet<AssetId>,
) -> ems_realtime::Decision {
    use ems_core::prelude::{Command, FallbackCause, Reason, Setpoint};
    let state = tick.state;
    let now = tick.now;
    let age = arbiter.config().guard.max_measurement_age;
    refresh.extend(managed_id.cloned());
    let mut decision = arbiter.tick_with_refresh(tick, &refresh);
    let Some(id) = managed_id else {
        return decision;
    };
    let eligible = state
        .grid
        .is_some_and(|m| m.at <= now && m.fresh_power(now, age).is_some())
        && state
            .asset(id)
            .is_some_and(|m| m.at <= now && m.fresh_power(now, age).is_some() && m.soc.is_some());
    if eligible && decision.commanded.contains_key(id) {
        return decision;
    }
    decision.setpoints.retain(|sp| &sp.asset != id);
    decision.commanded.remove(id);
    if let Ok(release) = Setpoint::new(
        id.clone(),
        Command::OnOff(false),
        Reason::Fallback(FallbackCause::DriverLost),
        now,
    ) {
        decision.setpoints.push(release);
    }
    decision
}

/// The devices whose link has just come up.
///
/// A command written while the link was down never arrived, and a device that
/// lost power has forgotten the one before, so each is told again where it
/// stands instead of at the next change worth a message.
fn relinked(events: &[(AssetId, ems_drv::DriverEvent)]) -> BTreeSet<AssetId> {
    events
        .iter()
        .filter(|(_, event)| matches!(event, ems_drv::DriverEvent::Link(ems_drv::LinkState::Up)))
        .map(|(asset, _)| asset.clone())
        .collect()
}

/// Send what the arbiter decided to the drivers that speak for each asset.
///
/// A command that fails is loud, because a command nobody sends and nobody
/// reports is how a device quietly stops being managed — and under a § 14a
/// reduction it is how a household quietly stops complying.
///
/// With one exception, and it is the difference between a fault and a fact.
/// `NoDriver` says this asset has no driver, which is equally true on every
/// tick; it is named once at start-up and counted on the status surface, so a
/// partially commissioned box does not write one line per asset per second and
/// bury the real fault inside it.
async fn deliver(
    registry: &Shared,
    setpoints: &[ems_core::prelude::Setpoint],
    now: OffsetDateTime,
) {
    let mut guard = registry.lock().await;
    for setpoint in setpoints {
        if let Err(error) = guard.command(setpoint, now)
            && !matches!(error, ems_drv::DriverError::NoDriver(_))
        {
            tracing::warn!(
                asset = %setpoint.asset,
                reason = ?setpoint.reason,
                %error,
                "a setpoint could not be delivered"
            );
        }
    }
}

/// Write down a failsafe the network operator has changed.
///
/// The one value in the § 14a exchange that has to outlive the process: it is
/// what restrains the household when there is no session at all, so a box that
/// held it only in memory would come back from a power cut on its own
/// configuration file and quietly undo the operator's write. That is
/// `ATC_LPC_COM_PT_CSInit_003` failed, and a house held to the wrong number with
/// nobody talking to it.
///
/// Written on **change** rather than every tick, because a tick is a second and
/// this store is an SD card.
async fn keep_the_failsafe(
    reported: Option<ems_drv::Failsafe>,
    carried: &mut Carried,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
) {
    let Some(failsafe) = reported else {
        return;
    };
    if carried.failsafe == Some(failsafe) {
        return;
    }
    carried.failsafe = Some(failsafe);
    let Some(store) = store else {
        return;
    };
    let kept = crate::store::StoredFailsafe {
        watts: failsafe.power.get(),
        minimum_s: failsafe.minimum.whole_seconds(),
    };
    if let Err(error) = store.lock().await.put_eebus_failsafe(
        crate::runtime::FAILSAFE_CONSUMPTION,
        &kept,
        failsafe.at,
    ) {
        // Loud, and not fatal. The value is in force either way — the driver is
        // holding it — and what has been lost is the next reboot, which is worth
        // a warning rather than stopping a box that is controlling a house.
        tracing::error!(%error, "the operator's failsafe could not be written down");
    } else {
        tracing::info!(
            watts = failsafe.power.get(),
            seconds = failsafe.minimum.whole_seconds(),
            "the network operator changed this household's failsafe"
        );
    }
}

/// How cold it was outside over the quarter hour just finished.
///
/// The appliance's own sensor first, and the forecast only where there is none.
/// A forecast is for a grid square; the sensor is on the wall of *this*
/// building, in its own shade and its own wind, and the difference is several
/// degrees on the days it matters — which the fit would otherwise attribute to
/// the fabric, because heat loss is what the two are told apart by.
///
/// `None` where neither exists, and the caller then teaches nothing: a sample
/// with no outdoor temperature is one whose heat loss is unattributable.
async fn outdoor_over(managed: &Managed, carried: &Carried) -> Option<f64> {
    if !carried.outdoor_seen.is_zero() {
        return Some(carried.outdoor_c_sum / carried.outdoor_seen.as_secs_f64());
    }
    managed
        .outdoor
        .read()
        .await
        .get(&carried.delivered_slot)
        .copied()
}

/// One quarter hour of the building, where the box can see one.
///
/// Three things that arrive together or not at all: how warm it was inside, how
/// warm outside, and how much heat went in. A household with no room sensor has
/// none of them and teaches nothing — which leaves the planner on the documented
/// prior, and is the right answer rather than a gap.
///
/// The heat is **thermal**: the meter reads electrical watts and the house
/// receives them multiplied by the coefficient of performance, so a record fed
/// the meter reading would identify a building three times as leaky as the real
/// one. The coefficient is taken at the slot's own outdoor temperature, from the
/// series the plan was made against.
async fn teach_the_house(
    managed: &Managed,
    learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
    carried: &Carried,
) {
    if carried.indoor_seen.is_zero() {
        return;
    }
    let Some(id) = managed.heat_pump.as_ref() else {
        return;
    };
    let Some(ems_core::prelude::Asset::HeatPump(hp)) = managed.site.asset(id) else {
        return;
    };
    // The appliance's own sensor first, and the forecast only where there is
    // none. A forecast is for a grid square; the sensor is on the wall of this
    // building, in its own shade and its own wind, and the difference is several
    // degrees on the days it matters — which the fit would otherwise attribute
    // to the fabric, since heat loss is what the two are told apart by.
    let Some(outdoor_c) = outdoor_over(managed, carried).await else {
        return;
    };
    let indoor_c = carried.indoor_c_sum / carried.indoor_seen.as_secs_f64();
    // The mean over what was actually observed, like the load teacher: a box
    // restarted mid-slot saw a fraction of it.
    let covered_hours = carried.indoor_seen.as_secs_f64() / 3600.0;
    let heat_kw = carried.heat_pump_wh / covered_hours / 1000.0 * hp.cop.at(outdoor_c);
    // The same series the plan was made against, for the same reason the outdoor
    // temperature is: an aperture fitted against one forecast and planned
    // against another is fitted to the difference between two forecasts.
    let window_w_per_m2 = managed
        .window
        .read()
        .await
        .get(&carried.delivered_slot)
        .copied()
        .unwrap_or(0.0);
    learned.lock().await.observe_house(
        carried.delivered_slot,
        indoor_c,
        outdoor_c,
        heat_kw,
        window_w_per_m2,
    );
}

/// Why each asset was told what it was told this tick.
fn reasons_of(decision: &ems_realtime::Decision) -> BTreeMap<AssetId, ems_core::setpoint::Reason> {
    decision
        .setpoints
        .iter()
        .map(|s| (s.asset.clone(), s.reason))
        .collect()
}

/// What each asset's own meter read this tick, and its state of charge.
fn readings_of(
    observed: &crate::drivers::Observed,
) -> BTreeMap<AssetId, (Option<Power>, Option<f64>)> {
    observed
        .state
        .assets
        .iter()
        .map(|(id, m)| {
            (
                id.clone(),
                (m.power, m.soc.map(ems_core::units::Soc::fraction)),
            )
        })
        .collect()
}

/// What one tick hands to the next.
struct Carried {
    /// The roof's verdict, settled on the local-day boundary and carried until
    /// the next one.
    roof_health: Option<ems_forecast::Health>,
    /// The last day the box closed, for the household's receipt.
    last_day: Option<crate::month::ClosedDay>,
    /// How exposed this household is to § 14a control, refreshed slowly.
    ///
    /// A summary of up to two years of record, and a tick is a second, so it is
    /// carried rather than recomputed — see [`Exposure`] and
    /// [`Carried::refresh_exposure`].
    exposure: Option<Exposure>,
    /// When it was last built.
    exposure_at: Option<OffsetDateTime>,
    /// What every asset was told last tick, for ramping and the deadband.
    previous: BTreeMap<AssetId, Power>,
    /// The conductor policy for each switchable charge point.
    phases: BTreeMap<AssetId, PhaseState>,
    /// Which way each reversible heat pump was told to run.
    thermal: BTreeMap<AssetId, ThermalMode>,
    /// Energy each asset has moved since the quarter hour began.
    delivered: BTreeMap<AssetId, Energy>,
    /// Which quarter hour that is.
    delivered_slot: Slot,
    /// Price observed while this slot was current, before the planner advances its horizon.
    slot_price: Option<ems_tariff::SlotPrice>,
    replay: super::day::replay::Capture,
    storage_trace: super::day::storage::Capture,
    /// Which Berlin calendar day the loop is in, so the end of one is noticed.
    local_day: time::Date,
    /// Minutes the arbiter has spent on the fallback today.
    unplanned: crate::runtime::day::Unplanned,
    /// What the hardware would not take today.
    clipping: crate::runtime::day::Clipping,
    /// The furthest the connection point went over its § 9 EEG ceiling today.
    feed_in: crate::runtime::day::FeedIn,
    /// How today's forecasts have scored against what actually happened.
    scored: crate::runtime::day::Scored,
    /// How many ticks have overrun their period.
    overruns: u64,
    /// Production accumulated over the quarter hour in progress, watt-hours.
    pv_wh: f64,
    /// How long it was actually read off a meter. Zero is a roof nobody
    /// measured, which is a different fact from a roof that produced nothing.
    pv_seen: Duration,
    /// The household's own load over the same, watt-hours.
    load_wh: f64,
    /// Indoor temperature times seconds over the quarter hour, and how long it
    /// was read.
    ///
    /// Kept apart from `seen` for the same reason `pv_seen` is: a house
    /// with no room sensor is not a house at 0 °C, and the building learns
    /// nothing from a quarter hour rather than the wrong thing.
    indoor_c_sum: f64,
    indoor_seen: Duration,
    /// The same for the outdoor temperature, where the appliance measures one.
    ///
    /// Kept apart from the forecast the plan was made against, and preferred
    /// over it when the building is taught: a forecast is for a grid square and
    /// this is the wall of one house. The **plan** still uses the forecast,
    /// because the future cannot be measured.
    outdoor_c_sum: f64,
    outdoor_seen: Duration,
    /// What the heat pump drew over the same, watt-hours **electrical**.
    ///
    /// Electrical here and thermal at the slot boundary: the conversion needs
    /// the coefficient of performance at the slot's outdoor temperature, and
    /// that is not known until the planner has published the slot's weather.
    heat_pump_wh: f64,
    /// How long the household's load was measured.
    seen: Duration,
    grid_measured_seen: Duration,
    /// The quarter hour's metered flows, watt-hours, in the registers MiSpeL
    /// and § 42c settle from.
    ///
    /// `Z1NB¼` and `Z1NE¼` are what crossed the connection point; `Z2V¼` and
    /// `Z2E¼` are what the storage system and the charge point did. Accumulated
    /// from **measurements** rather than from commands, because a settlement
    /// computed from what a controller asked for is not a settlement.
    grid_draw_wh: f64,
    grid_feed_wh: f64,
    device_draw_wh: f64,
    device_feed_wh: f64,
    /// `Z3V¼` and `Z3E¼` — the **storage system alone**, which is the pair
    /// Basisfall A4 is defined by (`[MiSpeL A1 3.2.4]`).
    ///
    /// A separate accumulator rather than a subtraction at the slot boundary:
    /// `Z2 − Z3` is only the charge point where both were measured in the same
    /// ticks, and a battery whose meter went quiet for a minute would otherwise
    /// hand the settlement a charge point that briefly ran backwards.
    ///
    /// `storage_seen` is the denominator that decides whether they are
    /// reported at all. Zero is a box with no battery meter — which is a
    /// different fact from a battery that stood still, and the difference is
    /// exactly what A4 turns on (the roof's argument, applied to the register
    /// the Festlegung asks for).
    storage_draw_wh: f64,
    storage_feed_wh: f64,
    storage_seen: Duration,
    /// The failsafe last written down, so an unchanged one is not rewritten.
    failsafe: Option<ems_drv::Failsafe>,
    /// The § 14a record, built as the loop runs.
    ///
    /// `[A1 7.2]` is a document about what a household *did* while a reduction
    /// was in force, and the only place that can be built is here: a record
    /// reconstructed afterwards from logs that were never kept is not a record.
    evidence: ems_grid::evidence::EvidenceRecorder,
}

impl Carried {
    fn has_forecast_actuals(&self) -> bool {
        self.pv_seen == self.seen
            && self.grid_measured_seen == self.seen
            && super::day::is_a_quarter(self.seen)
    }

    /// Account for the decision against the quarter's plan and matched replay.
    fn account_decision(
        &mut self,
        managed: &Managed,
        observed: &Observed,
        decision: &ems_realtime::arbiter::Decision,
        dt: Duration,
        now: OffsetDateTime,
    ) {
        if managed.can_replay {
            let sample = super::day::replay::Sample::from_tick(observed, managed, now, decision);
            self.replay.observe(sample, managed.shadow, dt);
        }

        for (asset, watts) in &decision.commanded {
            let moved = Energy::new(watts.get() * dt.as_secs_f64() / 3600.);
            *self.delivered.entry(asset.clone()).or_insert(Energy::ZERO) += moved;
        }
        self.clipping
            .tick(decision.clipped.values().copied().sum(), dt);
    }

    /// How far back the exposure figure looks.
    ///
    /// Ninety days, and the figure comes from the Festlegung's own publication
    /// rules rather than from taste: the BDEW format for `[A1 8.4]` notes that a
    /// SteuVE's assignment to a Netzbereich can change, and that a change
    /// lasting **more than three months** has to be made transparent to the
    /// plant's operator. About that length is therefore the longest window over
    /// which "my area behaves like this" is a statement about *one* area.
    const EXPOSURE_LOOKBACK: time::Duration = time::Duration::days(90);

    /// How often it is rebuilt.
    ///
    /// Six hours. A household's control events change a few times a day at
    /// most, so rebuilding it on every tick would read the same few hundred
    /// rows eighty-six thousand times a day to reach the same answer.
    const EXPOSURE_REFRESH: time::Duration = time::Duration::hours(6);

    /// Rebuild the § 14a exposure figure from the box's own record.
    ///
    /// Rebuilt rather than accumulated, and that is the point: the `[A1 7.2]`
    /// events are already kept for two years because the Festlegung requires
    /// it, so a second copy counted tick by tick would be a thing that can
    /// disagree with the record it came from.
    async fn refresh_exposure(
        &mut self,
        store: Option<&Arc<Mutex<crate::store::Store>>>,
        learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
        now: OffsetDateTime,
    ) {
        let Some(store) = store else { return };
        if self
            .exposure_at
            .is_some_and(|at| now - at < Self::EXPOSURE_REFRESH)
        {
            return;
        }
        let from = now - Self::EXPOSURE_LOOKBACK;
        let events = match store.lock().await.control_events_between(from, now) {
            Ok(events) => events,
            Err(error) => {
                tracing::warn!(%error, "the § 14a exposure figure could not be rebuilt");
                return;
            }
        };
        // The Bundesland the profile buckets by is the one the load profile is
        // already configured with — two spellings of "which holidays count
        // here" would be two things that can disagree about Fronleichnam.
        let land = learned.lock().await.load.land;
        let mut profile = ems_grid::stress::StressProfile::new(land);
        let seen: Vec<_> = events.into_iter().map(|e| e.event).collect();
        // The window is the **denominator** and only this layer knows it: every
        // quarter hour of it that no event covers is one the household was not
        // reduced in. A box that was off for part of it therefore reports
        // *less* exposure than it had, which is the safe direction for a figure
        // a household reads.
        profile.observe((from, now), &seen);

        let busiest = profile.busiest();
        self.exposure = Some(Exposure {
            days_of_record: Self::EXPOSURE_LOOKBACK.whole_days(),
            hours_reduced: profile.hours_reduced(),
            busiest_quarter_hour: busiest.map(|b| b.index),
            busiest_frequency: busiest.map_or(0.0, |b| b.frequency),
            typical_ceiling_kw: busiest.and_then(|b| b.ceiling).map(Power::kw),
        });
        self.exposure_at = Some(now);
    }
}

/// Record how far the connection point went over its § 9 EEG ceiling.
///
/// The guard derives that ceiling from the site on every tick — § 9 Abs. 2
/// applies to the plant by force of law rather than arriving on a wire — so this
/// asks it the same question and compares the answer with what the meter
/// actually saw.
///
/// § 14a is kept as *events*, because an instruction has a beginning and an end
/// and `[A1 7.2]` asks for a record of it. § 9 Abs. 2 has no event to open, so
/// there was nothing for a day report to be built from and the fleet's answer
/// about one of the two statutory limits on this connection point was silence.
fn watch_feed_in(managed: &Managed, carried: &mut Carried, observed: &Observed) {
    let Some(grid) = observed.state.grid.and_then(|m| m.power) else {
        return;
    };
    carried.feed_in.tick(
        grid.outflow(),
        ems_grid::para9::site_feed_in_ceiling(
            &managed.site,
            observed.limits.mgcp_factor,
            observed.limits.feed_in_ceiling,
        )
        .map(|(power, _)| power),
    );
}

async fn household_requests(
    overrides: &crate::runtime::overrides::Overrides,
    goals: &crate::home::Goals,
    evse: Option<&AssetId>,
    observed: &Observed,
    prices: Option<&ems_tariff::PriceStack>,
    now: OffsetDateTime,
) -> BTreeMap<AssetId, UserOverride> {
    let mut wanted = overrides.active(now).await;
    if let Some(id) = evse {
        let slot = Slot::containing(now);
        let cap = goals.get().car.and_then(|g| g.price_cap_ct);
        let allowed = cap.is_none_or(|c| prices.is_some_and(|p| p.within_cap(slot, c)));
        let known = prices
            .and_then(|p| p.at(slot))
            .is_some_and(|p| p.price_known);
        let vehicle = observed
            .vehicles
            .get(id)
            .filter(|_| !observed.silent.contains(id));
        if goals.boost_for_tick(vehicle, allowed && known, now) {
            wanted.insert(id.clone(), UserOverride::Boost);
        }
        if !allowed {
            wanted.insert(id.clone(), UserOverride::Pause);
        }
    }
    wanted
}

/// One turn of the loop: drain the drivers, decide, command, account.
///
/// Returns what a screen should show and how many devices could not be heard
/// from, which is what readiness is computed from.
#[allow(clippy::too_many_arguments)]
async fn tick(
    arbiter: &Arbiter,
    managed: &Managed,
    registry: &Shared,
    overrides: &crate::runtime::overrides::Overrides,
    goals: &crate::home::Goals,
    mut cem: BTreeMap<AssetId, ems_realtime::CemRequest>,
    cem_status: crate::runtime::s2::CemStatus,
    plan: Option<&ems_core::prelude::Plan>,
    learned: &Arc<Mutex<crate::runtime::planner::Learned>>,
    prices: &Arc<tokio::sync::RwLock<Option<ems_tariff::PriceStack>>>,
    store: Option<&Arc<Mutex<crate::store::Store>>>,
    series: Option<&crate::series::Series>,
    carried: &mut Carried,
    dt: Duration,
    now: OffsetDateTime,
) -> (Status, usize) {
    // A quarter hour is what a plan commits energy over, so the tally that
    // tracks it resets on the boundary rather than on a timer of its own — and
    // the boundary is also the only moment at which a quarter hour is *over*,
    // which is what makes it the right place to teach the forecasts.
    let slot = Slot::containing(now);
    if slot != carried.delivered_slot {
        close_the_quarter_hour(managed, learned, store, carried, slot, now).await;
    }

    // Counted here rather than derived from the plan's age on the screen: the
    // screen answers "how stale is the plan now", and the fleet asks "how much
    // of the day did this box spend without one" — which is a sum over ticks and
    // cannot be recovered from a single instant.
    // A plan the arbiter no longer follows is a tick without one.
    carried.unplanned.tick(
        plan.is_some_and(|p| !p.is_stale(now, arbiter.config().max_plan_age)),
        dt,
    );

    // ── 1. What the drivers said ────────────────────────────────────────────
    let (observed, failsafe, events) = {
        let mut guard = registry.lock().await;
        // Taken rather than merely folded: the § 14a evidence record is built
        // from exactly these, and an event nobody journals is a control action
        // nobody can prove was carried out.
        let events = guard.drain();
        for (asset, event) in &events {
            tracing::debug!(%asset, ?event, "a driver reported");
        }
        let failsafe = guard
            .failsafe()
            .get(&ems_drv::LimitDirection::Consumption)
            .copied();
        // The connection point is named rather than guessed: `[A1 2.3]` is
        // measured *there*, and a registry that had to work out which of its
        // meters was the grid one would be inferring the most important fact in
        // the system from an asset kind.
        (
            guard.observe(managed.grid_meter.as_ref(), now),
            failsafe,
            events,
        )
    };
    keep_the_failsafe(failsafe, carried, store).await;

    let current_prices = prices.read().await;
    if let Some(price) = current_prices.as_ref().and_then(|stack| stack.at(slot))
        && carried.slot_price.as_ref() != Some(price)
    {
        carried.slot_price = Some(price.clone());
    }
    let wanted = household_requests(
        overrides,
        goals,
        managed.evse.as_ref(),
        &observed,
        current_prices.as_ref(),
        now,
    )
    .await;
    drop(current_prices);

    // ── 2. The decision ─────────────────────────────────────────────────────
    let superseded = plan
        .filter(|p| !p.is_stale(now, arbiter.config().max_plan_age))
        .and_then(|p| Some((p.slot_at(now)?, goals.goals_for_plan(p.id))))
        .map_or_else(Vec::new, |(slot, saved)| {
            respect_household_goals(&mut cem, &managed.site, &observed, slot, saved, now)
        });
    let decision = decide(
        arbiter,
        Tick {
            now,
            site: &managed.site,
            state: &observed.state,
            limits: &observed.limits,
            plan,
            overrides: &wanted,
            cem: &cem,
            previous: &carried.previous,
            delivered: &carried.delivered,
            phases: &carried.phases,
            thermal: &carried.thermal,
        },
        managed.storage_control.as_ref(),
        relinked(&events),
    );

    // ── 3. Back to the hardware ─────────────────────────────────────────────
    if !managed.shadow {
        deliver(registry, &decision.setpoints, now).await;
    }

    carried.account_decision(managed, &observed, &decision, dt, now);

    // …and whether the § 9 EEG ceiling held.
    watch_feed_in(managed, carried, &observed);

    // ── 4. The record `[A1 7.2]` asks for ──────────────────────────────────
    //
    // Built as the loop runs, because a record reconstructed afterwards from
    // logs that were never kept is not a record — and what it documents is the
    // one thing a network operator may come back and ask about two years later.
    record(managed, carried, &observed, &decision, store, now).await;

    // …and what the *house* did, which is a different question and is what the
    // forecasts are taught from. **Measured** rather than commanded: a forecast
    // trained on what the box asked for would learn its own behaviour.
    //
    // Under the load convention the household's own uninstrumented load is the
    // grid meter less the sum of the assets — the same residual the arbiter
    // reports. Where the grid meter is silent there is nothing to learn from
    // this tick, and nothing is invented: a house nobody measured did not use
    // nothing.
    meter(managed, carried, &observed, dt);

    // …and the tick itself, for the household's own history. Written **after**
    // the evidence record and the meters: a series is diagnostic, and a store
    // that could not take it must not delay a record `[A1 7.2]` asks for.
    if let Some(series) = series
        && let Err(error) = series.record_events(
            &events,
            managed.grid_meter.as_ref(),
            decision.verdict.netzwirksam,
            now,
        )
    {
        tracing::warn!(%error, "some diagnostic observations could not be recorded");
    }

    carried.refresh_exposure(store, learned, now).await;

    carried.previous.clone_from(&decision.commanded);
    carried.phases.clone_from(&decision.phases);
    carried.thermal.clone_from(&decision.thermal);

    let (mut screen, silent) =
        tick_status(managed, carried, observed, decision, cem_status, plan, now);
    for id in superseded {
        screen
            .overriding
            .entry(id)
            .or_insert_with(|| "household goal".to_owned());
    }
    (screen, silent)
}

fn respect_household_goals(
    cem: &mut BTreeMap<AssetId, ems_realtime::CemRequest>,
    site: &Site,
    observed: &Observed,
    slot: &ems_core::prelude::SlotPlan,
    saved: crate::home::GoalSet,
    now: OffsetDateTime,
) -> Vec<AssetId> {
    let mut superseded = Vec::new();
    cem.retain(|id, request| {
        let has_goal = match site.asset(id) {
            Some(ems_core::prelude::Asset::Evse(_)) => {
                saved.car.is_some()
                    && observed
                        .vehicles
                        .get(id)
                        .and_then(|v| v.current_soc(now))
                        .is_some()
            }
            Some(ems_core::prelude::Asset::Dhw(_)) => saved.tank.is_some(),
            _ => false,
        };
        let target = slot.target(id);
        if has_goal
            && !observed.silent.contains(id)
            && target.is_some_and(|t| conflicts_with_request(request, t.power))
        {
            superseded.push(id.clone());
            false
        } else {
            true
        }
    });
    superseded
}

fn conflicts_with_request(request: &ems_realtime::CemRequest, planned: Power) -> bool {
    request
        .power
        .is_some_and(|power| (power - planned).abs() > Power::new(f64::EPSILON))
        || request
            .envelope
            .is_some_and(|bound| !bound.contains(planned))
}

fn tick_status(
    managed: &Managed,
    carried: &Carried,
    observed: Observed,
    decision: ems_realtime::Decision,
    cem_status: crate::runtime::s2::CemStatus,
    plan: Option<&ems_core::prelude::Plan>,
    now: OffsetDateTime,
) -> (Status, usize) {
    let silent = observed.silent.len();
    let overriding = binding_rules(&decision);
    let reasons = reasons_of(&decision);
    (
        Status {
            storage_feedback: observed.storage_feedback.clone(),
            shadow: managed.shadow,
            at: Some(now),
            // Carried, not recomputed: the roof's verdict is settled once a day
            // on the local-day boundary, and a tick is a second.
            roof_health: carried.roof_health,
            last_day: carried.last_day.clone(),
            // Carried rather than recomputed: the exposure is a summary of two
            // years of record and a tick is a second. `Carried::exposure` is
            // refreshed on its own slow cadence.
            exposure: carried.exposure.clone(),
            commanded: if managed.shadow {
                BTreeMap::new()
            } else {
                decision.commanded
            },
            silent: observed.silent.iter().cloned().collect(),
            assumed_available: observed.assumed_available.iter().cloned().collect(),
            assumed_nominal: decision.verdict.assumed_nominal.clone(),
            cem: cem_status,
            overriding,
            reasons,
            grid: observed.state.grid.and_then(|m| m.power),
            minimum: Some(decision.verdict.minimum_power),
            in_failsafe: observed.limits.in_failsafe,
            readings: readings_of(&observed),
            disobedient: observed.disobedient.clone(),
            // No driver at all, or one that cannot express what it is asked.
            undriven: managed
                .undriven
                .iter()
                .chain(&observed.uncommandable)
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            last_measured: observed.last_measured,
            feed_in_ceiling: observed.limits.feed_in_ceiling,
            steuve_ceiling: observed.limits.steuve_ceiling,
            steuve_budget: decision.verdict.steuve_budget,
            netzwirksam: Some(decision.verdict.netzwirksam),
            balance_residual: decision.balance_residual,
            // From the plan the box actually published, not from when the
            // process started: a box that has been planning for a week and
            // stopped an hour ago is a different thing from one that has never
            // planned, and only one of them is a fault.
            minutes_without_a_plan: plan.map_or(i64::MAX, |p| (now - p.created_at).whole_minutes()),
            overruns: carried.overruns,
            plan_expected_eur: plan
                .and_then(|p| p.expected_cost.as_ref())
                .map(ems_core::prelude::CostBreakdown::total),
            plan_baseline_eur: plan
                .and_then(|p| p.baseline_cost.as_ref())
                .map(ems_core::prelude::CostBreakdown::total),
        },
        silent,
    )
}

#[cfg(test)]
mod goal_priority_tests {
    use super::*;
    use crate::home::{CarGoal, Goals};
    use ems_core::prelude::{AssetTarget, Envelope, PlanId, SlotPlan};
    use ems_realtime::CemRequest;

    #[tokio::test]
    async fn a_replanned_household_goal_supersedes_only_conflicting_manager_instructions() {
        let house = crate::Household::build(&crate::HouseholdConfig::default()).unwrap();
        let id = house.evse.unwrap();
        let now = OffsetDateTime::UNIX_EPOCH;
        let until = now + time::Duration::hours(1);
        let planned = Power::from_kw(6.0);
        let slot = SlotPlan {
            grid: None,
            slot: Slot::containing(now),
            targets: vec![AssetTarget::fixed(id.clone(), planned)],
            marginal_eur_per_kwh: None,
            flexibility_eur_per_kwh: None,
        };
        let saved = Goals::default();
        let goal = CarGoal {
            target_soc: 0.8,
            by_minute: 420,
            price_cap_ct: None,
        };
        saved.change(|g| g.car = Some(goal)).await.unwrap();
        let plan_id = PlanId::new();
        saved.record_plan(plan_id, saved.get());
        let mut observed = Observed::default();
        observed.vehicles.insert(
            id.clone(),
            ems_drv::VehiclePresence {
                connected: true,
                soc: Some(0.3),
                capacity_wh: Some(60_000.0),
                at: now,
            },
        );
        let refused = |request, at, snapshot: &Observed| {
            let mut requests = BTreeMap::from([(id.clone(), request)]);
            let superseded = respect_household_goals(
                &mut requests,
                &house.site,
                snapshot,
                &slot,
                saved.goals_for_plan(plan_id),
                at,
            );
            assert_eq!(requests.is_empty(), !superseded.is_empty());
            !superseded.is_empty()
        };
        let pause = CemRequest::power(Power::ZERO, until);
        assert!(refused(pause, now, &observed));
        assert!(!refused(CemRequest::power(planned, until), now, &observed));
        assert!(refused(
            CemRequest::envelope(Envelope::at_most(Power::from_kw(2.0)), until),
            now,
            &observed
        ));
        observed.vehicles.get_mut(&id).unwrap().connected = false;
        assert!(!refused(pause, now, &observed));
        observed.vehicles.get_mut(&id).unwrap().connected = true;
        saved
            .change(|g| {
                g.car = Some(CarGoal {
                    target_soc: 0.7,
                    ..goal
                });
            })
            .await
            .unwrap();
        assert!(
            !refused(pause, now, &observed),
            "the old plan cannot speak for a freshly edited goal"
        );
    }
}

#[cfg(test)]
mod tariff_register_tests {
    use super::*;

    #[test]
    fn forecast_scoring_requires_a_full_quarter_of_measured_roof_and_connection_data() {
        let mut carried = carried_from(time::OffsetDateTime::UNIX_EPOCH);
        let quarter = Duration::from_mins(15);
        carried.seen = quarter;
        carried.pv_seen = quarter;
        assert!(!carried.has_forecast_actuals());
        carried.grid_measured_seen = quarter;
        assert!(carried.has_forecast_actuals());
        carried.pv_seen = Duration::from_secs(899);
        assert!(!carried.has_forecast_actuals());
    }

    #[test]
    fn a_late_tick_loses_no_energy_and_a_suspended_box_invents_none() {
        let second = Duration::from_secs(1);
        assert_eq!(
            held_for(Duration::from_millis(2_300), second),
            Duration::from_millis(2_300)
        );
        assert_eq!(held_for(Duration::from_secs(3_600), second), second);
    }

    #[test]
    fn a_day_that_ended_while_the_box_was_off_is_closed_when_it_starts() {
        let mut store = crate::store::Store::in_memory().unwrap();
        let noon = time::macros::datetime!(2026-11-23 11:00 UTC);
        let recorded = |at| crate::store::Recorded {
            registers: ems_grid::mispel::QuarterHour {
                grid_draw: rust_decimal::dec!(0.25),
                ..ems_grid::mispel::QuarterHour::empty(Slot::containing(at))
            },
            watched: false,
            replay: None,
            storage: None,
            terms: None,
            production: None,
        };
        store.put_quarter_hour(&recorded(noon), noon).unwrap();
        let morning = noon + time::Duration::hours(20);
        store.put_quarter_hour(&recorded(morning), morning).unwrap();

        catch_up(&mut store, "haus", morning);
        catch_up(&mut store, "haus", morning);

        let days: Vec<_> = store
            .closed_days()
            .unwrap()
            .into_iter()
            .map(|d| d.day)
            .collect();
        assert_eq!(
            days,
            ["2026-11-23"],
            "the day that is over, once, and not today"
        );
        assert_eq!(store.pending_outbound(9).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn measured_energy_survives_without_price_or_forecast() {
        let now = time::macros::datetime!(2026-11-23 10:00 UTC);
        let mut carried = carried_from(now);
        carried.grid_measured_seen = Duration::from_mins(15);
        carried.grid_draw_wh = 1_250.0;
        let store = Arc::new(Mutex::new(crate::store::Store::in_memory().unwrap()));
        register(false, &carried, Some(&store), None).await;
        let rows = store.lock().await.quarter_hours().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.registers.grid_draw, rust_decimal::dec!(1.25));
        assert!(row.terms.is_none());
        assert!(row.registers.spot_price.is_none());
        assert!(row.registers.anzulegender_wert.is_none());
    }

    /// A device whose link comes back may have missed the last command, or lost
    /// its power and forgotten it.
    #[test]
    fn a_device_is_told_again_when_its_link_comes_back_and_not_otherwise() {
        use ems_drv::{DriverEvent, LinkState};
        let home = crate::Household::build(&crate::HouseholdConfig::default()).unwrap();
        let asset = home.evse.clone().unwrap();
        let now = time::macros::datetime!(2026-11-23 10:00 UTC);
        let idle = ems_core::prelude::Measurement::power(now, Power::ZERO);
        let state = ems_realtime::guard::SiteState {
            grid: Some(idle),
            assets: home
                .site
                .assets
                .iter()
                .map(|a| (a.id().clone(), idle))
                .collect(),
            ..Default::default()
        };
        let (limits, wanted, cem) = Default::default();
        let (delivered, phases) = Default::default();
        let arbiter = Arbiter::new(ArbiterConfig::default());
        let mut previous = BTreeMap::new();
        let mut thermal = BTreeMap::new();
        let mut told = |events: &[(AssetId, DriverEvent)]| {
            let tick = Tick {
                now,
                site: &home.site,
                state: &state,
                limits: &limits,
                plan: None,
                overrides: &wanted,
                cem: &cem,
                previous: &previous,
                delivered: &delivered,
                phases: &phases,
                thermal: &thermal,
            };
            let decision = decide(&arbiter, tick, None, relinked(events));
            previous.clone_from(&decision.commanded);
            thermal.clone_from(&decision.thermal);
            decision.setpoints.iter().any(|s| s.asset == asset)
        };
        let link = |state| [(asset.clone(), DriverEvent::Link(state))];

        assert!(told(&[]), "the first tick tells everybody");
        assert!(!told(&[]), "and an unchanged target is not repeated");
        assert!(!told(&link(LinkState::Down)));
        assert!(told(&link(LinkState::Up)));
        assert!(!told(&[]));
    }
}
