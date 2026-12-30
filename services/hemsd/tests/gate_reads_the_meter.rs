//! The gate checks a limit against the meters, never against the plan's picture
//! of the house.
//!
//! Agreement between a planner and its own checker is not assurance (arXiv
//! 2611.15363): a checker that reads the planner's state approves whatever the
//! planner got wrong. Here the plan comes from a corrupted observation — the
//! house idle, 2 kW leaving the connection point — while the meters say
//! otherwise. Every command the arbiter sends must still hold the limits.

use std::collections::BTreeMap;

use ems_core::prelude::{
    AssetId, AssetTarget, GuardRule, Horizon, Measurement, Plan, Power, Slot, SlotPlan,
};
use ems_realtime::guard::{GridLimits, SiteState};
use ems_realtime::{Arbiter, ArbiterConfig, Decision, Tick};
use hemsd::site::{Household, HouseholdConfig};
use time::OffsetDateTime;
use time::macros::datetime;

/// A house without a battery, so every watt in the balance is a device the
/// test names.
fn household() -> Household {
    let config = HouseholdConfig {
        battery: None,
        ..HouseholdConfig::default()
    };
    Household::build(&config).expect("the reference household builds")
}

/// What a planner that believed the corrupted observation asks for.
fn plan_from(now: OffsetDateTime, targets: &[(&AssetId, f64)]) -> Plan {
    let mut plan = Plan::empty(Horizon::new(now, 1), now);
    plan.slots.push(SlotPlan {
        grid: Some(Power::from_kw(-2.0)),
        slot: Slot::containing(now),
        targets: targets
            .iter()
            .map(|(id, kw)| AssetTarget::fixed((*id).clone(), Power::from_kw(*kw)))
            .collect(),
        marginal_eur_per_kwh: None,
        flexibility_eur_per_kwh: None,
    });
    plan
}

fn metered(now: OffsetDateTime, grid_kw: f64, assets: &[(&AssetId, f64)]) -> SiteState {
    SiteState {
        grid: Some(Measurement::power(now, Power::from_kw(grid_kw))),
        assets: assets
            .iter()
            .map(|(id, kw)| ((*id).clone(), Measurement::power(now, Power::from_kw(*kw))))
            .collect(),
        ..SiteState::default()
    }
}

fn decide(
    home: &Household,
    now: OffsetDateTime,
    state: &SiteState,
    limits: &GridLimits,
    plan: &Plan,
) -> Decision {
    Arbiter::new(ArbiterConfig::default()).tick(Tick {
        now,
        site: &home.site,
        state,
        limits,
        plan: Some(plan),
        overrides: &BTreeMap::new(),
        cem: &BTreeMap::new(),
        previous: &BTreeMap::new(),
        delivered: &BTreeMap::new(),
        phases: &BTreeMap::new(),
        thermal: &BTreeMap::new(),
    })
}

fn commanded(decision: &Decision, id: &AssetId) -> Power {
    decision.commanded.get(id).copied().unwrap_or(Power::ZERO)
}

#[test]
fn a_plan_that_believes_the_house_exports_little_cannot_widen_the_feed_in_cap() {
    let home = household();
    let pv = home.pv.as_ref().expect("a roof");
    let heat_pump = home.heat_pump.as_ref().expect("a heat pump");
    let evse = home.evse.as_ref().expect("a charge point");
    let now = datetime!(2026-06-21 12:07 UTC);
    // The meters: the roof at 9 kW, the household drawing 1 kW, 8 kW leaving.
    let state = metered(
        now,
        -8.0,
        &[(pv, -9.0), (&home.load, 1.0), (heat_pump, 0.0), (evse, 0.0)],
    );
    let ceiling = Power::from_kw(3.0);
    let limits = GridLimits {
        feed_in_ceiling: Some(ceiling),
        feed_in_rule: Some(GuardRule::Lpp),
        ..GridLimits::default()
    };
    // The planner saw 2 kW of export and nothing running, so it leaves the
    // roof at full output and the devices off.
    let plan = plan_from(now, &[(pv, -9.0), (heat_pump, 0.0), (evse, 0.0)]);
    let decision = decide(&home, now, &state, &limits, &plan);

    let at_connection = Power::from_kw(1.0)
        + commanded(&decision, pv)
        + commanded(&decision, heat_pump)
        + commanded(&decision, evse);
    assert!(
        at_connection.outflow() <= ceiling + Power::new(1e-6),
        "the metered house exports {} under a {ceiling} limit",
        at_connection.outflow()
    );
}

#[test]
fn a_plan_that_believes_the_devices_idle_cannot_widen_the_14a_limit() {
    let home = household();
    let pv = home.pv.as_ref().expect("a roof");
    let heat_pump = home.heat_pump.as_ref().expect("a heat pump");
    let evse = home.evse.as_ref().expect("a charge point");
    let now = datetime!(2026-01-14 18:07 UTC);
    // The meters: no sun, the heat pump at 8 kW, 9 kW drawn from the grid.
    let state = metered(
        now,
        9.0,
        &[(pv, 0.0), (&home.load, 1.0), (heat_pump, 8.0), (evse, 0.0)],
    );
    let ceiling = Power::from_kw(4.2);
    let limits = GridLimits {
        steuve_ceiling: Some(ceiling),
        steuve_since: Some(now),
        ..GridLimits::default()
    };
    // The planner believed both devices idle and wants them flat out.
    let plan = plan_from(now, &[(pv, 0.0), (heat_pump, 9.0), (evse, 11.0)]);
    let decision = decide(&home, now, &state, &limits, &plan);

    let controllable = commanded(&decision, heat_pump).max(Power::ZERO)
        + commanded(&decision, evse).max(Power::ZERO);
    assert!(
        controllable <= ceiling + Power::new(1e-6),
        "the controllable devices are told {controllable} under a {ceiling} § 14a limit"
    );
}

/// The connection meter's line is cut in the middle of a charge. A manager that
/// waits for its next reading leaves the charge point at its last current, and
/// the § 14a limit reaches nobody (evcc PR 37483).
#[test]
fn a_14a_limit_reaches_the_charge_point_while_the_connection_meter_is_silent() {
    let home = household();
    let evse = home.evse.as_ref().expect("a charge point");
    let heat_pump = home.heat_pump.as_ref().expect("a heat pump");
    let now = datetime!(2026-01-14 18:07 UTC);
    let charging = Power::from_kw(11.0);
    let ceiling = Power::from_kw(4.2);
    let limits = GridLimits {
        steuve_ceiling: Some(ceiling),
        steuve_since: Some(now),
        ..GridLimits::default()
    };
    let plan = plan_from(now, &[(evse, 11.0), (heat_pump, 0.0)]);
    let last_read = now - time::Duration::minutes(10);
    for grid in [
        None,
        // A last reading full of export must not count as room, either.
        Some(Measurement::power(last_read, Power::from_kw(-8.0))),
    ] {
        let mut state = metered(now, 0.0, &[(evse, 11.0), (heat_pump, 0.0)]);
        state.grid = grid;
        let previous = BTreeMap::from([(evse.clone(), charging)]);
        let decision = Arbiter::new(ArbiterConfig::default()).tick(Tick {
            now,
            site: &home.site,
            state: &state,
            limits: &limits,
            plan: Some(&plan),
            overrides: &BTreeMap::new(),
            cem: &BTreeMap::new(),
            previous: &previous,
            delivered: &BTreeMap::new(),
            phases: &BTreeMap::new(),
            thermal: &BTreeMap::new(),
        });
        assert!(
            decision.setpoints.iter().any(|s| s.asset == *evse),
            "the charge point is told in the same tick"
        );
        let told = commanded(&decision, evse) + commanded(&decision, heat_pump);
        assert!(told <= ceiling + Power::new(1e-6), "told {told}");
    }
}
