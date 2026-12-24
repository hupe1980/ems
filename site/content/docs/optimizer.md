+++
title = "Household energy planner"
description = "How the ems planner schedules EV charging, home batteries, heat pumps and appliances over 48 hours of quarter-hour prices, within § 14a and household limits, and spreads neighbours on one tariff."
weight = 8

[extra]
group = "Control and metering"
+++

The ems planner decides, for each quarter hour of the next two days, when the household should use grid electricity, solar generation and stored energy so that the car is charged by departure, the house stays warm and hot water is ready, at the lowest total cost. It solves a mixed-integer linear program over 192 quarter hours, re-plans every five minutes, and sends the current slot's targets to the arbiter, which reconciles them with household overrides before the guard checks every command. The planner never widens a limit the guard enforces. A household can see how changing an EV departure or a hot-water deadline changes its plan. [Household Plan](@/docs/household.md).

## The formulation

Each slot balances grid import, export, rooftop production, curtailed generation, battery flows and device demand. Storage equations carry energy forward with charging losses, discharge losses and reserve constraints. The objective is total cost in euros: purchased energy, minus export revenue, plus battery wear, curtailed generation and missed service, minus the residual value of energy still stored at the end of the horizon.

| Asset or constraint | What the model accounts for |
|---|---|
| Battery | Power and energy ratings, reserve, asymmetric losses, wear and the value of energy remaining at the horizon |
| EV | Connection window, charger minimum current, installed phase count, energy requested at departure and the cost of a shortfall |
| Heating | Thermal storage in the building and tank, comfort bounds, hot-water draw and compressor minimum runtime |
| Shiftable appliance | Feasible start times and the programme's measured or declared sequence of loads |
| Grid connection | Shared import and export limits in the slots where they apply |

A cheap quarter hour does not by itself make charging a battery worthwhile: the later discharge must recover both conversion losses and the wear on the pack. Likewise, moving heat across a tariff boundary pays only if room comfort and hot water are still delivered.

### The § 14a constraint is on the netzwirksamer Leistungsbezug, per slot

When the network operator reduces the site under § 14a EnWG, the limit applies to the controllable devices' grid draw, not their total consumption, so solar used on site raises what they may run at. The site's declared equipment and commissioning dates determine which devices share the reduction. The planner applies the ceiling in each affected slot, counting eligible on-site production; the guard recalculates the permitted power from live measurements on every tick. [Grid rules](@/docs/grid-rules.md#the-netzwirksamer-leistungsbezug-why-a-roof-lifts-the-ceiling).

### Neighbours on one tariff do not start at once

Households on the same dynamic tariff all see the same cheapest quarter hour, and starting together overloads the transformer ([arXiv:2610.05916](https://arxiv.org/abs/2610.05916)). Each box therefore adds a fixed rank to the import price: a number between 0 and 1 per quarter hour, derived from its SHIP identity, weighted by `stagger_eur_per_kwh` (default 1 ct/kWh, at most 10 ct). Near-equal prices are then ordered differently in every home, and the same home keeps the same order on every re-plan.

- A home pays at most the weight per imported kWh; the cost report leaves it out.
- The § 14a ceiling stays a constraint, so no rank buys past it.
- In the test suite, forty homes on one four-hour cheap window spread across all of it, and the street's peak falls below half of lockstep.

### The building is discretised exactly, not by explicit Euler

The thermal model advances room and building temperatures under constant inputs over each slot. The air in an ordinary house reacts with a time constant of about thirteen minutes, shorter than the 15-minute slot. An explicit Euler step at that size makes the planned air temperature oscillate after every change of heat input and overstates the effect of heating by about two thirds; exact discretisation keeps the continuous model's response. Heat remaining at the end of the horizon carries a terminal value, so the last slot is not rewarded for leaving the building cold. [Thermal storage model](@/docs/domain-model.md#the-heat-nobody-paid-for).

## § 42c: the neighbours' roof as a cheap block of import

In an energy-sharing community under § 42c EnWG, the planner treats community energy as a limited block of import at a separate price in each quarter hour. The retail price still includes network charges, levies and VAT. The planned household and its unmanaged baseline receive the same allocation, so the saving shown is the planner's own. [Tariff inputs](@/docs/tariffs.md#ss-42c-the-neighbours-roof-is-a-cheap-block-not-a-free-one).

## Solvers

`ems-optimizer` supports two backends: the pure-Rust microlp and HiGHS. The default `hemsd` build enables HiGHS, which needs CMake, a C++ compiler and libclang to build. Planning is set under `[control]`:

| Key | Default | Meaning |
|---|---|---|
| `horizon_slots` | `192` | Planning horizon in quarter hours; 192 covers two days |
| `replan_every_s` | `300` | Seconds between planning runs |
| `solve_budget_s` | `10.0` | Solver time limit in seconds; `0` disables it |

A wall-clock budget can make the best result found depend on how busy the machine was. Set `solve_budget_s = 0` when the same inputs must always give the same plan.

## What the plan carries

Each modelled asset gets a target and an envelope describing how far the arbiter can move it. Once the integer decisions are fixed, a continuous solve estimates the marginal value of energy in each store. One extra kilowatt-hour can be worth more to a car just before departure than to a battery with a whole cheap night ahead, and the guard uses these values to share a § 14a reduction between devices.

To inspect a result, run a reference day and compare the delivered service, costs and binding limits. The simulator reports its assumptions alongside the outcome. [Simulation and evaluation](@/docs/simulation.md#winter-report).

```sh
cargo run -p hemsd -- simulate --day winter
```
