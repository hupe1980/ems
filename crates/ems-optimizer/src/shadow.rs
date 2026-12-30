//! What a kilowatt-hour is worth, **per asset**, in each slot.
//!
//! The guard uses these values as weights when it shares a limited budget. A value
//! per slot would be the same for every device and rank nothing.
//!
//! The value is the dual of each asset's own **state equation**, converted into
//! euros per kilowatt-hour **delivered to that asset**, so efficiency and the
//! coefficient of performance are included. The dual of the **§ 14a ceiling**
//! prices the limit itself: what a kilowatt-hour of relief would be worth
//! (`SlotPlan::flexibility_eur_per_kwh`).
//!
//! # The second solve
//!
//! A mixed-integer program has no duals. So the integer variables are fixed at
//! their optimal values and the resulting **linear** program is solved again. That
//! pass always runs on **Clarabel**, whichever backend solved the first, so every
//! build reports the same prices. As an interior-point method it returns a central
//! dual where a degenerate program has many, not an arbitrary vertex.

use ems_core::prelude::AssetId;

use crate::model::Problem;

/// Watt-hours in a kilowatt-hour — the factor between a dual on a state
/// equation written in watt-hours and a price in euros per kilowatt-hour.
const WH_PER_KWH: f64 = 1000.0;

/// Hours in a slot.
const DT_HOURS: f64 = ems_core::prelude::SLOT_HOURS;

/// The marginal value of energy in one slot, per asset.
///
/// Every field is euros per kilowatt-hour **delivered to that asset**, so they
/// are directly comparable with each other and with a tariff. A `None` means the
/// asset is not in the problem.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Shadow {
    /// What a kilowatt-hour delivered anywhere in the house costs the plan —
    /// the dual of the energy balance.
    ///
    /// On an ordinary slot this is close to the tariff, and where a limit binds
    /// it is not: a slot in which the § 14a ceiling is the binding constraint
    /// prices energy at what the *next best* use of it was worth, which can be
    /// far above the price of importing it.
    pub site: f64,
    /// A kilowatt-hour into the stationary battery.
    pub battery: Option<f64>,
    /// A kilowatt-hour into the car.
    ///
    /// The one that moves most: it is near the import price with a whole night
    /// ahead of it, and near `Problem::unmet_charge_eur_per_kwh` when the
    /// departure is close and the plan is short.
    pub ev: Option<f64>,
    /// A kilowatt-hour of *electricity* into the hot-water tank, so the
    /// coefficient of performance is already in it.
    pub dhw: Option<f64>,
    /// A kilowatt-hour of *electricity* into the heat pump, likewise.
    pub heat_pump: Option<f64>,
    /// What one kilowatt-hour of **relief from the § 14a ceiling** would be
    /// worth to this household, €/kWh.
    ///
    /// `None` where no ceiling applies in this slot, and zero where one is in
    /// force but is not the constraint that binds.
    ///
    /// This is the household-side price a § 41e Aggregatorvertrag offer or an
    /// OpenADR bid should be built from.
    pub flexibility: Option<f64>,
}

impl Shadow {
    /// The value for a named asset, falling back to the site's own price.
    ///
    /// The fallback is what makes this safe to use as an allocation weight for
    /// an asset the planner does not model — a relay, a load with no state —
    /// rather than handing it a zero and shedding it first.
    #[must_use]
    pub fn for_asset(&self, names: &crate::solve::AssetNames, asset: &AssetId) -> f64 {
        let same = |id: &Option<AssetId>| id.as_ref().is_some_and(|i| i == asset);
        if same(&names.battery) {
            self.battery.unwrap_or(self.site)
        } else if same(&names.evse) {
            self.ev.unwrap_or(self.site)
        } else if same(&names.dhw) {
            self.dhw.unwrap_or(self.site)
        } else if same(&names.heat_pump) {
            self.heat_pump.unwrap_or(self.site)
        } else {
            self.site
        }
    }
}

/// The raw duals of one slot, before they are turned into prices.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RawDuals {
    pub balance: f64,
    pub battery: Option<f64>,
    pub ev: Option<f64>,
    pub dhw: Option<f64>,
    pub air: Option<f64>,
    pub mass: Option<f64>,
    pub steuve: Option<f64>,
}

impl RawDuals {
    /// Convert one slot's raw duals into per-asset prices.
    ///
    /// * The **balance** row is in watts, and a kilowatt-hour over a quarter
    ///   hour is four kilowatts, hence `× 1000 / Δ`.
    /// * A **store's** row is in watt-hours, hence `× 1000`, then `× η` or
    ///   `× COP` for a kilowatt-hour *bought*.
    /// * The **building's** rows are in kelvin; see `heat_pump_price`.
    ///
    /// A dual is `d(objective)/d(right-hand side)`. More load costs money, so
    /// the balance dual is positive. More stored energy or a higher ceiling
    /// saves money, so those duals are negative and are negated here.
    ///
    /// Everything is clamped at zero, because the result is an **allocation
    /// weight**.
    pub(crate) fn into_shadow(self, problem: &Problem<'_>, k: usize) -> Shadow {
        Shadow {
            site: (self.balance * WH_PER_KWH / DT_HOURS).max(0.0),
            battery: self
                .battery
                .zip(problem.battery)
                .map(|(d, b)| (-d * WH_PER_KWH * b.efficiency_charge).max(0.0)),
            ev: self
                .ev
                .zip(problem.ev)
                .map(|(d, e)| (-d * WH_PER_KWH * e.efficiency).max(0.0)),
            dhw: self
                .dhw
                .zip(problem.dhw)
                .map(|(d, t)| (-d * WH_PER_KWH * t.cop).max(0.0)),
            heat_pump: self.heat_pump_price(problem, k).map(|v| v.max(0.0)),
            flexibility: self.steuve.map(|d| (-d * WH_PER_KWH / DT_HOURS).max(0.0)),
        }
    }

    fn heat_pump_price(self, problem: &Problem<'_>, k: usize) -> Option<f64> {
        let t = problem.thermal?;
        let air = self.air?;
        let mass = self.mass.unwrap_or(0.0);
        let d = problem.thermal_step();
        // A kilowatt-hour of electricity across the slot is `1/Δ` kW; `b_heat`
        // is kelvin per kilowatt of *heat* held for the step; the coefficient of
        // performance turns the one into the other.
        let kw_per_kwh = 1.0 / DT_HOURS;
        // The coefficient of performance of **this** slot. Reading slot zero's
        // priced every hour of a winter day at the small hours' COP: a 2,7 at
        // four in the morning against a 3,6 at two in the afternoon is a third
        // of the heat pump's own marginal value, and it is the weight the guard
        // uses to decide which device keeps its power under a teatime reduction.
        let cop = t.heat_pump.cop(problem.outdoor_at(k));
        let kelvin = (air * d.b_heat[0] + mass * d.b_heat[1]) * cop * kw_per_kwh;
        Some(-kelvin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solve::AssetNames;
    use ems_core::prelude::AssetId;

    fn names() -> AssetNames {
        AssetNames {
            battery: Some(AssetId::new("battery").expect("valid")),
            evse: Some(AssetId::new("wallbox").expect("valid")),
            pv: None,
            heat_pump: Some(AssetId::new("wp").expect("valid")),
            dhw: Some(AssetId::new("tank").expect("valid")),
            shiftable: Vec::new(),
        }
    }

    #[test]
    fn an_asset_the_planner_does_not_model_falls_back_to_the_site_price() {
        let s = Shadow {
            site: 0.31,
            battery: Some(0.2),
            ..Shadow::default()
        };
        let n = names();
        assert!((s.for_asset(&n, &AssetId::new("relay").expect("valid")) - 0.31).abs() < 1e-12);
        // …and so does one the planner *names* but has no model for, which is
        // the case that matters: shedding it first because its weight was zero
        // would be a decision nobody made.
        assert!((s.for_asset(&n, &AssetId::new("wp").expect("valid")) - 0.31).abs() < 1e-12);
        assert!((s.for_asset(&n, &AssetId::new("battery").expect("valid")) - 0.2).abs() < 1e-12);
    }
}
