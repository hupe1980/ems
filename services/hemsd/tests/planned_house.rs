//! A box that plans, against a fleet on loopback.
//!
//! `managed_house.rs` proves a reading gets from a socket to the guard. This
//! proves the other half: that prices and a sky get from two HTTP services into
//! a plan the arbiter can follow.
//!
//! The fleet here is two `axum` routes serving what the real daemons serve,
//! byte for byte in shape. That is deliberate rather than lazy: what is being
//! tested is the **client and the planner**, and standing up the real daemons
//! would test their upstreams instead — which are already tested against
//! captured bodies in their own crates.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use ems_core::prelude::{Energy, Measurement, Power, Rc2, Slot, Soc};
use ems_service::Shutdown;
use hemsd::drivers::Registry;
use hemsd::runtime::planner::{Learned, Planner};
use tokio::sync::{Mutex, RwLock};

/// A clear January day, priced cheap at night and dear at teatime.
///
/// The shape is what makes the test mean something: a battery with a wear cost
/// only moves energy when the spread covers the damage, so a flat curve would
/// produce a plan that does nothing and prove nothing.
fn price_body(from: time::OffsetDateTime, slots: usize) -> String {
    let first = Slot::containing(from);
    let points: Vec<String> = (0..slots)
        .map(|i| {
            let slot = first.offset(i64::try_from(i).unwrap_or(0));
            let hour = slot.start().hour();
            let ct = match hour {
                0..=5 => "2.5",
                17..=19 => "28.0",
                _ => "12.0",
            };
            format!(
                r#"{{"slot":"{}","price_ct":"{ct}","source":"entsoe"}}"#,
                rfc3339(slot.start())
            )
        })
        .collect();
    format!(
        r#"{{"points":[{}],"coverage":1.0,"contiguous_until":"{}"}}"#,
        points.join(","),
        rfc3339(first.offset(i64::try_from(slots).unwrap_or(0)).start())
    )
}

/// A day of sky: dark until eight, a bell through the middle, dark after four.
fn sky_body(from: time::OffsetDateTime, slots: usize) -> String {
    let first = Slot::containing(from);
    let points: Vec<String> = (0..slots)
        .map(|i| {
            let slot = first.offset(i64::try_from(i).unwrap_or(0));
            let hour = f64::from(slot.start().hour());
            // A crude winter bell, peaking at noon. The planner does not need it
            // to be right — it needs it to be *there*, and to be zero at night.
            let ghi = if (8.0..16.0).contains(&hour) {
                300.0 * (1.0 - ((hour - 12.0) / 4.0).abs())
            } else {
                0.0
            };
            format!(
                r#"{{"slot":"{}","ghi_w_per_m2":{ghi},"temperature_c":3.0,"cloud_cover":0.3}}"#,
                rfc3339(slot.start())
            )
        })
        .collect();
    format!(
        r#"{{"fetched_at":"{}","published_minutes":15,"points":[{}]}}"#,
        rfc3339(from),
        points.join(",")
    )
}

fn rfc3339(at: time::OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .expect("a formattable instant")
}

/// Two routes on loopback, answering what the real daemons answer.
async fn fleet_on_loopback() -> (String, Shutdown) {
    let app = Router::new()
        .route(
            "/v1/prices",
            get(|| async move {
                let now = time::OffsetDateTime::now_utc();
                ([("content-type", "application/json")], price_body(now, 192))
            }),
        )
        .route(
            "/v1/weather/{location}",
            get(|| async move {
                let now = time::OffsetDateTime::now_utc();
                ([("content-type", "application/json")], sky_body(now, 192))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    let (signal, trigger) = Shutdown::channel();
    let stop = signal.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(stop.wait())
            .await;
    });
    // The trigger is kept alive by the returned `Shutdown`'s sender; handing the
    // caller the signal is enough to keep the server up for the test.
    std::mem::forget(trigger);
    (address, signal)
}

/// A registry whose battery reports a real state of charge.
///
/// The one measurement the planner refuses to guess: a plan built on an assumed
/// fill empties a pack it thought was full.
fn registry_with_a_battery_at(soc: f64) -> (Arc<Mutex<Registry>>, hemsd::Household) {
    let household = hemsd::Household::build(&hemsd::HouseholdConfig::default())
        .expect("the reference household");
    let mut registry = Registry::new();
    let mut battery = Reporting::new(
        household
            .battery
            .clone()
            .expect("the reference household has a battery"),
    );
    let mut m = Measurement::at(time::OffsetDateTime::now_utc());
    m.power = Some(Power::ZERO);
    m.soc = Soc::new(soc).ok();
    battery.say(m);
    registry
        .register(Box::new(battery), &household.site)
        .expect("the site has a battery");

    // …and a grid meter, because the household's own load is the meter less the
    // assets and a box with no meter has nothing to learn from.
    let mut meter = Reporting::new(household.grid_meter.clone());
    let mut m = Measurement::at(time::OffsetDateTime::now_utc());
    m.power = Some(Power::from_kw(0.6));
    meter.say(m);
    registry
        .register(Box::new(meter), &household.site)
        .expect("the site has a meter");

    (Arc::new(Mutex::new(registry)), household)
}

/// A driver that reports one measurement and never changes its mind.
#[derive(Debug)]
struct Reporting {
    asset: ems_core::prelude::AssetId,
    events: Vec<ems_drv::DriverEvent>,
}

impl Reporting {
    fn new(asset: ems_core::prelude::AssetId) -> Self {
        Self {
            asset,
            events: vec![ems_drv::DriverEvent::Link(ems_drv::LinkState::Up)],
        }
    }
    fn say(&mut self, m: Measurement) {
        self.events.push(ems_drv::DriverEvent::Measured(m));
    }
}

impl ems_drv::Driver for Reporting {
    fn asset(&self) -> &ems_core::prelude::AssetId {
        &self.asset
    }
    fn capabilities(&self) -> ems_drv::DriverCapabilities {
        ems_drv::DriverCapabilities::device()
    }
    fn on_bytes(&mut self, _: &[u8], _: time::OffsetDateTime) -> Result<(), ems_drv::DriverError> {
        Ok(())
    }
    fn on_timeout(&mut self, _: time::OffsetDateTime) {}
    fn command(
        &mut self,
        _: &ems_core::setpoint::Command,
        _: time::OffsetDateTime,
    ) -> Result<(), ems_drv::DriverError> {
        Ok(())
    }
    fn poll_event(&mut self) -> Option<ems_drv::DriverEvent> {
        if self.events.is_empty() {
            None
        } else {
            Some(self.events.remove(0))
        }
    }
    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn poll_deadline(&self) -> Option<time::OffsetDateTime> {
        None
    }
}

/// A box that has been running long enough to know its own household.
fn learned_household(land: ems_core::calendar::Bundesland) -> Learned {
    let mut learned = Learned::new(land, Rc2::house());
    // Three weeks of a flat six hundred watts. Enough support for the profile to
    // answer, and deliberately dull: what is being tested is that a *forecast*
    // reaches the planner, not that this one is good.
    let start = Slot::containing(time::OffsetDateTime::now_utc()).offset(-96 * 21);
    for i in 0..(96 * 21) {
        learned.load.observe(start.offset(i), Power::from_kw(0.6));
    }
    learned
}

#[tokio::test]
async fn a_box_with_a_fleet_plans_against_real_prices_and_a_real_sky() {
    let (fleet_url, _keep) = fleet_on_loopback().await;
    let (registry, household) = registry_with_a_battery_at(0.5);
    let land = ems_core::calendar::Bundesland::Be;

    let settings = hemsd::Settings {
        fleet: hemsd::config::FleetSettings {
            tariffd_url: Some(fleet_url.clone()),
            forecastd_url: Some(fleet_url),
            location: Some("berlin".into()),
            request_timeout_s: 5,
        },
        control: hemsd::ControlSettings {
            // One day rather than two: the whole point is a plan, and 96 slots
            // solve in a fraction of the time 192 do.
            horizon_slots: 96,
            solve_budget_s: 20.0,
            ..hemsd::ControlSettings::default()
        },
        ..hemsd::Settings::default()
    };

    let plan = Arc::new(RwLock::new(None));
    let modelled = Arc::new(RwLock::new(BTreeMap::new()));
    let learned = Arc::new(Mutex::new(learned_household(land)));
    let health = ems_service::Health::new();
    let (signal, trigger) = Shutdown::channel();

    tokio::spawn(hemsd::runtime::planner::run(
        Planner {
            tariff_changed: Arc::default(),
            household: household.clone(),
            array: ems_forecast::PvPlant::single(
                Power::from_kw(9.8),
                Power::from_kw(8.0),
                35.0,
                180.0,
            )
            .unwrap(),
            facade_azimuth_deg: 180.0,
            tariff: settings.tariff.clone(),
            control: settings.control.clone(),
            charging: None,
            household_kwh_per_year: None,
            goal: hemsd::home::Goals::default(),
            tank: hemsd::home::TankFacts::default(),
            car: hemsd::home::CarFacts::default(),
            last: hemsd::runtime::planner::LastInputs::default(),
            stagger_seed: 0,
            wear_eur_per_kwh: 0.08,
        },
        Arc::clone(&registry),
        hemsd::runtime::fleet::Fleet::new(&settings.fleet, &ems_service::HttpSettings::default())
            .expect("a client"),
        Arc::clone(&plan),
        // The price stack the plan was made against, which a running box hands
        // to the loop that writes its quarter-hour registers. Not read here.
        Arc::new(RwLock::new(None)),
        hemsd::runtime::planner::Published {
            modelled_pv: Arc::clone(&modelled),
            bands: Arc::new(RwLock::new(BTreeMap::new())),
            outdoor: Arc::new(RwLock::new(BTreeMap::new())),
            window: Arc::new(RwLock::new(BTreeMap::new())),
        },
        Arc::clone(&learned),
        // No store: what is being tested is the planning loop, and a box that
        // keeps its learning is `planner`'s own round-trip test.
        None,
        health.clone(),
        signal,
    ));

    // The first tick of a tokio interval fires immediately, so a plan is due at
    // once; a solve of 96 slots with one store is seconds at most.
    let mut published = None;
    for _ in 0..300 {
        if let Some(p) = plan.read().await.clone() {
            published = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    trigger.trigger();

    let plan = published.expect(
        "a box with prices, a sky, a load profile and a battery has everything it \
         needs to plan",
    );
    assert_eq!(plan.slots.len(), 96);

    // The battery is named and commanded, because the problem modelled it.
    let commands_battery = plan.slots.iter().any(|s| {
        s.targets
            .iter()
            .any(|t| Some(&t.asset) == household.battery.as_ref())
    });
    assert!(
        commands_battery,
        "the battery reported a state of charge, so the plan may move it"
    );

    // …and the charge point is **not**, because no car was in the problem. A
    // plan that named it would emit a target of zero with an envelope pinned at
    // zero, which the arbiter obeys — an instruction not to charge, all day,
    // from a planner that had simply not been told about the car.
    let commands_evse = plan.slots.iter().any(|s| {
        s.targets
            .iter()
            .any(|t| Some(&t.asset) == household.evse.as_ref())
    });
    assert!(
        !commands_evse,
        "an asset the problem does not model must not be named: an envelope \
         pinned at zero is an instruction, not an omission"
    );

    // The plan carries its own arithmetic, and every term of the objective is a
    // term of it.
    let cost = plan.expected_cost.expect("a plan prices itself");
    assert!(
        cost.total().is_finite(),
        "a plan that cannot say what it costs cannot be compared with anything"
    );
    assert!(
        plan.baseline_cost.is_some(),
        "…and it has to say what the same day would have cost without it"
    );

    // The corrector's own input was published for the control loop to teach
    // against. Without it the residual model would be compared with a fresh
    // clear-sky figure and would learn the weather rather than the roof.
    assert!(
        !modelled.read().await.is_empty(),
        "the modelled production has to reach the loop that teaches the corrector"
    );
}

#[tokio::test]
async fn a_battery_whose_charge_nobody_reports_is_left_out_of_the_plan() {
    // The refusal that matters most here. A store whose fill is unknown is one
    // no plan may move: a schedule built on a guessed state of charge empties a
    // pack it thought was full, and the guard would then be the only thing
    // between the household and a flat battery on the evening it wanted one.
    //
    // The box still plans — the roof, the load and the § 14a ceiling are all
    // still there — it simply does not command the battery.
    let (fleet_url, _keep) = fleet_on_loopback().await;
    let household = hemsd::Household::build(&hemsd::HouseholdConfig::default())
        .expect("the reference household");
    let mut registry = Registry::new();
    let mut meter = Reporting::new(household.grid_meter.clone());
    let mut m = Measurement::at(time::OffsetDateTime::now_utc());
    m.power = Some(Power::from_kw(0.6));
    meter.say(m);
    registry
        .register(Box::new(meter), &household.site)
        .expect("the site has a meter");
    let registry = Arc::new(Mutex::new(registry));

    let settings = hemsd::Settings {
        fleet: hemsd::config::FleetSettings {
            tariffd_url: Some(fleet_url.clone()),
            forecastd_url: Some(fleet_url),
            location: Some("berlin".into()),
            request_timeout_s: 5,
        },
        control: hemsd::ControlSettings {
            horizon_slots: 96,
            solve_budget_s: 20.0,
            ..hemsd::ControlSettings::default()
        },
        ..hemsd::Settings::default()
    };

    let plan = Arc::new(RwLock::new(None));
    let modelled = Arc::new(RwLock::new(BTreeMap::new()));
    let learned = Arc::new(Mutex::new(learned_household(
        ems_core::calendar::Bundesland::Be,
    )));
    let (signal, trigger) = Shutdown::channel();

    tokio::spawn(hemsd::runtime::planner::run(
        Planner {
            tariff_changed: Arc::default(),
            household: household.clone(),
            array: ems_forecast::PvPlant::single(
                Power::from_kw(9.8),
                Power::from_kw(8.0),
                35.0,
                180.0,
            )
            .unwrap(),
            facade_azimuth_deg: 180.0,
            tariff: settings.tariff.clone(),
            control: settings.control.clone(),
            charging: None,
            household_kwh_per_year: None,
            goal: hemsd::home::Goals::default(),
            tank: hemsd::home::TankFacts::default(),
            car: hemsd::home::CarFacts::default(),
            last: hemsd::runtime::planner::LastInputs::default(),
            stagger_seed: 0,
            wear_eur_per_kwh: 0.08,
        },
        registry,
        hemsd::runtime::fleet::Fleet::new(&settings.fleet, &ems_service::HttpSettings::default())
            .expect("a client"),
        Arc::clone(&plan),
        Arc::new(RwLock::new(None)),
        hemsd::runtime::planner::Published {
            modelled_pv: modelled,
            bands: Arc::new(RwLock::new(BTreeMap::new())),
            outdoor: Arc::new(RwLock::new(BTreeMap::new())),
            window: Arc::new(RwLock::new(BTreeMap::new())),
        },
        learned,
        None,
        ems_service::Health::new(),
        signal,
    ));

    let mut published = None;
    for _ in 0..300 {
        if let Some(p) = plan.read().await.clone() {
            published = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    trigger.trigger();

    let plan = published.expect("the box still plans without a battery it can read");
    assert!(
        !plan.slots.iter().any(|s| s
            .targets
            .iter()
            .any(|t| Some(&t.asset) == household.battery.as_ref())),
        "a store nobody can read the fill of is one no plan may move"
    );
}

#[tokio::test]
async fn a_box_installed_this_morning_plans_from_persistence() {
    // A household should get a plan on its first evening, not its second.
    //
    // Where the profile has no support, `ems-forecast` falls back to
    // persistence: "the next hours look like the last one", with a band that
    // widens the further out it reaches.
    //
    // What it must *not* do is invent one. A box that cannot read its own
    // connection point has no load to persist from, and that case is refused —
    // which is the other test in this file's `NoHistory` reason.
    let (fleet_url, _keep) = fleet_on_loopback().await;
    let (registry, household) = registry_with_a_battery_at(0.5);

    let settings = hemsd::Settings {
        fleet: hemsd::config::FleetSettings {
            tariffd_url: Some(fleet_url.clone()),
            forecastd_url: Some(fleet_url),
            location: Some("berlin".into()),
            request_timeout_s: 5,
        },
        control: hemsd::ControlSettings {
            horizon_slots: 96,
            solve_budget_s: 20.0,
            ..hemsd::ControlSettings::default()
        },
        ..hemsd::Settings::default()
    };

    let plan = Arc::new(RwLock::new(None));
    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::planner::run(
        Planner {
            tariff_changed: Arc::default(),
            household: household.clone(),
            array: ems_forecast::PvPlant::single(
                Power::from_kw(9.8),
                Power::from_kw(8.0),
                35.0,
                180.0,
            )
            .unwrap(),
            facade_azimuth_deg: 180.0,
            tariff: settings.tariff.clone(),
            control: settings.control.clone(),
            charging: None,
            household_kwh_per_year: None,
            goal: hemsd::home::Goals::default(),
            tank: hemsd::home::TankFacts::default(),
            car: hemsd::home::CarFacts::default(),
            last: hemsd::runtime::planner::LastInputs::default(),
            stagger_seed: 0,
            wear_eur_per_kwh: 0.08,
        },
        registry,
        hemsd::runtime::fleet::Fleet::new(&settings.fleet, &ems_service::HttpSettings::default())
            .expect("a client"),
        Arc::clone(&plan),
        Arc::new(RwLock::new(None)),
        hemsd::runtime::planner::Published {
            modelled_pv: Arc::new(RwLock::new(BTreeMap::new())),
            bands: Arc::new(RwLock::new(BTreeMap::new())),
            outdoor: Arc::new(RwLock::new(BTreeMap::new())),
            window: Arc::new(RwLock::new(BTreeMap::new())),
        },
        // A box that has learned nothing at all — switched on this morning.
        Arc::new(Mutex::new(Learned::new(
            ems_core::calendar::Bundesland::Be,
            Rc2::house(),
        ))),
        None,
        ems_service::Health::new(),
        signal,
    ));

    let mut published = None;
    for _ in 0..300 {
        if let Some(p) = plan.read().await.clone() {
            published = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    trigger.trigger();

    let plan = published.expect(
        "a box with a meter but no history plans from persistence rather than \
         refusing — a household gets a plan on its first evening",
    );
    assert_eq!(plan.slots.len(), 96);
    assert!(
        plan.expected_cost.is_some(),
        "and it is a real plan, priced like any other"
    );
}

#[test]
fn every_risk_policy_a_household_can_configure_reaches_the_planner() {
    // Each setting has to map to a *distinct* policy, because four names for
    // the same plan would be a configuration surface that decides nothing.
    use hemsd::config::RiskSettings;

    let now = ems_core::prelude::Slot::containing(time::OffsetDateTime::now_utc());
    let median = RiskSettings::Median.model(None, now);
    let expected = RiskSettings::Expected.model(None, now);
    let hedged = RiskSettings::Hedged.model(None, now);
    let pessimistic = RiskSettings::Pessimistic.model(None, now);

    // One future against three: the deterministic policy declares no scenario
    // variables or rows at all, which is what makes it a comparison against the
    // old planner rather than a differently-conditioned one.
    assert_eq!(median.realisations().len(), 1);
    assert_eq!(expected.realisations().len(), 3);
    assert_eq!(hedged.realisations().len(), 3);
    assert_eq!(
        pessimistic.realisations().len(),
        1,
        "a quantile plan is one future, which is the whole of what is wrong with it"
    );

    // `expected` and `hedged` differ only in the tail weight, and that is the
    // distinction: pricing three futures at all, against pricing the worst of
    // them more.
    assert_eq!(expected.tail_weight(), 0.0);
    assert!(hedged.tail_weight() > 0.0);

    // `adaptive` insures the evening on which the car has no time to spare, and
    // pays for nothing on the others.
    let car = |hours: i32| ems_optimizer::EvSession {
        energy_now: Energy::from_kwh(20.0),
        energy_target: Energy::from_kwh(40.0),
        capacity: Energy::from_kwh(60.0),
        max_charge: Power::from_kw(11.0),
        min_charge: Power::from_kw(4.14),
        efficiency: 0.9,
        arrival: None,
        departure: (0..hours * 4).fold(now, |slot, _| slot.next()),
    };
    let futures = |car: Option<&ems_optimizer::EvSession>| {
        RiskSettings::Adaptive.model(car, now).realisations().len()
    };
    assert_eq!(futures(None), 1);
    assert_eq!(
        futures(Some(&car(12))),
        1,
        "a whole night for two hours' charge"
    );
    assert_eq!(futures(Some(&car(3))), 3);

    // And the default is the median, because every figure in this workspace is
    // calibrated against it.
    assert_eq!(RiskSettings::default(), RiskSettings::Median);
    assert_eq!(
        hemsd::config::ControlSettings::default().risk,
        RiskSettings::Median
    );
}

/// One planning round with whatever registry is handed in, and the plan it made.
async fn plan_with(
    registry: Arc<Mutex<Registry>>,
    household: &hemsd::Household,
) -> Option<ems_core::prelude::Plan> {
    plan_keeping(
        registry,
        household,
        hemsd::runtime::planner::LastInputs::default(),
    )
    .await
}

/// …keeping the solve's inputs in `last`, as a running box does for quotes.
async fn plan_keeping(
    registry: Arc<Mutex<Registry>>,
    household: &hemsd::Household,
    last: hemsd::runtime::planner::LastInputs,
) -> Option<ems_core::prelude::Plan> {
    let (fleet_url, _keep) = fleet_on_loopback().await;
    let settings = hemsd::Settings {
        fleet: hemsd::config::FleetSettings {
            tariffd_url: Some(fleet_url.clone()),
            forecastd_url: Some(fleet_url),
            location: Some("berlin".into()),
            request_timeout_s: 5,
        },
        control: hemsd::ControlSettings {
            horizon_slots: 96,
            solve_budget_s: 20.0,
            ..hemsd::ControlSettings::default()
        },
        ..hemsd::Settings::default()
    };
    let plan = Arc::new(RwLock::new(None));
    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(hemsd::runtime::planner::run(
        Planner {
            tariff_changed: Arc::default(),
            household: household.clone(),
            array: ems_forecast::PvPlant::single(
                Power::from_kw(9.8),
                Power::from_kw(8.0),
                35.0,
                180.0,
            )
            .unwrap(),
            facade_azimuth_deg: 180.0,
            tariff: settings.tariff.clone(),
            control: settings.control.clone(),
            charging: None,
            household_kwh_per_year: None,
            goal: hemsd::home::Goals::default(),
            tank: hemsd::home::TankFacts::default(),
            car: hemsd::home::CarFacts::default(),
            last,
            stagger_seed: 0,
            wear_eur_per_kwh: 0.08,
        },
        registry,
        hemsd::runtime::fleet::Fleet::new(&settings.fleet, &ems_service::HttpSettings::default())
            .expect("a client"),
        Arc::clone(&plan),
        Arc::new(RwLock::new(None)),
        hemsd::runtime::planner::Published {
            modelled_pv: Arc::new(RwLock::new(BTreeMap::new())),
            bands: Arc::new(RwLock::new(BTreeMap::new())),
            outdoor: Arc::new(RwLock::new(BTreeMap::new())),
            window: Arc::new(RwLock::new(BTreeMap::new())),
        },
        Arc::new(Mutex::new(learned_household(
            ems_core::calendar::Bundesland::Be,
        ))),
        None,
        ems_service::Health::new(),
        signal,
    ));
    let mut published = None;
    for _ in 0..300 {
        if let Some(p) = plan.read().await.clone() {
            published = Some(p);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    trigger.trigger();
    published
}

/// A meter, a battery and — optionally — a heat pump reporting how warm the
/// house is.
fn registry_with_a_house_at(indoor_c: Option<f64>) -> (Arc<Mutex<Registry>>, hemsd::Household) {
    let (registry, household) = registry_with_a_battery_at(0.5);
    if let Some(indoor_c) = indoor_c {
        let id = household
            .heat_pump
            .clone()
            .expect("the reference household has a heat pump");
        let mut pump = Reporting::new(id);
        let mut m = Measurement::at(time::OffsetDateTime::now_utc());
        m.power = Some(Power::ZERO);
        m.temperature_c = Some(indoor_c);
        pump.say(m);
        registry
            .try_lock()
            .expect("nothing else holds the registry yet")
            .register(Box::new(pump), &household.site)
            .expect("the site has a heat pump");
    }
    (registry, household)
}

#[tokio::test]
async fn a_house_nobody_measures_the_temperature_of_is_not_pre_heated() {
    // The same refusal the battery makes, for the same reason. A thermal plan
    // built on a guessed indoor temperature decides when to heat from a number
    // nobody read, and it is wrong in the expensive direction on exactly the
    // cold mornings it matters. The box still plans everything else.
    let (registry, household) = registry_with_a_house_at(None);
    let plan = plan_with(registry, &household)
        .await
        .expect("a box with no room sensor still plans its roof and its battery");
    assert!(
        !plan.slots.iter().any(|s| s
            .targets
            .iter()
            .any(|t| Some(&t.asset) == household.heat_pump.as_ref())),
        "a house nobody measured is one no plan may pre-heat"
    );
}

#[tokio::test]
async fn a_measured_house_is_planned_rather_than_left_to_its_own_thermostat() {
    // The lever a thermal model exists for: without a `heat_pump` in the
    // problem, heating is the thermostat's business and the RC model, the COP
    // curve, the comfort band and the minimum-runtime rows are exercised only
    // by the simulator.
    let (registry, household) = registry_with_a_house_at(Some(21.0));
    let plan = plan_with(registry, &household)
        .await
        .expect("a box that can read its house plans it");
    let commanded: Vec<_> = plan
        .slots
        .iter()
        .flat_map(|s| s.targets.iter())
        .filter(|t| Some(&t.asset) == household.heat_pump.as_ref())
        .collect();
    assert!(
        !commanded.is_empty(),
        "the heat pump is named in the plan because the problem models it"
    );
    // A January day at 3 °C: the house loses heat, so the plan has to put some
    // back. A model that named the asset and asked it for nothing all day would
    // be a target of zero the arbiter obeys as an instruction.
    assert!(
        commanded.iter().any(|t| t.power.inflow().get() > 0.0),
        "and it is asked to run, because a house at 3 °C outside cools"
    );
}

/// A goal is priced by the plan itself: the goal already in force costs
/// nothing more, and asking for more charge by the same time costs no less.
#[tokio::test]
async fn a_goal_is_priced_by_solving_the_same_plan_with_it() {
    use hemsd::home::CarGoal;
    let (registry, household) = registry_with_a_battery_at(0.5);
    let last = hemsd::runtime::planner::LastInputs::default();
    plan_keeping(registry, &household, last.clone())
        .await
        .expect("a plan");
    let at = last
        .lock()
        .await
        .as_ref()
        .expect("the inputs are kept")
        .at();
    // A car parked with 20 of 60 kWh, the box's view of it with a full target.
    let departure = ems_core::prelude::Slot::containing(at + time::Duration::hours(14));
    let full = ems_optimizer::model::EvSession {
        energy_now: ems_core::prelude::Energy::from_kwh(20.0),
        energy_target: ems_core::prelude::Energy::from_kwh(60.0),
        capacity: ems_core::prelude::Energy::from_kwh(60.0),
        max_charge: Power::from_kw(11.0),
        min_charge: Power::from_kw(4.2),
        efficiency: 0.9,
        arrival: None,
        departure,
    };
    let car = hemsd::home::CarFacts::default();
    *car.lock().await = Some(full);
    let by_minute =
        ems_core::prelude::Slot::containing(at + time::Duration::hours(14)).local_minute_of_day();
    let seventy = CarGoal {
        price_cap_ct: None,
        target_soc: 0.7,
        by_minute,
    };
    let ninety = CarGoal {
        price_cap_ct: None,
        target_soc: 0.9,
        by_minute,
    };

    // The plan in force carries the seventy-per-cent goal.
    {
        let mut held = last.lock().await;
        let inputs = held.take().unwrap();
        *held = Some(inputs.with_car(Some(hemsd::home::session_for(&full, seventy, at))));
    }
    let same = hemsd::runtime::quote::car(&last, &car, seventy, at)
        .await
        .expect("a quote");
    assert_eq!(
        same.extra_eur,
        Some(0.0),
        "the goal in force costs nothing more"
    );

    let more = hemsd::runtime::quote::car(&last, &car, ninety, at)
        .await
        .expect("a quote");
    let extra = more.extra_eur.expect("priced");
    assert!(
        extra >= 0.0,
        "twelve more kWh by the same time cost {extra} €"
    );
    assert!(extra > 0.0, "and buying them is not free");
    let baseline = last.lock().await.as_ref().unwrap().clone();
    let expected_cost = |inputs: hemsd::runtime::planner::Inputs| {
        let cost = inputs.solve().unwrap().plan.expected_cost.unwrap();
        cost.energy_eur + cost.wear_eur + cost.stored_eur
    };
    let target = CarGoal {
        price_cap_ct: None,
        target_soc: 0.8,
        by_minute: 420,
    };
    let quote = hemsd::runtime::quote::car(&last, &car, target, at)
        .await
        .unwrap();
    let proposed = baseline
        .clone()
        .with_car(Some(hemsd::home::session_for(&full, target, at)));
    let expected_cents = ((expected_cost(proposed) - expected_cost(baseline)) * 100.0).round();
    assert_eq!(quote.extra_eur, Some(expected_cents / 100.0));
    // Fix the simulated press to the opening of the plan's current slot so
    // wall-clock test timing cannot remove an affordable quarter.
    let start = Slot::containing(at).start();
    let priced = hemsd::runtime::quote::charge_now(&last, full, seventy, start)
        .await
        .expect("a priced immediate departure");
    assert!(priced.extra_eur.is_some());
    let capped = CarGoal {
        price_cap_ct: Some(-1000),
        ..seventy
    };
    assert!(
        hemsd::runtime::quote::charge_now(&last, full, capped, start)
            .await
            .is_none()
    );
    let unchanged = hemsd::runtime::quote::car(&last, &car, seventy, at)
        .await
        .unwrap();
    assert_eq!(
        unchanged.extra_eur,
        Some(0.0),
        "preview must preserve the baseline"
    );
}

/// End-to-end UI timing on the synthetic winter load and an attached 60 kWh EV.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "release performance trial requires Chromium and uv; run just quote-trial"]
async fn browser_prices_twenty_departure_targets() {
    use hemsd::runtime::access::LocalAccess;
    use hemsd::runtime::api::{HomeSources, Local};

    let (registry, household) = registry_with_a_battery_at(0.5);
    let last = hemsd::runtime::planner::LastInputs::default();
    let plan = plan_keeping(registry, &household, last.clone())
        .await
        .expect("ready planner");
    let at = plan.created_at;
    let session = ems_optimizer::model::EvSession {
        energy_now: ems_core::prelude::Energy::from_kwh(20.0),
        energy_target: ems_core::prelude::Energy::from_kwh(60.0),
        capacity: ems_core::prelude::Energy::from_kwh(60.0),
        max_charge: Power::from_kw(11.0),
        min_charge: Power::from_kw(4.2),
        efficiency: 0.9,
        arrival: None,
        departure: Slot::containing(at + time::Duration::hours(14)),
    };
    let name = household.site.id.to_string();
    let token = uuid::Uuid::new_v4().to_string();
    let access = LocalAccess::for_testing(&name, &token);
    let local = Local::new(
        Arc::default(),
        name,
        None,
        Default::default(),
        None,
        access.clone(),
        None,
    )
    .with_home(HomeSources {
        car: Arc::new(Mutex::new(Some(session))),
        last,
        plan: Arc::new(RwLock::new(Some(plan))),
        site: Some(Arc::new(household.site)),
        ..HomeSources::default()
    });
    let app = hemsd::runtime::surfaces_over(local, None, access, false);
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let service = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtask/quote_trial.py");
    let result = std::process::Command::new("uv")
        .args(["run", "--script"])
        .arg(script)
        .arg(format!("http://{address}"))
        .env("HEMS_QUOTE_TRIAL_TOKEN", token)
        .status()
        .expect("run the UI timing fixture");
    service.abort();
    assert!(result.success());
}
