//! What the planner is asked to decide, and what it is allowed to trade off.

use ems_core::prelude::{
    CompressorState, CopCurve, Energy, Horizon, Power, Programme, Rc2, Slot, Soc, ThermalState,
};
use ems_forecast::Forecast;
use ems_tariff::PriceStack;

/// A battery as the planner sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BatteryModel {
    /// Usable capacity.
    pub capacity: Energy,
    /// Charge at the start of the horizon.
    pub soc_now: Soc,
    /// Maximum charging power.
    pub max_charge: Power,
    /// Maximum discharging power, as a positive magnitude.
    pub max_discharge: Power,
    /// One-way charging efficiency.
    pub efficiency_charge: f64,
    /// One-way discharging efficiency.
    pub efficiency_discharge: f64,
    /// The lowest state of charge normal operation may reach.
    pub soc_min: Soc,
    /// The highest state of charge normal operation may reach.
    pub soc_max: Soc,
    /// Held back for a power cut. The planner never plans below it, so a house
    /// that optimises hard for price still has something left when the street
    /// goes dark.
    pub reserve_soc: Soc,
    /// What one kilowatt-hour of throughput costs in battery life, €/kWh.
    ///
    /// The term most home energy managers leave out. A study of cost-only
    /// receding-horizon control found the degradation it provoked could exceed
    /// the energy savings it produced by up to an order of magnitude
    /// (arXiv:2606.16051); leaving it at zero reproduces that
    /// behaviour exactly.
    ///
    /// A reasonable value is the cell price divided by the warranted throughput:
    /// a €4 000 pack warranted for 2,4 MWh per kWh of capacity and 10 kWh of
    /// capacity gives about €0,08/kWh (charge and discharge together, so half
    /// that on each leg).
    pub degradation_eur_per_kwh: f64,
    /// Whether the battery may be charged from the grid at all.
    pub grid_charging_allowed: bool,
}

impl BatteryModel {
    /// The energy stored now.
    #[must_use]
    pub fn energy_now(&self) -> Energy {
        self.soc_now.energy_in(self.capacity)
    }

    /// The lowest energy the planner may leave in the battery.
    ///
    /// The larger of the operating floor and the backup reserve: a reserve is a
    /// promise to the household, not a preference.
    #[must_use]
    pub fn floor_energy(&self) -> Energy {
        self.soc_min
            .energy_in(self.capacity)
            .max(self.reserve_soc.energy_in(self.capacity))
    }

    /// The energies a plan may hold, W·h.
    ///
    /// A pack outside its band, below its reserve after a power cut or above a
    /// ceiling the household has just lowered, starts where it is. Held to the
    /// band from the first slot, a plan would have no solution wherever the
    /// charger cannot get there in a quarter hour, and the car, the heat pump
    /// and the tank would lose their plan with it. What is missing from the
    /// reserve is priced instead ([`Self::missing_from_reserve`]), so the plan
    /// goes back to it as fast as the charger allows.
    #[must_use]
    pub fn energy_band(&self) -> (f64, f64) {
        let now = self.soc_now.energy_in(self.capacity).get();
        (
            self.floor_energy().get().min(now),
            self.ceiling_energy().get().max(now),
        )
    }

    /// How far the pack is below what the household holds back, W·h.
    #[must_use]
    pub fn missing_from_reserve(&self) -> f64 {
        (self.floor_energy() - self.soc_now.energy_in(self.capacity))
            .get()
            .max(0.0)
    }

    /// The highest energy the planner may store.
    #[must_use]
    pub fn ceiling_energy(&self) -> Energy {
        self.soc_max.energy_in(self.capacity)
    }
}

/// A charging session the planner has to finish in time.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EvSession {
    /// Energy already in the car at the start of the horizon.
    pub energy_now: Energy,
    /// Energy the car should hold when it leaves.
    pub energy_target: Energy,
    /// Usable battery capacity.
    pub capacity: Energy,
    /// Maximum charging power on every conductor the charge point has.
    pub max_charge: Power,
    /// The least power at which charging happens at all — 6 A per phase, by
    /// IEC 61851. Below it a charge point is not charging slowly, it is idle.
    ///
    /// Enforced as a semi-continuous variable: in each slot the charge point is
    /// either off or somewhere between this and [`EvSession::max_charge`]. It is
    /// the one binary the model needs for a car, and leaving it out produces a
    /// plan that trickles 500 W into a wallbox for six hours and is surprised
    /// when the car is empty in the morning.
    pub min_charge: Power,
    // The planner uses one charging range. The runtime arbiter selects the
    // phase count from measured surplus and can switch within the slot.
    /// Charging efficiency.
    pub efficiency: f64,
    /// The first slot the car is plugged in for.
    ///
    /// `None` means it is plugged in already, which is the ordinary case: a
    /// session is created when the cable goes in. Set it for an expected
    /// arrival; without it the model would charge a car that is not there.
    #[cfg_attr(feature = "serde", serde(default))]
    pub arrival: Option<Slot>,
    /// The first slot the car is **gone**. Half-open, like
    /// [`TimedLimit::until`].
    ///
    /// The target must be met by the end of the slot **before** this one, which
    /// is [`EvSession::deadline`]. Reading this as the last charging slot would
    /// plan a quarter hour of charging with the cable out.
    pub departure: Slot,
}

impl EvSession {
    /// Whether the car is plugged in during `slot`.
    #[must_use]
    pub fn present_in(&self, slot: Slot) -> bool {
        self.arrival.is_none_or(|a| slot >= a) && slot < self.departure
    }

    /// The last slot the car can charge in — the one before it leaves.
    #[must_use]
    pub fn deadline(&self) -> Slot {
        self.departure.prev()
    }

    /// How much of the session's own capacity the promise uses up, in `[0, 1]`.
    ///
    /// The energy still owed, over the energy the charge point could deliver if
    /// it ran flat out for every quarter hour the cable is in. Zero is a car
    /// that is already full; one is a session with no slack at all.
    ///
    /// It decides whether planning against several futures is worth its longer
    /// solve on this day. The median plan cannot answer that: it expects to make
    /// its target and does not see the risk.
    #[must_use]
    pub fn tightness(&self, now: Slot) -> f64 {
        let owed = (self.energy_target - self.energy_now)
            .max(Energy::ZERO)
            .get();
        if owed <= 0.0 {
            return 0.0;
        }
        let from = self.arrival.unwrap_or(now).max(now);
        let slots = from.distance_to(self.departure).max(0) as f64;
        let deliverable = self.max_charge.get()
            * self.efficiency.clamp(0.0, 1.0)
            * slots
            * ems_core::prelude::SLOT_HOURS;
        if deliverable <= 0.0 {
            return 1.0;
        }
        (owed / deliverable).clamp(0.0, 1.0)
    }
}

/// An appliance that runs a fixed programme, placed in a window: a washing
/// machine, a dishwasher, a tumble dryer. S2 calls the pattern `PPBC`.
///
/// It is **atomic**: the whole programme runs or none of it does. The decision is
/// a single binary per feasible start, and the programme follows it exactly. A
/// freely movable load would let the planner smear the programme into a low power
/// no appliance runs at.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShiftableRun {
    /// The shape it draws once started.
    pub programme: Programme,
    /// The first slot the household will let it start in.
    ///
    /// `None` means "as soon as the horizon does" — which is what a machine
    /// loaded and switched to `Auto` is.
    #[cfg_attr(feature = "serde", serde(default))]
    pub earliest: Option<Slot>,
    /// The first slot it must already be **finished** in — half-open, like
    /// [`EvSession::departure`] and for the same reason.
    ///
    /// `None` means the end of the horizon, which for a two-day horizon is a
    /// household saying "sometime". Anybody who means "before we get up" says
    /// so here; the plan is otherwise entitled to find the cheapest two hours in
    /// forty-eight and it will.
    #[cfg_attr(feature = "serde", serde(default))]
    pub deadline: Option<Slot>,
    /// What leaving the programme unrun is worth avoiding, €.
    ///
    /// **Soft, like every other deadline in this model.** A window too tight for
    /// the programme, or a household that asked for a wash between two and three
    /// on a day with a § 14a reduction across it, must produce a plan that says
    /// "not this one" rather than no plan at all. Set it well above what the run
    /// costs in electricity and it is lexicographic in practice; set it to zero
    /// and the machine will simply never run, which is a legitimate way to say
    /// "only if it is free".
    pub unserved_eur: f64,
}

impl ShiftableRun {
    /// A run of `programme` that must be finished before `deadline`.
    #[must_use]
    pub fn before(programme: Programme, deadline: Slot) -> Self {
        Self {
            programme,
            earliest: None,
            deadline: Some(deadline),
            unserved_eur: 2.0,
        }
    }

    /// Not before `earliest`.
    #[must_use]
    pub fn not_before(mut self, earliest: Slot) -> Self {
        self.earliest = Some(earliest);
        self
    }

    /// What leaving it unrun is worth avoiding.
    #[must_use]
    pub fn worth(mut self, eur: f64) -> Self {
        self.unserved_eur = eur;
        self
    }

    /// Whether a run started in slot index `k` of `horizon` fits the window.
    ///
    /// Three conditions, and the third is the one an implementation forgets: the
    /// programme has to finish **inside the horizon**, or the plan commits to
    /// slots it cannot see and reports an energy it never accounted for.
    #[must_use]
    pub fn can_start_at(&self, horizon: Horizon, k: usize) -> bool {
        let len = self.programme.slots();
        if len == 0 || k + len > horizon.len {
            return false;
        }
        let Some(start) = horizon.get(k) else {
            return false;
        };
        if self.earliest.is_some_and(|e| start < e) {
            return false;
        }
        // The last slot the programme occupies is `k + len − 1`; it must end
        // before the deadline slot begins.
        self.deadline
            .is_none_or(|d| horizon.get(k + len - 1).is_some_and(|last| last < d))
    }
}

/// A heat pump, as the planner sees it.
///
/// The coefficient of performance comes from [`CopCurve`]: linear in the
/// *forecast* outdoor temperature, so it is a constant per slot and the model
/// stays a linear program.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HeatPumpModel {
    /// Electrical power at full output.
    pub max_electrical: Power,
    /// The lowest electrical power at which the unit runs at all.
    ///
    /// It binds only where [`HeatPumpModel::modulating`] is `false`: there the
    /// binary says the unit is on for the whole slot, and
    /// [`HeatPumpModel::min_on_slots`] limits the cycling.
    ///
    /// A modulating unit can still deliver a *quarter-hour average* below its
    /// floor by running for part of the slot, so a floor on the average would
    /// forbid a plan the hardware can carry out. The extra compressor starts
    /// this costs are not priced.
    pub min_electrical: Power,
    /// Whether the unit modulates.
    ///
    /// A modulating unit is a linear program — fast, and exactly right, because
    /// the quantity the model decides is a quarter-hour average and a
    /// modulating unit can deliver any average up to its rating. An on/off unit
    /// needs a binary per slot plus minimum-runtime constraints, which is a
    /// genuine mixed-integer problem and markedly slower on the pure-Rust
    /// solver. Most heat pumps sold in Germany today modulate.
    ///
    /// It also decides whether [`HeatPumpModel::min_electrical`] binds anything;
    /// see the note there.
    pub modulating: bool,
    /// How the coefficient of performance moves with the weather.
    #[cfg_attr(feature = "serde", serde(default))]
    pub cop: CopCurve,
    /// Electrical power the unit can draw **cooling**, where it is reversible.
    ///
    /// [`Power::ZERO`] is a heating-only unit and costs the model nothing: the
    /// cooling variable is then bounded at zero and the solver drops it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub max_cooling: Power,
    /// How the *cooling* efficiency moves with the weather — the other way.
    ///
    /// See [`CopCurve::air_source_cooling`]. Kept as a second curve rather than a
    /// sign convention on the first because the two genuinely differ: a heat
    /// pump heats better when it is warm and cools worse, and one curve serving
    /// both would be right at one end and wrong at the other.
    #[cfg_attr(feature = "serde", serde(default = "CopCurve::air_source_cooling"))]
    pub eer: CopCurve,
    /// The fewest consecutive slots the unit must stay on once started.
    /// Ignored when `modulating`.
    pub min_on_slots: usize,
    /// The fewest consecutive slots it must stay off once stopped.
    pub min_off_slots: usize,
    /// What the compressor is doing as the horizon opens.
    ///
    /// Ignored when `modulating`, and the whole of what makes
    /// [`HeatPumpModel::min_on_slots`] mean anything on a **receding** horizon.
    /// See [`CompressorState`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub compressor: CompressorState,
}

impl HeatPumpModel {
    /// A modulating air-source unit of `max_electrical`.
    #[must_use]
    pub fn modulating(max_electrical: Power) -> Self {
        Self {
            max_electrical,
            min_electrical: max_electrical * 0.3,
            modulating: true,
            cop: CopCurve::air_source(),
            // Heating only unless a household says otherwise. Most of the
            // *installed* German base is, even though most of what is being
            // fitted now is not.
            max_cooling: Power::ZERO,
            eer: CopCurve::air_source_cooling(),
            min_on_slots: 2,
            min_off_slots: 2,
            compressor: CompressorState::settled(false),
        }
    }

    /// An on/off air-source unit of `max_electrical`, idle.
    ///
    /// The binary commits the **slot**. [`HeatPumpModel::min_electrical`] is the
    /// lowest average the unit can hold across one by short-cycling inside it,
    /// so it is a third of the rating. Pinning the floor to the rating makes the
    /// problem too slow to solve.
    #[must_use]
    pub fn on_off(max_electrical: Power) -> Self {
        Self {
            modulating: false,
            ..Self::modulating(max_electrical)
        }
    }

    /// The same unit, with the compressor in the state `compressor` describes.
    #[must_use]
    pub const fn with_compressor(mut self, compressor: CompressorState) -> Self {
        self.compressor = compressor;
        self
    }

    /// The coefficient of performance at an outdoor temperature.
    #[must_use]
    pub fn cop(&self, outdoor_c: f64) -> f64 {
        self.cop.at(outdoor_c)
    }

    /// The **cooling** efficiency ratio at an outdoor temperature.
    #[must_use]
    pub fn eer(&self, outdoor_c: f64) -> f64 {
        self.eer.at(outdoor_c)
    }

    /// Whether this unit can cool.
    #[must_use]
    pub fn is_reversible(&self) -> bool {
        self.max_cooling > Power::ZERO
    }

    /// The same unit, able to cool at `power`.
    #[must_use]
    pub const fn reversible(mut self, power: Power) -> Self {
        self.max_cooling = power;
        self
    }

    /// How many slots at the start of the horizon the compressor's own history
    /// has already decided, and what it decided.
    ///
    /// `None` for a modulating unit and for one that has been in its current
    /// state long enough to be free.
    #[must_use]
    pub fn committed(&self) -> Option<(bool, usize)> {
        if self.modulating {
            return None;
        }
        let required = if self.compressor.running {
            self.min_on_slots
        } else {
            self.min_off_slots
        };
        let left = required.saturating_sub(self.compressor.slots_in_state);
        (left > 0).then_some((self.compressor.running, left))
    }
}

/// What a plan committed its discrete decisions to, ready to start the next one.
///
/// Consecutive plans differ by one slot of new information, so the previous plan,
/// shifted forward by the elapsed slots, is a good incumbent for branch and bound.
/// Only the **discrete** decisions are carried: a simplex recovers the continuous
/// ones cheaply once the integers are decided.
///
/// It is a *hint*. The solver checks it and discards it if it is infeasible, so a
/// stale commitment relaxes no constraint and changes no objective.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Commitment {
    /// Whether an on/off heat pump was running, one entry per slot.
    pub hp_on: Vec<f64>,
}

impl Commitment {
    /// The same commitment read `by` slots later — what the next plan inherits.
    ///
    /// The decisions that have already happened drop off the front and the tail
    /// is padded with zeros, which is the honest answer for slots the previous
    /// horizon never reached: "no reason to think anything runs here", not a
    /// guess. A solver improves on a zero tail in the first few nodes; it would
    /// have to *undo* an invented one.
    #[must_use]
    pub fn shifted(&self, by: usize) -> Self {
        fn slide(v: &[f64], by: usize) -> Vec<f64> {
            let mut out: Vec<f64> = v.iter().skip(by).copied().collect();
            out.resize(v.len(), 0.0);
            out
        }
        Self {
            hp_on: slide(&self.hp_on, by),
        }
    }

    /// Whether there is anything here to start from.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hp_on.is_empty()
    }

    /// The hint for one slot of a vector, if this commitment reaches that far.
    pub(crate) fn hint(values: &[f64], k: usize) -> Option<f64> {
        values.get(k).copied().filter(|v| v.is_finite())
    }
}

/// The building the heat pump is heating, and the comfort it owes.
///
/// The physics lives in [`Rc2`] (`ems-core`), discretised exactly, and is
/// shared with the rule-based baseline and with the simulator that answers the
/// plan — so the three can never disagree about the house for numerical
/// reasons. What this type adds is the part that is a *preference* rather than a
/// physical fact: where the comfort band sits and what leaving it is worth.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ThermalModel {
    /// Where the two masses are now.
    pub state: ThermalState,
    /// The building.
    pub building: Rc2,
    /// The bottom of the comfort band, °C.
    pub comfort_min_c: f64,
    /// The top of the comfort band, °C.
    pub comfort_max_c: f64,
    /// What a kelvin-hour outside the comfort band is worth avoiding, €.
    ///
    /// This is the price of the trade the whole heating plan turns on. Set it
    /// too low and the house is cold whenever electricity is dear; too high and
    /// the heat pump ignores the price entirely. A euro or two per kelvin-hour
    /// puts a degree of discomfort on a par with a few kilowatt-hours.
    pub discomfort_eur_per_kelvin_hour: f64,
    /// The unit doing the heating.
    pub heat_pump: HeatPumpModel,
}

impl ThermalModel {
    /// A well-insulated single-family house at `indoor_c`.
    #[must_use]
    pub fn house(indoor_c: f64, heat_pump: HeatPumpModel) -> Self {
        Self {
            state: ThermalState::uniform(indoor_c),
            building: Rc2::house(),
            comfort_min_c: 20.0,
            comfort_max_c: 23.0,
            discomfort_eur_per_kelvin_hour: 1.5,
            heat_pump,
        }
    }
}

/// A hot-water tank, as the planner sees it.
///
/// A linear store, and deliberately not a second [`Rc2`]. What a household cares
/// about is whether there is hot water, not the temperature profile inside the
/// cylinder — and the S2 standard's own view of a tank is the same one: a fill
/// level, a fill rate and a leakage (`FRBC`). Modelling it as heat above the
/// lowest acceptable temperature gives exactly that, stays linear, and maps onto
/// `ems-flex` without translation.
///
/// The temperature view is a presentation detail; [`ems_core::asset::DhwTank`]
/// converts back.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DhwModel {
    /// Heat the tank holds between its lowest acceptable and its highest safe
    /// temperature.
    pub capacity: Energy,
    /// Heat stored now, above the lowest acceptable temperature.
    pub stored_now: Energy,
    /// Electrical power of the heater.
    pub heater: Power,
    /// Thermal kilowatt-hours per electrical kilowatt-hour — one for an
    /// immersion heater, around three for a hot-water heat pump.
    pub cop: f64,
    /// Standing loss.
    pub standing_loss: Power,
    /// Where this household's **own thermostat** holds the tank, in the same
    /// kilowatt-hours of heat above the lowest acceptable temperature as
    /// [`DhwModel::capacity`].
    ///
    /// Read by the **baseline** only: an unmanaged tank sits at its set point
    /// all day. It comes from the installation (`DhwTank::t_set_c`), because a
    /// baseline with hotter water than the household asks for would credit the
    /// difference to the manager.
    pub thermostat_set: Energy,
    /// What a kilowatt-hour of hot water the household asked for and did not get
    /// is worth avoiding, €/kWh.
    ///
    /// A cold shower is not infinitely expensive and must not be modelled as
    /// though it were: a hard constraint on the draw makes an ordinary morning
    /// infeasible whenever the tank started the day cold, and an infeasible
    /// solve is a *worse* answer than a plan that says how much it fell short.
    /// The same argument as the charging deadline, for the same reason.
    pub shortfall_eur_per_kwh: f64,
}

/// A household's hot-water goal, in the tank's own terms.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DhwTarget {
    /// Heat the tank should hold, above its lowest acceptable temperature.
    pub stored: Energy,
    /// The slot it should hold it at the start of.
    pub by: Slot,
}

impl DhwModel {
    /// A three-hundred-litre tank on a hot-water heat pump, half charged.
    ///
    /// A convenience for callers that have no [`ems_core::asset::DhwTank`] to
    /// read — which in this workspace means the optimiser's own tests. A caller
    /// that *has* one owes [`DhwModel::thermostat_set`] the tank's real set
    /// point: `tank.stored_heat(tank.t_set_c)`, which is the same arithmetic the
    /// fill level is read with, so the two cannot disagree about what a degree
    /// is worth.
    #[must_use]
    pub fn tank(capacity: Energy, heater: Power) -> Self {
        Self {
            capacity,
            stored_now: capacity * 0.5,
            heater,
            cop: 3.0,
            standing_loss: Power::new(45.0),
            // Deliberately *not* the reference household's two thirds: a
            // stand-in that happened to equal the real value is one no test
            // could tell apart from a configuration that had been read.
            thermostat_set: capacity * 0.85,
            shortfall_eur_per_kwh: 3.0,
        }
    }
}

/// What the plan should be good at, priced so the terms can be added up.
///
/// Every preference is **what the household is willing to pay to avoid one unit
/// of it**, so the objective stays in euros alongside battery wear, curtailment
/// and discomfort. Zero switches a concern off; a high weight makes it dominate.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Objective {
    /// What a kilogram of carbon dioxide is worth avoiding, €/kg.
    ///
    /// Zero ignores the carbon intensity of the grid. The German CO₂ price for
    /// heating and transport fuels is the obvious anchor; 55 €/t is 0,055.
    #[cfg_attr(feature = "serde", serde(default))]
    pub co2_eur_per_kg: f64,
    /// What a kilowatt-hour taken from the grid is worth avoiding *beyond* what
    /// it costs, €/kWh.
    ///
    /// The self-sufficiency dial. Zero leaves the plan purely economic; a value
    /// near the price spread makes it prefer its own roof even when importing
    /// would be marginally cheaper — which is what people who bought a battery
    /// for independence actually want, and it is honest about what it costs
    /// them.
    #[cfg_attr(feature = "serde", serde(default))]
    pub autarky_eur_per_kwh: f64,
    /// Weight of the per-home rank added to the import price, €/kWh; zero is off.
    ///
    /// Homes on one dynamic tariff otherwise all start in the same cheapest
    /// quarter hour and overload their feeder together (arXiv:2610.05916).
    /// The rank ([`Objective::stagger_rank`]) orders near-equal quarter hours
    /// differently in each home. A plan pays at most this much per imported
    /// kWh, and the report leaves it out. The § 14a ceiling and the § 9 cap
    /// stay constraints, so no rank buys past them.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stagger_eur_per_kwh: f64,
    /// The household's own key for [`Objective::stagger_eur_per_kwh`].
    ///
    /// Stable across re-plans, different between households.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stagger_seed: u64,
}

impl Objective {
    /// The plain economic objective: cheapest, wear included, nothing else.
    #[must_use]
    pub fn cost() -> Self {
        Self::default()
    }

    /// Cost plus a price on carbon.
    #[must_use]
    pub fn with_carbon_price(mut self, eur_per_kg: f64) -> Self {
        self.co2_eur_per_kg = eur_per_kg;
        self
    }

    /// Cost plus a premium on every imported kilowatt-hour.
    #[must_use]
    pub fn with_autarky_premium(mut self, eur_per_kwh: f64) -> Self {
        self.autarky_eur_per_kwh = eur_per_kwh;
        self
    }

    /// Spread this household's starts across quarter hours within
    /// `eur_per_kwh` of each other, ranked by `seed`.
    #[must_use]
    pub fn with_stagger(mut self, eur_per_kwh: f64, seed: u64) -> Self {
        self.stagger_eur_per_kwh = eur_per_kwh;
        self.stagger_seed = seed;
        self
    }

    /// This household's rank of `slot` in `[0, 1)`: a pure function of the
    /// seed and the slot's UTC start, so every re-plan agrees with the last.
    #[must_use]
    pub fn stagger_rank(&self, slot: ems_core::prelude::Slot) -> f64 {
        let epoch = ems_core::prelude::Slot::containing(time::OffsetDateTime::UNIX_EPOCH);
        // SplitMix64's finaliser: consecutive slots and similar seeds land far
        // apart, which a plain sum or xor would not.
        let mut z = self.stagger_seed.wrapping_add(
            epoch
                .distance_to(slot)
                .cast_unsigned()
                .wrapping_mul(0x9E37_79B9_7F4A_7C15),
        );
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        // The top 53 bits are exactly what an f64 mantissa holds.
        #[allow(clippy::cast_precision_loss)]
        let rank = (z >> 11) as f64 / (1_u64 << 53) as f64;
        rank
    }
}

/// A ceiling that applies over part of the horizon.
///
/// A § 14a reduction has a **duration**: `[LPC-909]` lets the Energy Guard send
/// one with the limit. A flat limit would constrain the car at three in the
/// morning under a ceiling that lapsed the evening before.
///
/// The window also carries an *anticipated* reduction. Its source is the
/// household's own `[A1 7.2]` evidence, **not** `[A1 8.4]`: that publication is a
/// monthly aggregate per Netzbereich, `Eingriffsdauer [h im Kalendermonat]` and
/// `Eingriffsintensität [%]`, with no timestamps.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimedLimit {
    /// The ceiling, as a positive magnitude.
    pub ceiling: Power,
    /// The first slot it applies in. `None` means "from the start of the
    /// horizon" — which is what a limit already in force is.
    #[cfg_attr(feature = "serde", serde(default))]
    pub from: Option<Slot>,
    /// The first slot it no longer applies in. `None` means "until further
    /// notice", which is what § 9 EEG is and what a § 14a limit sent without a
    /// duration has to be treated as.
    #[cfg_attr(feature = "serde", serde(default))]
    pub until: Option<Slot>,
}

impl TimedLimit {
    /// A ceiling that applies to the whole horizon.
    #[must_use]
    pub const fn always(ceiling: Power) -> Self {
        Self {
            ceiling,
            from: None,
            until: None,
        }
    }

    /// A ceiling in force now that lapses before `until`.
    #[must_use]
    pub const fn until(ceiling: Power, until: Slot) -> Self {
        Self {
            ceiling,
            from: None,
            until: Some(until),
        }
    }

    /// A ceiling expected between two slots — an anticipated reduction.
    #[must_use]
    pub const fn between(ceiling: Power, from: Slot, until: Slot) -> Self {
        Self {
            ceiling,
            from: Some(from),
            until: Some(until),
        }
    }

    /// Whether this limit binds in `slot`.
    #[must_use]
    pub fn applies_in(&self, slot: Slot) -> bool {
        self.from.is_none_or(|f| slot >= f) && self.until.is_none_or(|u| slot < u)
    }
}

/// The limits the plan must respect, from `ems-grid`.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlanningLimits {
    /// Ceilings on the netzwirksamer Leistungsbezug of the controllable devices,
    /// each with the window it applies in. Where several overlap the tightest
    /// wins, which is the only reading that respects all of them.
    #[cfg_attr(feature = "serde", serde(default))]
    pub steuve: Vec<TimedLimit>,
    /// Ceilings on feed-in, as positive magnitudes — § 9 EEG (which does not
    /// lapse) or an LPP session (which does).
    #[cfg_attr(feature = "serde", serde(default))]
    pub feed_in: Vec<TimedLimit>,
    /// The largest import the connection allows. A fuse has no schedule.
    #[cfg_attr(feature = "serde", serde(default))]
    pub import_ceiling: Option<Power>,
    /// The ceiling **one** controllable device faces while a `steuve` limit is
    /// in force, under direct control `[A1 4.4.a]`.
    ///
    /// It binds the **baseline**, not the plan, which is addressed as an energy
    /// management system `[A1 4.4.b]` and gets one number for everything behind
    /// it. Without a manager the Steuerbox turns each device down on its own,
    /// not below the minimum of `[A1 4.5.1]`.
    ///
    /// `None` leaves the baseline unlimited, which is right only where no § 14a
    /// limit applies. `ems-grid` owns the number (`para14a::MINDESTLEISTUNG`).
    #[cfg_attr(feature = "serde", serde(default))]
    pub direct_control_ceiling: Option<Power>,
    /// Which of the planner's own devices a § 14a ceiling actually binds.
    ///
    /// See [`SteuVeDevices`]. Every one of them by default, which is the
    /// conservative answer.
    #[cfg_attr(feature = "serde", serde(default))]
    pub steuve_devices: SteuVeDevices,
}

/// Which of the planner's devices are **steuerbare Verbrauchseinrichtungen**.
///
/// A § 14a ceiling binds the netzwirksamer Leistungsbezug *of the controllable
/// devices*, and a device is one only if it passes the 4,2 kW of `[A1 2.4.1]` —
/// individually for a charge point and a battery, summed per Fallgruppe and
/// operator for heat pumps. `ems_grid::classify_at` answers that from the site's
/// nameplates and commissioning dates.
///
/// It matters only in slots without a surplus. With one, a device that *spends*
/// the surplus and a device the ceiling *binds* enter the row the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SteuVeDevices {
    /// The stationary battery while it is charging, `[A1 2.4.1.d]`.
    pub battery: bool,
    /// The charge point, `[A1 2.4.1.a]`.
    pub ev: bool,
    /// The heat pump and its heating rod, `[A1 2.4.1.b]`.
    pub heat_pump: bool,
}

impl Default for SteuVeDevices {
    fn default() -> Self {
        Self::all()
    }
}

impl SteuVeDevices {
    /// Every device under the ceiling — the conservative answer, and the one to
    /// keep where the site is not known.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            battery: true,
            ev: true,
            heat_pump: true,
        }
    }

    /// None of them: no § 14a device behind this connection at all.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            battery: false,
            ev: false,
            heat_pump: false,
        }
    }
}

impl PlanningLimits {
    /// Add a § 14a ceiling.
    #[must_use]
    pub fn with_steuve(mut self, limit: TimedLimit) -> Self {
        self.steuve.push(limit);
        self
    }

    /// Add a ceiling on feed-in.
    #[must_use]
    pub fn with_feed_in(mut self, limit: TimedLimit) -> Self {
        self.feed_in.push(limit);
        self
    }

    /// Set the connection's import ceiling.
    #[must_use]
    pub const fn with_import_ceiling(mut self, ceiling: Power) -> Self {
        self.import_ceiling = Some(ceiling);
        self
    }

    /// Set the per-device ceiling the baseline household faces under direct
    /// control `[A1 4.4.a]`.
    #[must_use]
    pub const fn with_direct_control_ceiling(mut self, ceiling: Power) -> Self {
        self.direct_control_ceiling = Some(ceiling);
        self
    }

    /// Say which of the planner's devices the ceiling binds.
    #[must_use]
    pub const fn with_steuve_devices(mut self, devices: SteuVeDevices) -> Self {
        self.steuve_devices = devices;
        self
    }

    /// The tightest § 14a ceiling binding in `slot`, if any.
    #[must_use]
    pub fn steuve_at(&self, slot: Slot) -> Option<Power> {
        tightest(&self.steuve, slot)
    }

    /// The tightest feed-in ceiling binding in `slot`, if any.
    #[must_use]
    pub fn feed_in_at(&self, slot: Slot) -> Option<Power> {
        tightest(&self.feed_in, slot)
    }
}

fn tightest(limits: &[TimedLimit], slot: Slot) -> Option<Power> {
    limits
        .iter()
        .filter(|l| l.applies_in(slot))
        .map(|l| l.ceiling)
        .reduce(Power::min)
}

/// Everything the planner needs.
#[derive(Debug, Clone)]
pub struct Problem<'a> {
    /// The slots to plan over.
    pub horizon: Horizon,
    /// What energy costs and earns in each of them.
    pub prices: &'a PriceStack,
    /// Expected production, as positive magnitudes in watts.
    pub pv: &'a Forecast,
    /// Expected uncontrollable household load, watts.
    pub load: &'a Forecast,
    /// The stationary battery, if there is one.
    pub battery: Option<BatteryModel>,
    /// The car, if one is plugged in.
    pub ev: Option<EvSession>,
    /// Highest known all-in import price at which the car may charge, ct/kWh.
    pub ev_price_cap_ct: Option<i32>,
    /// Fixed slot-average draws for a preview of charging immediately at full power.
    pub ev_draw: &'a [Power],
    /// The building and its heat pump, if there is one to plan for.
    pub thermal: Option<ThermalModel>,
    /// The hot-water tank, if there is one.
    pub dhw: Option<DhwModel>,
    /// Heat the household asked the tank to hold by a time, if it asked.
    pub dhw_target: Option<DhwTarget>,
    /// Appliances waiting to run a programme, in the order
    /// [`crate::solve::AssetNames::shiftable`] names them.
    ///
    /// Empty on most solves. Each one is a handful of binaries, and they are the
    /// cheapest flexibility a household owns after the tank: nothing is stored,
    /// nothing degrades, and the only cost of moving one is that somebody has to
    /// unload it later.
    pub shiftable: Vec<ShiftableRun>,
    /// Hot water drawn in each slot, in watt-hours of heat.
    ///
    /// A forecast like any other — the morning shower and the evening washing-up
    /// are the most predictable events in a household's day. A short slice is
    /// read as "no draw after this", which is the reading that stops a missing
    /// forecast from inventing demand.
    pub dhw_draw: &'a [f64],
    /// How much of the community's generation this member may be allocated in
    /// each slot, in watts — the § 42c share.
    ///
    /// A **forecast** of the community's generation times this member's
    /// Aufteilungsschlüssel (§ 42c Abs. 3 Nr. 2); `ems_grid::sharing` settles it
    /// after the fact. A short slice means nothing to share after its end.
    ///
    /// The allocation is capped at what the member draws from the grid, so it
    /// discounts **grid import** only. Its price is
    /// [`ems_tariff::SlotPrice::shared_import_ct`].
    pub community_share: &'a [f64],
    /// Outdoor temperature in each slot, °C.
    ///
    /// Drives the heat loss and the coefficient of performance. A short slice is
    /// extended with its last value rather than refused: a forecast that runs
    /// out is a reason to plan less well, not to stop planning.
    pub outdoor_c: &'a [f64],
    /// Irradiance on the building's glazing in each slot, W/m².
    ///
    /// Vertical, at the façade's azimuth — see
    /// [`ems_core::thermal::Rc2::solar_aperture_m2`]. Read through
    /// [`Problem::free_heat_at`], which is where it becomes kilowatts.
    ///
    /// Empty is allowed and means no solar term. It is **not** extended with its
    /// last value the way [`Problem::outdoor_c`] is: a temperature persists and
    /// an afternoon's sunshine does not.
    pub window_w_per_m2: &'a [f64],
    /// The grid's limits.
    pub limits: PlanningLimits,
    /// What the plan is willing to pay to avoid things other than money.
    pub objective: Objective,
    /// What failing to deliver a kilowatt-hour the car was promised is worth
    /// avoiding, €/kWh.
    ///
    /// The deadline is soft, because a **hard** one returns no plan at all when
    /// the target cannot be met.
    ///
    /// The default is far above any electricity price, so the plan gives up
    /// charge only when it cannot be delivered. A lower value makes the target a
    /// preference; zero makes it no target.
    pub unmet_charge_eur_per_kwh: f64,
    /// What curtailing a kilowatt-hour of production is worth avoiding, €/kWh.
    ///
    /// Not zero even when feed-in earns nothing: throwing away energy that could
    /// have heated water is a real loss, and a plan that is indifferent to it
    /// will curtail whenever that is a rounding error cheaper.
    pub curtailment_penalty_eur_per_kwh: f64,
    /// How the plan is asked to treat the fact that the forecast is wrong.
    ///
    /// [`Risk::deterministic`] by default — one future, the median of both
    /// forecasts. Three futures gain a few cents a day where a service is at risk
    /// and lose more where none is (`hemsd risk`), for a multiple of the solve.
    /// See [`Risk`].
    pub risk: Risk,
    /// What a kilowatt-hour still in the battery at the end of the horizon is
    /// worth, as a multiple of the mean import price over the horizon.
    ///
    /// Without it the plan empties the battery into the last few slots, because
    /// stored energy has no value after the horizon ends.
    ///
    /// `1.0` values the remaining charge at what it would cost to buy back.
    /// Below 1 makes the plan slightly keener to sell, above 1 keener to hold.
    pub terminal_value_factor: f64,
    /// How close to optimal is close enough, as a fraction of the objective.
    ///
    /// The model has binaries — a charge point below 6 A is idle, an on/off heat
    /// pump is on or off — so proving optimality can cost far more time than the
    /// last fraction of a percent is worth. A household plan is re-made every
    /// quarter of an hour against forecasts that are wrong by more than this;
    /// spending a minute to close a 0,2 % gap is spending it on nothing.
    ///
    /// Honoured by the HiGHS backend. `microlp` has no equivalent knob and
    /// always solves to optimality.
    pub mip_gap: f64,
    /// Whether to compute the per-asset shadow prices ([`crate::shadow`]).
    ///
    /// On by default, because the guard's allocation weights are the reason they
    /// exist and a plan without them hands every device the same one. It costs a
    /// second solve of the same model with the binaries pinned — a pure linear
    /// program, so on the reference days it is roughly a third of the first
    /// solve — and it is worth turning off only for a caller that computes flows
    /// and commands nothing.
    pub shadow_prices: bool,
    /// The previous plan's discrete decisions, shifted onto this horizon.
    ///
    /// A **hint**, never a constraint: the solver checks it, uses it as an
    /// incumbent if it is feasible, and discards it if it is not. See
    /// [`Commitment`] for why a receding-horizon controller should always have
    /// one, and [`Problem::with_warm_start`] for how it is set.
    ///
    /// Honoured by the HiGHS and `microlp` backends. The dual pass runs on
    /// Clarabel with the binaries already pinned, so it neither needs nor reads
    /// one.
    pub warm_start: Option<&'a Commitment>,
    /// The longest the solver may take, in seconds. Zero or infinite means no
    /// limit.
    ///
    /// When it runs out the best plan found so far is used, because the arbiter
    /// falls back to self-consumption while it waits.
    ///
    /// A **wall-clock** budget makes the answer depend on how busy the machine
    /// was. Anything that has to be reproducible, such as a replay or a
    /// regression suite, sets it to zero. [`Problem::mip_gap`] does not depend
    /// on the clock.
    pub solve_budget_s: f64,
    /// How finely the compressor's on/off decision is made across the horizon.
    ///
    /// Only reads for a **non-modulating** heat pump; a modulating one has no
    /// binary to coarsen. See [`CommitmentHorizon`].
    pub commitment_horizon: CommitmentHorizon,
}

/// How far ahead a compressor is committed slot by slot, and how coarsely after
/// that.
///
/// A single-speed heat pump needs one binary per slot, which makes a long horizon
/// slow to solve. So its on/off decision is made slot by slot over
/// [`CommitmentHorizon::fine_slots`] and per block of
/// [`CommitmentHorizon::block_slots`] after that. The **continuous** power stays
/// per slot throughout.
///
/// Only the head of a plan is executed before the next re-plan; the tail prices
/// the consequences, and does not need quarter-hour starts for that.
///
/// Blocking only *removes* schedules from the feasible set, so no constraint can
/// be escaped by it. The cost is optimality in the tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CommitmentHorizon {
    /// How many slots at the head of the horizon are decided one by one.
    ///
    /// Must cover everything the head has to be able to say: the slots the
    /// compressor's own history has already committed, and enough of the
    /// afternoon for a minimum runtime to be scheduled rather than inherited.
    /// [`CommitmentHorizon::fine_for`] raises it where a unit's own minimum
    /// needs more.
    pub fine_slots: usize,
    /// How many slots share one decision after that. `1` is no blocking at all:
    /// every slot is its own decision, which is [`CommitmentHorizon::fine`].
    pub block_slots: usize,
}

impl Default for CommitmentHorizon {
    /// Two hours slot by slot, then one decision per hour.
    ///
    /// Eight fine slots is longer than any household compressor's minimum
    /// runtime and longer than the twenty minutes a plan survives
    /// (`ArbiterConfig::max_plan_age`), so every slot that will actually be
    /// executed under this plan is a fine one. Four-slot blocks are the hour the
    /// day-ahead auction is still quoted in, and they are at least as long as
    /// the minimum on- and off-times, so a block can never ask a compressor for
    /// a run it is not allowed to make.
    fn default() -> Self {
        Self {
            fine_slots: 8,
            block_slots: 4,
        }
    }
}

impl CommitmentHorizon {
    /// Every slot decided on its own: what a reproducibility run or a benchmark
    /// asks for.
    #[must_use]
    pub const fn fine() -> Self {
        Self {
            fine_slots: usize::MAX,
            block_slots: 1,
        }
    }

    /// The fine head this configuration needs for `unit`.
    ///
    /// A compressor whose minimum runtime is longer than the configured head
    /// gets a head long enough to hold it, so the slots
    /// [`HeatPumpModel::committed`] pins are never inside a block — pinning a
    /// block start would pin the whole block, which would be a plan constrained
    /// by an accident of arithmetic.
    #[must_use]
    pub fn fine_for(&self, unit: &HeatPumpModel) -> usize {
        self.fine_slots
            .max(unit.min_on_slots)
            .max(unit.min_off_slots)
            .max(unit.committed().map_or(0, |(_, left)| left))
    }

    /// Which slot each slot of `horizon` shares its compressor decision with.
    ///
    /// The identity over the fine head, and the start of each block after it —
    /// so a caller declares one variable where `blocks[k] == k` and reuses that
    /// variable everywhere else.
    ///
    /// Blocks are aligned to the local clock, not to the plan. Their boundaries
    /// then fall where an hourly price steps, and they do not move between
    /// re-plans, so the previous [`Commitment`] can warm-start the next plan.
    #[must_use]
    pub fn blocks(&self, horizon: Horizon, unit: &HeatPumpModel) -> Vec<usize> {
        let mut out: Vec<usize> = (0..horizon.len).collect();
        let block = self.block_slots.max(1);
        if block == 1 || unit.modulating {
            return out;
        }
        let fine = self.fine_for(unit);
        let mut start = fine;
        for (k, representative) in out.iter_mut().enumerate().skip(fine) {
            if horizon
                .get(k)
                .is_some_and(|s| (s.index_in_local_day() as usize).is_multiple_of(block))
            {
                start = k;
            }
            *representative = start;
        }
        out
    }
}

/// How the plan is asked to treat the fact that the forecast is wrong.
///
/// A **scenario set** gives the plan several futures and their probabilities, and
/// the plan minimises a weighted sum of the mean and the **tail**. A single
/// pessimistic quantile would instead hedge on every day, whatever the hedge is
/// worth.
///
/// Shared by all scenarios: the **first slot's** controllable decisions, which
/// the arbiter is about to commit (non-anticipativity), and the **discrete**
/// commitments over the whole horizon, such as whether the charge point runs or
/// when the dishwasher starts. Everything else is *recourse* and may differ per
/// scenario.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Risk {
    /// Which futures the plan is asked to survive.
    pub scenarios: ScenarioSet,
    /// The confidence level of the conditional value at risk, in `(0, 1)`.
    ///
    /// `CVaR_α` is the mean cost of the worst `1 − α` of outcomes. With
    /// [`ScenarioSet::Swanson`]'s three futures and their 0,3 / 0,4 / 0,3
    /// weights, `α = 0,7` makes the tail exactly the pessimistic scenario, which
    /// is the reading a household would give it and the reason it is the
    /// default.
    pub cvar_alpha: f64,
    /// How much of the objective is the tail rather than the mean, in `[0, 1]`.
    ///
    /// Zero is expected cost — the risk-neutral plan, and still better than a
    /// single quantile because it prices all three futures. One is
    /// worst-case-only, which buys a hedge on every sunny day. A third is a
    /// household that would rather not be caught out.
    pub cvar_weight: f64,
}

impl Default for Risk {
    /// **The median, and nothing else.**
    ///
    /// Not because it is the best plan — it is not, and `hemsd risk` measures by
    /// how much — but because it is the plan a caller who has said nothing about
    /// uncertainty is entitled to: the cheapest to solve, and the one every
    /// figure in this workspace is calibrated against. Three futures cost
    /// **five to seven times the solve** on the reference winter day, which is a
    /// decision a household's box should make deliberately rather than inherit.
    fn default() -> Self {
        Self::deterministic()
    }
}

impl Risk {
    /// One scenario: the median of both forecasts, priced as though it were
    /// certain. What every deterministic MPC does, and the comparison the
    /// scenario plan has to beat.
    #[must_use]
    pub const fn deterministic() -> Self {
        Self {
            scenarios: ScenarioSet::Median,
            cvar_alpha: 0.7,
            cvar_weight: 0.0,
        }
    }

    /// Three futures, priced at their **expected** cost — no weight on the tail.
    ///
    /// Unlike a single median, the plan may take a different recourse in each
    /// future. Unlike [`Risk::hedged`], it pays nothing extra to avoid the bad
    /// one.
    #[must_use]
    pub const fn expected() -> Self {
        Self {
            cvar_weight: 0.0,
            ..Self::hedged()
        }
    }

    /// Three futures, a third of the objective on the tail.
    #[must_use]
    pub const fn hedged() -> Self {
        Self {
            scenarios: ScenarioSet::Swanson,
            cvar_alpha: 0.7,
            cvar_weight: 1.0 / 3.0,
        }
    }

    /// One scenario at a chosen quantile of each forecast — the old robustness
    /// knob, kept because a household with a battery small against its array
    /// sometimes wants exactly that and nothing more expensive.
    #[must_use]
    pub const fn at_quantile(pv: Quantile, load: Quantile) -> Self {
        Self {
            scenarios: ScenarioSet::Quantile { pv, load },
            cvar_alpha: 0.7,
            cvar_weight: 0.0,
        }
    }

    /// How much weight the tail carries, clamped to something meaningful.
    #[must_use]
    pub fn tail_weight(&self) -> f64 {
        if self.cvar_weight.is_finite() {
            self.cvar_weight.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// `1 / (1 − α)`, the factor the tail excesses are scaled by, clamped so a
    /// nonsense `α` cannot make the objective explode.
    #[must_use]
    pub fn tail_scale(&self) -> f64 {
        let alpha = if self.cvar_alpha.is_finite() {
            self.cvar_alpha.clamp(0.0, 0.99)
        } else {
            0.7
        };
        1.0 / (1.0 - alpha)
    }

    /// The futures the plan is asked to survive, with their probabilities.
    #[must_use]
    pub fn realisations(&self) -> Vec<Realisation> {
        self.scenarios.realisations()
    }
}

/// Which futures a plan is priced against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum ScenarioSet {
    /// The median of both forecasts, and nothing else.
    Median,
    /// One chosen quantile of each forecast.
    Quantile {
        /// Which quantile of production.
        pv: Quantile,
        /// Which quantile of load.
        load: Quantile,
    },
    /// Three futures from the three quantiles the forecast already carries,
    /// weighted by **Swanson's rule** — 0,3 / 0,4 / 0,3 on the 10th, 50th and
    /// 90th percentiles.
    ///
    /// The pairing is **comonotone in the household's misfortune**: the
    /// pessimistic future is low production *and* high load together, the
    /// optimistic one the reverse. Independent sampling would rarely produce the
    /// day the hedge is for.
    ///
    /// Forecast error is correlated across a day, so the useful variation is
    /// between *paths*, and three are enough.
    #[default]
    Swanson,
}

/// One future the plan is priced against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Realisation {
    /// Which quantile of production this future takes.
    pub pv: Quantile,
    /// Which quantile of load.
    pub load: Quantile,
    /// How likely it is, summing to one across the set.
    pub probability: f64,
}

impl ScenarioSet {
    /// The futures, with their probabilities.
    #[must_use]
    pub fn realisations(self) -> Vec<Realisation> {
        let one = |pv, load| {
            vec![Realisation {
                pv,
                load,
                probability: 1.0,
            }]
        };
        match self {
            ScenarioSet::Median => one(Quantile::P50, Quantile::P50),
            ScenarioSet::Quantile { pv, load } => one(pv, load),
            // Swanson's rule on a P10/P50/P90 band.
            ScenarioSet::Swanson => vec![
                Realisation {
                    pv: Quantile::P10,
                    load: Quantile::P90,
                    probability: 0.3,
                },
                Realisation {
                    pv: Quantile::P50,
                    load: Quantile::P50,
                    probability: 0.4,
                },
                Realisation {
                    pv: Quantile::P90,
                    load: Quantile::P10,
                    probability: 0.3,
                },
            ],
        }
    }
}

/// Which quantile of a forecast to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Quantile {
    /// The pessimistic end for production, the optimistic end for load.
    P10,
    /// The central case.
    #[default]
    P50,
    /// The optimistic end for production, the pessimistic end for load.
    P90,
}

impl Quantile {
    /// Pick this quantile out of a band.
    #[must_use]
    pub fn of(self, band: ems_forecast::Band) -> f64 {
        match self {
            Quantile::P10 => band.p10,
            Quantile::P50 => band.p50,
            Quantile::P90 => band.p90,
        }
    }
}

impl<'a> Problem<'a> {
    /// A cost-minimising problem with sensible penalties.
    #[must_use]
    pub fn new(
        horizon: Horizon,
        prices: &'a PriceStack,
        pv: &'a Forecast,
        load: &'a Forecast,
    ) -> Self {
        Self {
            horizon,
            prices,
            pv,
            load,
            battery: None,
            ev: None,
            ev_price_cap_ct: None,
            ev_draw: &[],
            thermal: None,
            dhw: None,
            dhw_target: None,
            shiftable: Vec::new(),
            dhw_draw: &[],
            community_share: &[],
            outdoor_c: &[],
            window_w_per_m2: &[],
            limits: PlanningLimits::default(),
            objective: Objective::cost(),
            curtailment_penalty_eur_per_kwh: 0.01,
            unmet_charge_eur_per_kwh: 5.0,
            risk: Risk::default(),
            terminal_value_factor: 1.0,
            mip_gap: 0.005,
            shadow_prices: true,
            warm_start: None,
            solve_budget_s: 10.0,
            commitment_horizon: CommitmentHorizon::default(),
        }
    }

    /// Decide the compressor on this grid rather than the default one.
    #[must_use]
    pub const fn with_commitment_horizon(mut self, horizon: CommitmentHorizon) -> Self {
        self.commitment_horizon = horizon;
        self
    }

    /// Start the search from what the previous plan committed.
    ///
    /// The commitment must already be **aligned to this horizon** — use
    /// [`Commitment::shifted`] with the number of slots that have elapsed since
    /// it was made. A misaligned one is not unsafe, merely useless: the solver
    /// finds it infeasible and throws it away.
    #[must_use]
    pub const fn with_warm_start(mut self, commitment: &'a Commitment) -> Self {
        self.warm_start = Some(commitment);
        self
    }

    /// Add a battery.
    #[must_use]
    pub fn with_battery(mut self, battery: BatteryModel) -> Self {
        self.battery = Some(battery);
        self
    }

    /// Add a charging session.
    #[must_use]
    pub fn with_ev(mut self, ev: EvSession) -> Self {
        self.ev = Some(ev);
        self
    }

    /// Add a building and its heat pump, with the weather it faces.
    ///
    /// `window_w_per_m2` is the irradiance on the building's glazing, slot by
    /// slot — [`ems_forecast::Sunlight::on_facade`] computes it, and it is
    /// what [`ems_core::thermal::Rc2::free_heat_kw`] turns into the heat the
    /// house gets for nothing. Pass an empty slice for a site with no irradiance
    /// forecast: the internal gains still apply and the solar term is zero,
    /// which is the honest answer rather than the safe one (see
    /// `Rc2::free_heat_kw` for which way it is wrong).
    #[must_use]
    pub fn with_thermal(
        mut self,
        thermal: ThermalModel,
        outdoor_c: &'a [f64],
        window_w_per_m2: &'a [f64],
    ) -> Self {
        self.thermal = Some(thermal);
        self.outdoor_c = outdoor_c;
        self.window_w_per_m2 = window_w_per_m2;
        self
    }

    /// Whether charging is allowed by the household’s price cap in this slot.
    #[must_use]
    pub fn ev_price_allows(&self, slot: Slot) -> bool {
        self.ev_price_cap_ct
            .is_none_or(|cap| self.prices.within_cap(slot, cap))
    }

    /// Add a hot-water tank and the heat the household will draw from it.
    #[must_use]
    pub fn with_dhw(mut self, dhw: DhwModel, draw_wh: &'a [f64]) -> Self {
        self.dhw = Some(dhw);
        self.dhw_draw = draw_wh;
        self
    }

    /// Ask the tank to hold `target` by a time — *50 °C by 18:00*.
    #[must_use]
    pub fn with_dhw_target(mut self, target: DhwTarget) -> Self {
        self.dhw_target = Some(target);
        self
    }

    /// The slot the tank's target must be met at the end of, and the heat owed
    /// there in watt-hours — capped at what the tank can hold.
    ///
    /// `None` where there is no tank, no target, or the time lies outside the
    /// horizon: a target the plan cannot see is not one it may be charged for.
    #[must_use]
    pub fn dhw_target_at(&self) -> Option<(usize, f64)> {
        let (d, target) = self.dhw.zip(self.dhw_target)?;
        let last = target.by.prev();
        let k = self.horizon.index_of(last)?;
        Some((k, target.stored.get().clamp(0.0, d.capacity.get())))
    }

    /// Heat drawn from the tank in slot `k`, watt-hours.
    #[must_use]
    pub fn dhw_draw_at(&self, k: usize) -> f64 {
        self.dhw_draw.get(k).copied().unwrap_or(0.0).max(0.0)
    }

    /// Plan inside a § 42c energy-sharing community, with the share it offers.
    ///
    /// The prices come from the [`PriceStack`], which is where a price belongs;
    /// this is the *quantity*.
    #[must_use]
    pub fn in_community(mut self, share_w: &'a [f64]) -> Self {
        self.community_share = share_w;
        self
    }

    /// The § 42c share available in slot `k`, watts.
    #[must_use]
    pub fn community_share_at(&self, k: usize) -> f64 {
        self.community_share.get(k).copied().unwrap_or(0.0).max(0.0)
    }

    /// Whether any slot of this horizon has a community share worth modelling.
    ///
    /// A household that is not in a community, and one whose community has a
    /// dark day, both get the model without these columns.
    #[must_use]
    pub fn has_community_share(&self) -> bool {
        (0..self.horizon.len).any(|k| {
            self.community_share_at(k) > 0.0
                && self
                    .prices
                    .slots
                    .get(k)
                    .is_some_and(|p| p.sharing_discount_f64() > 0.0)
        })
    }

    /// Add an appliance waiting to run a programme.
    #[must_use]
    pub fn with_shiftable(mut self, run: ShiftableRun) -> Self {
        self.shiftable.push(run);
        self
    }

    /// Price what the household is willing to pay to avoid something other
    /// than money.
    ///
    /// Without this every plan minimises the plain economic objective, which is
    /// the right default. See [`Objective`].
    #[must_use]
    pub fn with_objective(mut self, objective: Objective) -> Self {
        self.objective = objective;
        self
    }

    /// Set the grid's limits.
    #[must_use]
    pub fn with_limits(mut self, limits: PlanningLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The exact discrete-time building model for one quarter-hour slot.
    ///
    /// Computed once per solve and shared by the constraints, the baseline and
    /// anything else that has to step the house, so the plan and the comparison
    /// it is judged against are heated by the same building.
    #[must_use]
    pub fn thermal_step(&self) -> ems_core::prelude::Rc2Discrete {
        self.thermal
            .map_or(ems_core::prelude::Rc2Discrete::HOLD, |t| {
                t.building.discretise(ems_core::prelude::SLOT)
            })
    }

    /// The outdoor temperature in slot `k`, °C.
    ///
    /// Falls back to the last value given, then to 10 °C — mild enough that a
    /// plan made without weather is neither wildly optimistic about the
    /// coefficient of performance nor panicked about the heat loss.
    #[must_use]
    pub fn outdoor_at(&self, k: usize) -> f64 {
        self.outdoor_c
            .get(k)
            .or_else(|| self.outdoor_c.last())
            .copied()
            .unwrap_or(10.0)
    }

    /// The heat the building gets for nothing in slot `k`, kW: the sun through
    /// the glazing plus the household's own waste heat.
    ///
    /// A **known constant** in each slot, so the programme stays linear.
    ///
    /// A slot past the end of the irradiance series takes **zero sun**, not the
    /// last value as [`Problem::outdoor_at`] does: carrying an afternoon's
    /// irradiance forward would put sun into the night.
    #[must_use]
    pub fn free_heat_at(&self, k: usize) -> f64 {
        self.thermal.map_or(0.0, |t| {
            t.building
                .free_heat_kw(self.window_w_per_m2.get(k).copied().unwrap_or(0.0))
        })
    }

    /// The electricity a kilowatt-hour of warmth kept in the walls saves later,
    /// at the horizon's mean outdoor temperature. Zero in a season that needs no
    /// heating.
    #[must_use]
    pub fn electricity_per_heat(&self) -> f64 {
        let mean = |values: &[f64], otherwise: f64| {
            if values.is_empty() {
                otherwise
            } else {
                values.iter().sum::<f64>() / values.len() as f64
            }
        };
        let outdoor = mean(self.outdoor_c, 10.0);
        self.thermal
            .filter(|t| {
                t.building
                    .needs_heating(outdoor, mean(self.window_w_per_m2, 0.0), t.comfort_min_c)
            })
            .map_or(0.0, |t| 1.0 / t.heat_pump.cop(outdoor).max(f64::EPSILON))
    }

    /// The futures this problem is priced against.
    ///
    /// Never empty: a nonsense risk configuration falls back to the median,
    /// because a plan against no future at all is not a safer answer than a plan
    /// against one.
    #[must_use]
    pub fn realisations(&self) -> Vec<Realisation> {
        let mut out = self.risk.realisations();
        if out.is_empty() {
            out = ScenarioSet::Median.realisations();
        }
        out
    }

    /// The forecast values for slot `k` under one future, in watts: production,
    /// then load.
    #[must_use]
    pub fn forecasts_in(&self, realisation: Realisation, k: usize) -> (f64, f64) {
        let slot = self.horizon.get(k);
        let pv = slot
            .and_then(|s| self.pv.at(s))
            .map_or(0.0, |b| realisation.pv.of(b).max(0.0));
        let load = slot
            .and_then(|s| self.load.at(s))
            .map_or(0.0, |b| realisation.load.of(b).max(0.0));
        (pv, load)
    }

    /// The forecast values for slot `k` in the **central** future — the median
    /// of both — which is what a report shows a household.
    #[must_use]
    pub fn forecasts_at(&self, k: usize) -> (f64, f64) {
        self.forecasts_in(
            Realisation {
                pv: Quantile::P50,
                load: Quantile::P50,
                probability: 1.0,
            },
            k,
        )
    }

    /// Set how the plan treats forecast error.
    #[must_use]
    pub const fn with_risk(mut self, risk: Risk) -> Self {
        self.risk = risk;
        self
    }
}
