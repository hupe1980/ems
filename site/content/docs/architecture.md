+++
title = "Edge architecture"
description = "How the ems gateway splits control into guard, arbiter and planner, enforces § 14a and fuse limits every second, and keeps the house safe when offline."
weight = 4

[extra]
group = "Control and metering"
+++

The ems gateway controls a site with three components on three timescales. The **guard** computes the power range each device may use under grid instructions, fuses and device ratings. The **arbiter** picks a command inside that range every control tick. The **planner** schedules energy per quarter hour by price, forecast and household goals. Authority runs in that order: nothing the planner, a forecast or an external service says can widen what the guard allows, and the guard and arbiter keep working when the network is gone.

## The three edge applications

| Daemon | Role |
|---|---|
| `hemsd` | Operates a household gateway. |
| `bemsd` | Runs a rented building under a § 14a limit over OCPP, and replays a building operator's handover and energy-community allocations. |
| `cemsd` | Captures a commissioned OPC UA import register, reconciles it with independent closes and replays industrial peak decisions. |

The building and industrial demos use synthetic measurements. [Run the demos](@/docs/getting-started.md)

## Three planes

A household must react to a grid instruction within one control cycle, even while it is calculating the cheapest time to charge a car. The work is therefore split by timescale:

| Component | Input | Output |
|---|---|---|
| Guard | Grid instructions, site wiring, device ratings and current measurements | The permitted power range for each asset, with a reason for each restriction |
| Arbiter | Permitted ranges, household requests, manager instructions and planned energy | A device command each control tick, once a second by default |
| Planner | Effective prices, forecasts, available stores and household goals | Quarter-hour energy targets, flexibility ranges and marginal values |

No AI model sits on this path. Schedules and setpoints are computed deterministically.

### The guard

The guard turns every applicable limit into an interval of permitted power per device: a § 14a EnWG reduction from the network operator, the § 9 EEG export cap, the connection and sub-board fuses, the battery reserve and each device's rating. [German grid rules](@/docs/grid-rules.md)

#### Two kinds of limit, and the difference matters

A battery reserve or an inverter rating limits one device. A connection fuse or a network operator's reduction constrains several devices together. If two chargers each received the whole 6 kW still free at a connection, together they could draw 12 kW. The guard therefore allocates shared headroom between devices before the arbiter issues individual commands.

The guard establishes headroom from fresh measurements. When they would overstate safe export, it excludes assumed loads, loads it is stopping and demand an appliance can withdraw on its own. A device's commanded output and its confirmed output are separate observations. [Grid constraints and measurement evidence](@/docs/grid-rules.md)

### The arbiter

Within the guard's bounds, the arbiter resolves competing requests in a fixed order: household overrides first, then an external manager's instruction, then the current plan, then the local fallback. The device must also be able to realise the request: an EV charger cannot charge below its minimum current, so cutting it further can require a pause.

The arbiter tracks the energy delivered over each quarter-hour slot. If an appliance briefly draws less than requested, the remaining target reflects what was actually delivered.

The plan also states the grid exchange it expects in each slot, and the battery is held to it:

- If a cloud removes the surplus a charge was planned into, the battery charges only as far as keeps grid import at the plan's figure, instead of buying the rest at that slot's price.
- A discharge planned to cover the house does not export to the grid when the house draws less.
- A charge the plan meant to take from the grid, on a cheap night, still takes it.

This rule only ever reduces what plan tracking asks for. The guard bounds the result, and the next plan decides what the missing energy is worth. A stale plan expires; in fallback the gateway continues local self-consumption control and keeps enforcing grid limits. [Device commands](@/docs/devices.md)

### The planner

The planner solves a mixed-integer linear program over a default horizon of 192 quarter hours (48 hours). The gateway acts on the current slot and replans every five minutes by default, and whenever measurements or household goals change. A battery needs a fresh state of charge to take part, and a car needs to be connected with enough state known for its goal. A device left out of a plan receives no target from it. [Planner inputs and costs](@/docs/optimizer.md)

## Measurements and network connections

All power values follow the load convention: positive means power flowing into the thing measured. Positive grid power is import. An inverter producing 3 kW reports −3 kW, so a 4 kW load served by that roof gives +1 kW at the connection. [One sign convention](@/docs/domain-model.md#one-sign-convention)

The gateway owns sockets, time and persistence. The domain crates take measurements, events and time as inputs and do no I/O, so a simulation runs the same guard and arbiter against a recorded sequence. Protocol drivers turn bytes into typed measurements and commands into outbound frames; the gateway schedules polling and handles reconnects. A lost device is retried after 1 s, then after twice as long each time, up to one minute. The wait returns to 1 s only once the device has answered, so a device that accepts a connection and closes it at once is not retried every second.

For network-assisted planning, the gateway requests prices from `tariffd` and weather from `forecastd`. It models its own roof and keeps learned corrections locally. Losing the network can lower the quality of a plan, while the local control loop keeps enforcing its limits. External energy managers connect through a separately authorized S2 session. [Forecasting](@/docs/forecasting.md) · [Fleet services](@/docs/services.md) · [S2 flexibility](@/docs/flexibility.md)
