+++
title = "Energy units and site model"
description = "The ems-core site model: load-convention power signs, UTC quarter-hour slots on clock-change days, circuits, envelopes, setpoints and RC thermal models."
weight = 5

[extra]
group = "Control and metering"
+++

`ems-core` is the vocabulary every other ems crate speaks. It defines what a site is made of, what a quarter hour is, and what a measurement, an envelope and a command are. It holds facts and no rules: whether a heat pump is a controllable consumer under § 14a EnWG is decided in [`ems-grid`](@/docs/grid-rules.md), what a kilowatt-hour costs in [`ems-tariff`](@/docs/tariffs.md), and what to do about either in [`ems-optimizer`](@/docs/optimizer.md) and `ems-realtime`.

The regulatory vocabulary shared across the workspace, such as `Fallgruppe` (the four kinds of controllable consumer), the Bundesland calendar and the market identifiers, comes from the [`metering`](https://github.com/hupe1980/metering) crate, so ems and the metering layer cannot disagree about what a quarter hour or a Fallgruppe is.

## One sign convention

Every power and energy value uses the **load convention**: positive is power flowing *into* the thing being measured.

| Thing | Positive | Negative |
|---|---|---|
| Grid connection | import (Netzbezug) | export (Einspeisung) |
| Photovoltaic array | standby draw at night | production |
| Battery | charging | discharging |
| Wallbox | charging the car | discharging it (V2H / V2G) |
| Heat pump, hot-water tank, household load | consumption | — |

At the connection, the reading equals the sum of the assets behind it:

```text
grid connection power = sum of asset powers behind the connection
```

`Site::balance_residual` returns the difference between the connection reading and that sum. A persistent residual points to an unmetered load or a reversed sign.

The same sign is used by the [`flexibility`](https://docs.rs/flexibility) crate, UFTP 3.1 and S2: consumption is positive. With the `flexibility` feature, `ems-core` converts to and from `flexibility::Power`. The conversion into ems is exact. The conversion out refuses a fraction of a watt unless you name a rounding with `Power::whole_watts`, and it refuses an open bound.

## The quarter-hour grid, and the two days a year that are not 96 slots

German metering, balancing and dynamic prices settle in 15-minute intervals. A `Slot` identifies one quarter hour by its UTC start. Convert to Europe/Berlin only to group receipts by local date or to apply a wall-clock tariff. A local day has 96 slots, except the spring clock change with 92 and the autumn one with 100. On the autumn night, two observations labelled 02:15 are different instants and can have different prices.

## Assets, and what an asset is not

An `Asset` is a thing behind the connection point with an identity, a rating and a set of capabilities. Each type has a detail that is easy to get wrong:

| Asset | What to watch |
|---|---|
| `Battery` | Charge and discharge ratings differ. The **backup reserve** is a promise to the household. Round-trip efficiency belongs in the fill rate, not in the power. |
| `Evse` | A charge point is either off or at **at least 6 A per conductor** (IEC 61851). A plan that trickles 500 W into it delivers nothing. |
| `HeatPump` | The consumer control interface, compressor and auxiliary-heater kW, cooling rating and comfort band. |
| `DhwTank` | A store of heat: 300 litres between 45 and 60 °C hold about 5 kWh that can be bought hours before use. Volume, heater, coefficient of performance (1.0 for an immersion heater, about 3.0 for a hot-water heat pump), standing loss and the three temperatures are facts of the installation. `t_set_c` bounds nothing the plan does: it is where the household's own thermostat would sit with no manager, so it sets the baseline the saving is measured against. |
| `PvArray` | Its § 9 EEG status is a **declaration** about the installation, not an inference from its nameplate. |
| `FlexibleLoad` | `LoadKind::Shiftable` **carries** the `Programme` it will run, quarter hour by quarter hour. |

A shiftable load must state its programme's shape, for example two kilowatts to heat, two hundred watts to wash and two kilowatts to dry.

### Wiring and mode are different questions

`PhaseConnection` is what a device is **wired to**. `PhaseMode` is what it is **using right now**. Confusing the two would give an 11 kW wallbox drawing symmetrically on three conductors the 4.6 kVA unbalance limit (VDE-AR-N 4100) that applies only to single-phase devices, and cost it two thirds of its charging power.

## The electrical tree

A house is not a single busbar. A wallbox in the garage sits behind a sub-distribution board with its own cable and fuse, and everything behind that board is bounded by it, usually well below the main connection.

<pre class="mermaid">
flowchart TD
  R["Grid connection<br/>63 A · both directions"] --> SB1["Sub-board: garage<br/>32 A"]
  R --> SB2["Sub-board: utility room<br/>25 A"]
  R --> H["Household load<br/>uncontrollable"]
  SB1 --> EV["Wallbox 11 kW"]
  SB2 --> HP["Heat pump 8 kW"]
  SB2 --> DHW["Hot-water tank 2 kW"]
  R --> BAT["Battery 5 kW"]
  R --> PV["Roof 9.8 kWp"]
</pre>

`Circuits` form a tree rooted at the grid connection. The guard narrows every asset's interval by every limit on its path to the root. The § 14a and § 9 EEG limits use the same mechanism: they are limits at the root.

## Envelopes: every layer narrows, nobody widens

Every layer hands the next an **interval** of permitted power rather than a single number, and each layer can only narrow it.

<pre class="mermaid">
flowchart LR
  A["Physically possible<br/>−5 … 11 kW"] --> B["Guard: fuses, ratings,<br/>reserve, § 14a, § 9 EEG"]
  B --> C["Plan: what it wants<br/>this quarter hour"]
  C --> D["Arbiter: a point<br/>inside what is left"]
  D --> E["Device: what it will<br/>actually accept"]
</pre>

An `Envelope` has a `floor` and a `ceiling`, either of which may be negative. An **empty** interval is a valid outcome, not a bug: it means two rules cannot both be satisfied. `Envelope::resolve` then keeps the ceiling, because exceeding a grid limit is worse than falling short of a floor.

[The guard](@/docs/architecture.md#the-guard)

## A command cannot exist without a reason

Every setpoint carries a reason, and every reason names the authority behind it, so a household can trace each command to its source. When requests conflict, the higher authority wins:

| Authority | Example |
|---|---|
| `Guard` | A grid reduction or equipment limit. Nothing overrides it. |
| `User` | A household pause or charging request |
| `Cem` | An instruction from a named external energy manager |
| `Plan` | The current slot's battery target |
| `Realtime` | Tracking the slot's energy through a change in sunlight |
| `Fallback` | Local self-consumption without a current plan |

A production ceiling lets an inverter generate any power up to the given maximum. A target asks an asset to track a particular value. Each driver declares which forms it can deliver.

### Non-finite values stop at the boundary

Unit constructors are infallible and cheap, and only `debug_assert!` finiteness. The check that matters sits where a number becomes an action: `Setpoint::new` refuses a non-finite command, so a NaN from a broken driver or a degenerate solve never reaches a device.

## The building is a store, and it is discretised exactly

`ems-core::thermal` models the house as a two-mass RC network: an air node with a time constant of about thirteen minutes, and a fabric node with one measured in days. The fabric usually stores several times what the household battery does, at no cost.

The model is stepped by an **exact zero-order hold**, with coefficients from a matrix exponential. The step is stable at any size and stays linear in the heat input, so the planner can use it directly. [Planner thermal model](@/docs/optimizer.md#the-building-is-discretised-exactly)

The same `Rc2Discrete` serves the planner, the rule-based baseline it is compared against and the simulator. With one model, the plan and the simulated house cannot disagree about physics for numerical reasons.

### The heat nobody paid for

The model has two more parameters, both identified from the household's own record together with the fabric: an effective **solar aperture** (sun through the glazing) and a constant **internal gain** (people, cooking and every electrical load that ends up as heat).

On a clear March noon, sun and internal gains can exceed the heat an average house loses, and in January they cover about half of it, so the plan counts them before it heats.

## Everything takes time as a parameter

No function in `ems-core` reads a clock, opens a socket, spawns a task or contains `unsafe`. `just purity` fails the build if `ems-core` or any of the other nine domain crates does. That is what makes a whole winter day, including a clock change, a unit test that runs in milliseconds.

```rust
use ems_core::prelude::*;

let limit = Setpoint::new(
    AssetId::new("wallbox-garage")?,
    Command::ConsumptionCeiling(Power::from_kw(4.2)),
    Reason::guard(GuardRule::Lpc),
    time::macros::datetime!(2026-01-15 17:04:00 UTC),
)?;

assert_eq!(limit.authority(), Authority::Guard);
```
