//! A Mietshaus behind one connection: a heat pump, six tenants' wallboxes over
//! OCPP 1.6J, a 30 kWp roof and the common load.
//!
//! The network operator's § 14a instruction arrives at the connection point and
//! the guard's own allocation splits it; each tenant's wallbox has a priority
//! from the tenancy agreement, which becomes its allocation weight. Every limit a
//! device received goes into the journal with its time, value, reason and
//! whether the device confirmed it. The day is logical time, so the journal is
//! the same on every run.

use anyhow::{Context, Result};
use ems_core::asset::{HeatPump, HeatPumpControl, Meter, MeterRole};
use ems_core::prelude::CopCurve;
use ems_core::prelude::{
    Asset, AssetId, AssetMeta, AssetTarget, Capabilities, Circuit, CircuitId, Circuits, Current,
    Evse, FlexibleLoad, GeoPoint, GridConnection, GuardRule, Horizon, LoadKind, Measurement,
    Para9Status, PhaseConnection, Plan, Power, PvArray, Site, SiteId, Slot, SlotPlan,
};
use ems_grid::para14a::{ControlMode, minimum_power};
use ems_realtime::guard::{GridLimits, SiteState};
use ems_realtime::{Arbiter, ArbiterConfig, Tick};
use ocpp_kit::types::{DateTime, Decimal};
use ocpp_kit::{
    RawValue, Version,
    engine::IncomingRequest,
    rpc::CallError,
    transport::{
        Admission, Auth, AuthOutcome, BasicAuthPassword, BoxFuture, Credentials, Csms, CsmsHandle,
        Ctx, Handle, Handler, Station as ChargePoint,
    },
    v1_6::{
        BootNotificationRequest, BootNotificationResponse, ChargingProfile, ChargingProfileKind,
        ChargingProfilePurpose, ChargingProfileStatus, ChargingRateUnit, ChargingSchedule,
        ChargingSchedulePeriod, CsRequest, CsmsRequest, RegistrationStatus,
        SetChargingProfileRequest, SetChargingProfileResponse,
    },
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::Duration as WallDuration;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;
use tokio::time::timeout;

/// The day: a January Wednesday, when the roof gives little and the evening peak
/// is the network's.
const DAY: OffsetDateTime = datetime!(2026-01-14 00:00 +01:00);
/// The § 14a instruction at the connection, 18:00 to 20:00 local time.
const INSTRUCTION: (u32, u32) = (18 * 60, 20 * 60);
/// A wallbox's nameplate: 16 A on three phases.
const WALLBOX_KW: f64 = 11.0;
const HEAT_PUMP_KW: f64 = 9.0;
/// The house connection: 63 A on three phases.
const FUSE_A: f64 = 63.0;
/// A change smaller than this is not a new limit.
const DEADBAND_W: f64 = 100.0;

/// One tenant's wallbox. The tenancy agreement gives the priority, 1 first;
/// the tenant's name is not the building's to journal.
struct Wallbox {
    id: &'static str,
    priority: u8,
    /// Minutes after midnight the car arrives.
    arrives: u32,
    /// What the car still needs, kWh.
    needs_kwh: f64,
    /// Whether the station answers a charging profile at all.
    confirms: bool,
}

const WALLBOXES: [Wallbox; 6] = [
    Wallbox {
        id: "wallbox-1",
        priority: 1,
        arrives: 17 * 60 + 30,
        needs_kwh: 18.0,
        confirms: true,
    },
    Wallbox {
        id: "wallbox-2",
        priority: 1,
        arrives: 17 * 60 + 45,
        needs_kwh: 25.0,
        confirms: true,
    },
    Wallbox {
        id: "wallbox-3",
        priority: 2,
        arrives: 18 * 60 + 10,
        needs_kwh: 12.0,
        confirms: true,
    },
    Wallbox {
        id: "wallbox-4",
        priority: 2,
        arrives: 16 * 60 + 50,
        needs_kwh: 30.0,
        confirms: true,
    },
    Wallbox {
        id: "wallbox-5",
        priority: 3,
        arrives: 17 * 60 + 40,
        needs_kwh: 20.0,
        confirms: true,
    },
    // A station that never takes a profile: it charges at its nameplate.
    Wallbox {
        id: "wallbox-6",
        priority: 3,
        arrives: 17 * 60 + 15,
        needs_kwh: 15.0,
        confirms: false,
    },
];

/// The minutes its meter sends a reading that is not a number.
const GARBLED: (&str, u32, u32) = ("wallbox-3", 19 * 60, 19 * 60 + 5);

/// One limit a device received.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    /// Local time, `HH:MM`.
    pub at: String,
    pub device: String,
    pub limit_w: i64,
    pub reason: String,
    /// Whether the device confirmed it. A wallbox that did not is counted at its
    /// nameplate until it does.
    pub confirmed: bool,
}

/// The day's journal and the instruction it ran under.
#[derive(Debug, Serialize)]
pub struct Day {
    /// The § 14a instruction at the connection, W: the EMS minimum for the
    /// building's controllable devices `[BK6-22-300 A1 4.5.2]`.
    pub instruction_w: i64,
    pub instruction_from: String,
    pub instruction_until: String,
    /// The most the controllable devices drew together while the instruction
    /// held, from their meters, W: what the operator's meter would see of them.
    pub controllable_peak_w: i64,
    pub journal: Vec<Entry>,
}

/// Run the day.
///
/// # Errors
/// When the loopback OCPP stations cannot be started or do not register.
pub async fn run() -> Result<Day> {
    let site = site()?;
    let instruction = minimum_power(&ems_grid::classify_at(&site.assets, DAY), ControlMode::Ems);
    let stations = Stations::start().await?;
    let simulated = simulate(&site, instruction, &stations).await;
    stations.stop().await;
    let (journal, peak) = simulated?;
    Ok(Day {
        instruction_w: watts(instruction),
        instruction_from: clock(INSTRUCTION.0),
        instruction_until: clock(INSTRUCTION.1),
        controllable_peak_w: watts(peak),
        journal,
    })
}

/// The journal for a person, or the whole day as one JSON document with `json`.
///
/// # Errors
/// When an entry does not serialise, which a plain record cannot fail to.
pub fn render(day: &Day, json: bool) -> Result<String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(day)?)?;
        return Ok(out);
    }
    writeln!(
        out,
        "§ 14a instruction {}–{}: {:.1} kW at the connection, the EMS minimum for its devices; \
         the devices drew at most {:.1} kW",
        day.instruction_from,
        day.instruction_until,
        day.instruction_w as f64 / 1000.0,
        day.controllable_peak_w as f64 / 1000.0
    )?;
    for e in &day.journal {
        // An unconfirmed entry's reason already says so.
        writeln!(
            out,
            "{}  {:<12} {:>6.1} kW  {}",
            e.at,
            e.device,
            e.limit_w as f64 / 1000.0,
            e.reason
        )?;
    }
    Ok(out)
}

async fn simulate(
    site: &Site,
    instruction: Power,
    stations: &Stations,
) -> Result<(Vec<Entry>, Power)> {
    let arbiter = Arbiter::new(ArbiterConfig::default());
    let heat_pump = id("waermepumpe");
    let common = id("allgemeinstrom");
    let pv = id("pv");
    let mut need: BTreeMap<AssetId, f64> =
        WALLBOXES.iter().map(|w| (id(w.id), w.needs_kwh)).collect();
    // What each station holds: the last profile it confirmed, or nothing.
    let mut held: BTreeMap<AssetId, Power> = BTreeMap::new();
    let mut unconfirmed = std::collections::BTreeSet::new();
    let mut previous = BTreeMap::new();
    let mut phases = BTreeMap::new();
    let mut thermal = BTreeMap::new();
    let mut last: BTreeMap<AssetId, (Power, String)> = BTreeMap::new();
    let mut draw: BTreeMap<AssetId, Power> = BTreeMap::new();
    let mut journal = Vec::new();
    let mut peak = Power::ZERO;

    for minute in 0..24 * 60 {
        let now = DAY + Duration::minutes(i64::from(minute));
        // What the meters say, from what each device did last minute.
        let mut state = SiteState::default();
        let mut grid = Power::ZERO;
        let roof = Power::from_kw(-sun_kw(minute));
        for (asset, kw) in [
            (&pv, roof),
            (&common, Power::from_kw(common_kw(minute))),
            (&heat_pump, *draw.get(&heat_pump).unwrap_or(&Power::ZERO)),
        ] {
            grid += kw;
            state
                .assets
                .insert(asset.clone(), Measurement::power(now, kw));
        }
        for w in &WALLBOXES {
            let asset = id(w.id);
            let kw = draw.get(&asset).copied().unwrap_or(Power::ZERO);
            grid += kw;
            let garbled = w.id == GARBLED.0 && (GARBLED.1..GARBLED.2).contains(&minute);
            if let Some(reading) = reading(if garbled { f64::NAN } else { kw.kw() }) {
                state.assets.insert(asset, Measurement::power(now, reading));
            }
        }
        state.grid = Some(Measurement::power(now, grid));

        let ordered = (INSTRUCTION.0..INSTRUCTION.1).contains(&minute);
        let limits = GridLimits {
            steuve_ceiling: ordered.then_some(instruction),
            steuve_since: ordered.then_some(DAY + Duration::minutes(i64::from(INSTRUCTION.0))),
            ..GridLimits::default()
        };
        let plan = plan(now, &need, minute);
        // A station that refused its profile is one the building cannot
        // command: the guard takes its measured draw, or its nameplate without
        // a reading, off the § 14a budget before sharing the rest.
        let mut site = site.clone();
        for asset in &mut site.assets {
            if let Asset::Evse(evse) = asset
                && unconfirmed.contains(&evse.meta.id)
            {
                evse.meta.capabilities = Capabilities::MEASURE;
            }
        }
        let decision = arbiter.tick(Tick {
            now,
            site: &site,
            state: &state,
            limits: &limits,
            plan: Some(&plan),
            overrides: &BTreeMap::new(),
            cem: &BTreeMap::new(),
            previous: &previous,
            delivered: &BTreeMap::new(),
            phases: &phases,
            thermal: &thermal,
        });

        for asset in std::iter::once(&heat_pump).chain(need.keys()) {
            if unconfirmed.contains(asset) {
                continue;
            }
            let told = decision
                .commanded
                .get(asset)
                .copied()
                .unwrap_or(Power::ZERO);
            let reason = decision
                .verdict
                .binding_at(asset, told)
                .map_or_else(|| "demand".to_owned(), |rule: GuardRule| rule.to_string());
            let changed = last.get(asset).is_none_or(|(was, why)| {
                (was.get() - told.get()).abs() >= DEADBAND_W || *why != reason
            });
            if !changed {
                continue;
            }
            let confirmed = *asset == heat_pump || stations.send(asset, now, told).await;
            last.insert(asset.clone(), (told, reason.clone()));
            if confirmed {
                if *asset != heat_pump {
                    held.insert(asset.clone(), told);
                }
                journal.push(Entry {
                    at: clock(minute),
                    device: asset.to_string(),
                    limit_w: watts(told),
                    reason,
                    confirmed,
                });
            } else {
                unconfirmed.insert(asset.clone());
                journal.push(Entry {
                    at: clock(minute),
                    device: asset.to_string(),
                    limit_w: watts(Power::from_kw(WALLBOX_KW)),
                    reason: "profile not confirmed: counted at its nameplate".to_owned(),
                    confirmed,
                });
            }
        }

        // What each device does this minute.
        let wants_heat = Power::from_kw(heat_pump_kw(minute));
        let told = decision
            .commanded
            .get(&heat_pump)
            .copied()
            .unwrap_or(Power::ZERO);
        draw.insert(heat_pump.clone(), wants_heat.min(told.max(Power::ZERO)));
        for w in &WALLBOXES {
            let asset = id(w.id);
            let left = need.get_mut(&asset).expect("every wallbox");
            let car = if minute >= w.arrives && *left > 0.0 {
                Power::from_kw(WALLBOX_KW)
            } else {
                Power::ZERO
            };
            // A station without a confirmed profile charges at its nameplate.
            let kw = held.get(&asset).map_or(car, |limit| car.min(*limit));
            *left = (*left - kw.kw() / 60.0).max(0.0);
            draw.insert(asset, kw);
        }
        if ordered {
            let controllable: Power = draw
                .iter()
                .filter(|(asset, _)| **asset != common && **asset != pv)
                .map(|(_, kw)| *kw)
                .sum();
            peak = peak.max(controllable);
        }
        previous = decision.commanded;
        phases = decision.phases;
        thermal = decision.thermal;
    }
    Ok((journal, peak))
}

/// A meter reading, where it is one: a value that is not a finite power of zero
/// or more is absent, and the guard reserves the device's nameplate for it.
fn reading(kw: f64) -> Option<Power> {
    (kw.is_finite() && kw >= 0.0).then(|| Power::from_kw(kw))
}

/// The plan: the heat pump asks for what the building needs; each car that
/// still needs energy asks for the wallbox's nameplate, weighted by the
/// tenant's priority.
fn plan(now: OffsetDateTime, need: &BTreeMap<AssetId, f64>, minute: u32) -> Plan {
    let mut plan = Plan::empty(Horizon::new(now, 1), now);
    let mut heating = AssetTarget::fixed(id("waermepumpe"), Power::from_kw(heat_pump_kw(minute)));
    heating.marginal_eur_per_kwh = Some(priority_value(1));
    let targets = std::iter::once(heating)
        .chain(
            WALLBOXES
                .iter()
                .filter(|w| minute >= w.arrives && need[&id(w.id)] > 0.0)
                .map(|w| {
                    let mut target = AssetTarget::fixed(id(w.id), Power::from_kw(WALLBOX_KW));
                    target.marginal_eur_per_kwh = Some(priority_value(w.priority));
                    target
                }),
        )
        .collect();
    plan.slots.push(SlotPlan {
        grid: None,
        slot: Slot::containing(now),
        targets,
        marginal_eur_per_kwh: None,
        flexibility_eur_per_kwh: None,
    });
    plan
}

/// The value that gives priority `p` the allocation weight `4 − p`: the
/// arbiter weighs by the square root of value over €0,30/kWh.
fn priority_value(priority: u8) -> f64 {
    let weight = f64::from(4 - priority.clamp(1, 3));
    0.30 * weight * weight
}

/// Winter sun on 30 kWp: up at 08:30, down at 16:30, 9 kW at noon.
fn sun_kw(minute: u32) -> f64 {
    let (rise, set) = (8.5 * 60.0, 16.5 * 60.0);
    let m = f64::from(minute);
    if m <= rise || m >= set {
        return 0.0;
    }
    9.0 * (std::f64::consts::PI * (m - rise) / (set - rise)).sin()
}

/// The flats and the stairwell: 2 kW at night, 6 kW in the evening.
fn common_kw(minute: u32) -> f64 {
    match minute / 60 {
        0..=5 => 2.0,
        6..=8 | 12..=13 => 4.0,
        17..=21 => 6.0,
        _ => 3.0,
    }
}

/// What the heat pump wants: its nameplate in the cold evening, less by day.
fn heat_pump_kw(minute: u32) -> f64 {
    match minute / 60 {
        0..=5 => 5.0,
        16..=21 => HEAT_PUMP_KW,
        _ => 4.0,
    }
}

fn site() -> Result<Site> {
    let main = CircuitId::new("main")?;
    let meta = |name: &str, kw: f64, capabilities: Capabilities| -> Result<AssetMeta> {
        Ok(AssetMeta::new(
            AssetId::new(name)?,
            main.clone(),
            PhaseConnection::Three,
            Power::from_kw(kw),
        )
        .with_capabilities(Capabilities::MEASURE | capabilities)
        .commissioned(time::macros::date!(2025 - 09 - 01)))
    };
    let driven = Capabilities::LIMIT_CONSUMPTION | Capabilities::SET_POWER;
    let mut assets = vec![
        Asset::Pv(PvArray {
            meta: meta("pv", 30.0, Capabilities::LIMIT_PRODUCTION)?,
            kwp_dc: Power::from_kw(30.0),
            ac_nominal: Power::from_kw(25.0),
            tilt_deg: 30.0,
            azimuth_deg: 180.0,
            para9: Para9Status::default(),
        }),
        Asset::HeatPump(HeatPump {
            meta: meta("waermepumpe", HEAT_PUMP_KW, Capabilities::LIMIT_CONSUMPTION)?,
            electrical_nominal: Power::from_kw(HEAT_PUMP_KW),
            heating_rod: None,
            cooling_electrical: None,
            control: HeatPumpControl::PowerCeiling,
            modulating: true,
            comfort_min_c: 20.0,
            comfort_max_c: 23.0,
            cop: CopCurve::air_source(),
        }),
        Asset::Load(FlexibleLoad {
            meta: AssetMeta::new(
                AssetId::new("allgemeinstrom")?,
                main.clone(),
                PhaseConnection::Three,
                Power::from_kw(15.0),
            )
            .with_capabilities(Capabilities::MEASURE),
            nominal: Power::from_kw(3.0),
            kind: LoadKind::Fixed,
        }),
        Asset::Meter(Meter {
            meta: AssetMeta::new(
                AssetId::new("netzanschluss-zaehler")?,
                main.clone(),
                PhaseConnection::Three,
                Power::new(FUSE_A * 230.0 * 3.0),
            )
            .with_capabilities(Capabilities::MEASURE),
            role: MeterRole::GridConnection,
            subject: None,
        }),
    ];
    for w in &WALLBOXES {
        assets.push(Asset::Evse(Evse {
            meta: meta(w.id, WALLBOX_KW, driven)?,
            min_current: Current::new(6.0),
            max_current: Current::new(16.0),
            bidirectional: false,
            public: false,
            charge_limit: None,
        }));
    }
    Ok(Site::new(
        SiteId::new(),
        GeoPoint {
            latitude: 51.34,
            longitude: 12.37,
            altitude_m: 113.0,
        },
        GridConnection::new(Current::new(FUSE_A)),
        Circuits::new(vec![Circuit::new(main, None, Current::new(FUSE_A))])?,
        assets,
    )?)
}

fn id(name: &str) -> AssetId {
    AssetId::new(name).expect("a literal identifier")
}

fn clock(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

#[allow(clippy::cast_possible_truncation)]
fn watts(power: Power) -> i64 {
    power.get().round() as i64
}

/// The six stations on loopback, each admitted by its own password made for
/// this run, and the central system that sends them their profiles.
struct Stations {
    central: CsmsHandle,
    stations: BTreeMap<AssetId, Handle>,
    serving: tokio::task::JoinHandle<()>,
}

impl Stations {
    async fn start() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let mut keys = BTreeMap::new();
        for w in &WALLBOXES {
            keys.insert(w.id, BasicAuthPassword::generate(Version::V1_6)?);
        }
        let expected = keys.clone();
        let csms = Csms::builder()
            .bind(addr)
            .versions([Version::V1_6])
            .max_connections(WALLBOXES.len())
            .supersede_existing(false)
            .authenticate(move |auth: Auth| {
                let verdict = match (expected.get(auth.identity.as_str()), &auth.credentials) {
                    (Some(key), Credentials::Basic { password, .. }) if key.verify(password) => {
                        Admission::new().into()
                    }
                    _ => AuthOutcome::Reject,
                };
                std::future::ready(verdict)
            })
            .handler(Registrar)
            .build()?;
        let central = csms.handle();
        let serving = tokio::spawn(async move {
            let _ = csms.serve_on(listener).await;
        });
        let url = format!("ws://{addr}/ocpp");
        let mut stations = BTreeMap::new();
        for w in &WALLBOXES {
            let station = ChargePoint::builder()
                .identity(w.id)?
                .url(&url)
                .versions([Version::V1_6])
                .password(keys.remove(w.id).expect("a key for every station"))
                .reconnect(false)
                .handler(Wallboxes {
                    confirms: w.confirms,
                })
                .build()?
                .spawn()?;
            let boot = station
                .call(BootNotificationRequest::new("EMS", "Mietshaus wallbox"))
                .await
                .with_context(|| format!("{} did not register", w.id))?;
            anyhow::ensure!(
                boot.status == RegistrationStatus::Accepted,
                "{} refused",
                w.id
            );
            station.wait_ready().await?;
            stations.insert(id(w.id), station);
        }
        Ok(Self {
            central,
            stations,
            serving,
        })
    }

    /// Send `limit` as the station's maximum and say whether it confirmed it.
    async fn send(&self, asset: &AssetId, at: OffsetDateTime, limit: Power) -> bool {
        let start = DateTime::from_unix_nanos(at.unix_timestamp_nanos()).expect("a time in range");
        let schedule = ChargingSchedule::new(
            ChargingRateUnit::W,
            vec![ChargingSchedulePeriod::new(
                0,
                watts(limit).try_into().unwrap_or(i32::MAX),
            )],
        )
        .with_start_schedule(start);
        let profile = ChargingProfile::new(
            1,
            0,
            ChargingProfilePurpose::ChargePointMaxProfile,
            ChargingProfileKind::Absolute,
            schedule,
        );
        let Some(station) = self.stations.get(asset) else {
            return false;
        };
        let call = self.central.call(
            station.identity(),
            SetChargingProfileRequest::new(0, profile),
        );
        matches!(
            timeout(WallDuration::from_secs(5), call).await,
            Ok(Ok(SetChargingProfileResponse {
                status: ChargingProfileStatus::Accepted,
                ..
            }))
        )
    }

    async fn stop(self) {
        let drain = WallDuration::from_millis(250);
        for station in self.stations.into_values() {
            station.shutdown(drain).await;
        }
        self.central.shutdown(drain).await;
        self.serving.abort();
    }
}

/// The central system's side: stations register, and that is all they may ask.
struct Registrar;

impl Handler for Registrar {
    fn on_request(
        &self,
        ctx: Ctx,
        req: IncomingRequest,
    ) -> BoxFuture<'_, Result<Box<RawValue>, CallError>> {
        Box::pin(async move {
            match ctx.decode::<CsRequest>(&req)? {
                CsRequest::BootNotification(_) => ctx.reply(&BootNotificationResponse::new(
                    RegistrationStatus::Accepted,
                    DateTime::from_unix_nanos(DAY.unix_timestamp_nanos()).expect("in range"),
                    300,
                )),
                other => Err(CallError::not_supported(other.action().as_str())),
            }
        })
    }
}

/// A station's side: it takes a whole-station maximum in watts, unless it is
/// the one that never confirms.
struct Wallboxes {
    confirms: bool,
}

impl Handler for Wallboxes {
    fn on_request(
        &self,
        ctx: Ctx,
        req: IncomingRequest,
    ) -> BoxFuture<'_, Result<Box<RawValue>, CallError>> {
        Box::pin(async move {
            match ctx.decode::<CsmsRequest>(&req)? {
                CsmsRequest::SetChargingProfile(request) => {
                    let profile = &request.cs_charging_profiles;
                    let schedule = &profile.charging_schedule;
                    let takes = self.confirms
                        && request.connector_id == 0
                        && profile.charging_profile_purpose
                            == ChargingProfilePurpose::ChargePointMaxProfile
                        && schedule.charging_rate_unit == ChargingRateUnit::W
                        && schedule
                            .charging_schedule_period
                            .first()
                            .is_some_and(|p| p.limit >= Decimal::ZERO);
                    ctx.reply(&SetChargingProfileResponse::new(if takes {
                        ChargingProfileStatus::Accepted
                    } else {
                        ChargingProfileStatus::Rejected
                    }))
                }
                other => Err(CallError::not_supported(other.action().as_str())),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_that_is_not_a_power_is_absent() {
        assert_eq!(reading(f64::NAN), None);
        assert_eq!(reading(f64::INFINITY), None);
        assert_eq!(reading(-1.0), None);
        assert_eq!(reading(3.5), Some(Power::from_kw(3.5)));
    }

    #[test]
    fn priority_one_weighs_three_times_priority_three() {
        let weight = |p| (priority_value(p) / 0.30).sqrt();
        assert!((weight(1) - 3.0).abs() < 1e-9);
        assert!((weight(3) - 1.0).abs() < 1e-9);
    }
}
