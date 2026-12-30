+++
title = "Simulation and meter replay"
description = "Test the ems energy manager without hardware: simulate a household, split a § 14a limit across a rented building, and replay OCPP and OpenADR."
weight = 12

[extra]
meta_title = "Simulate a home energy manager without hardware"
group = "Integration and operations"
+++

You can test every part of ems without hardware. Reference days run the real guard, arbiter and planner against a simulated house. The virtual house puts inverters, meters, a battery and a Steuerbox on loopback sockets so the household gateway talks to them over Modbus TCP and EEBUS exactly as it would in a cellar. Protocol replays do the same for OCPP charge points, OpenADR, OPC UA, BACnet and KNX. All peers run on your machine with synthetic data; run every command from the workspace root.

## Choose a simulation

| Question | Command | Section |
|---|---|---|
| What does a day cost, and does the guard hold the limits? | `cargo run -p hemsd -- simulate --day winter` | [Winter report](#winter-report) |
| How does ems behave on other days? | `just demo-all` | [Seven reference days](#run-the-seven-reference-days) |
| Does the gateway work against real protocols? | `cargo run -p hemsd --features house -- house --run` | [Virtual house](#run-the-virtual-house) |
| Is a hot-water, heating or charging goal met at the meter? | `hemsd thermal-trial`, `winter-day`, `ev-departure` | [Household trials](#check-a-winter-hot-water-target) |
| How does the planner score on a published benchmark? | `hemsd benchmark` | [Benchmark](#replay-a-benchmark-scenario) |
| How good is the load forecast on real homes? | `hemsd forecast-score` | [Metered homes](#score-the-forecast-on-metered-homes) |
| Did a building's chargers follow a reduction? | `cargo run -p bemsd -- demo` | [Building handover](#replay-a-building-handover) |
| How does a rented building share a § 14a limit? | `cargo run -p bemsd -- building` | [Rented building](#control-a-rented-building) |
| How do community allocation keys differ? | `cargo run -p bemsd -- community` | [Community](#compare-community-allocations) |
| Does an industrial register agree with the billing meter? | `cargo run -p cemsd -- reconcile` | [Shift reconciliation](#check-a-shift-against-its-meter) |

Automated tests cover the same boundaries:

| Command | What crosses the connection |
|---|---|
| `cargo test -p hemsd --features house --test virtual_house` | The gateway reads SunSpec registers over Modbus TCP and receives grid limits over EEBUS. |
| `just matter-recovery` | The gateway reads appliance power from a schema-11-compatible Matter Server WebSocket API, through a connection loss. The test ends at the commissioner API. |
| `just opcua-meter-trial` | An independent OPC UA server supplies a source-timed import register over an encrypted session. |
| `just emstest-ems` | The gateway reads emstest's SunSpec household and takes limits from its Steuerbox over EEBUS LPC, driven from pytest. To test another energy manager the same way, see [Testing with emstest](@/docs/emstest.md). |

## Household reference days

A reference day simulates one day through the whole control stack: the planner proposes, the arbiter decides and the guard enforces § 14a and § 9 EEG limits. Results are reproducible model comparisons, not field measurements.

### Winter report

`cargo run -p hemsd -- simulate --day winter` prints the energy, cost and grid-compliance report for 15 January 2026, a day with a § 14a reduction from 17:00 to 18:30. Net savings include battery wear and comfort costs. An excerpt:

```text
  2026-01-15 — with a § 14a reduction

  produced                                  8.6 kWh
  household consumption                    11.0 kWh
  charged into the car                     21.7 kWh
  heat pump                                21.6 kWh
  battery throughput                       14.4 kWh
  imported                                 50.5 kWh
  self-sufficiency                             14 %

  electricity bill                          19.70 €
  battery life spent                         0.57 €
  comfort given up                           0.25 €
  cost of the day                           20.52 €
  without optimisation                      22.77 €
  saved                                      2.25 €
  …of it on the bill                         0.91 €

  § 14a limit in force                       90 min
  …against a minimum of                     10.5 kW
  …covered by the store                     1.3 kWh
  § 14a limit respected                         yes
  § 9 EEG ceiling respected                     yes

  production forecast, CRPS          205 W (83 % of 30 lit)
  load forecast, CRPS                23 W (81 % covered)
```

`without optimisation` is the same house on the same day with nobody planning. Its battery stores only surplus sun, its wallbox charges as soon as it can, and its heat pump follows a thermostat. A household whose wallbox already charges from surplus sun has less to gain.

Both households are charged for what they take out of the battery, the hot-water tank and the walls by midnight, and credited for what they leave in them, at the cheapest price of the day. Otherwise a house that cools down overnight would look cheap. One day is one weather: over twenty January weathers, `hemsd backtest --day winter --days 20` prints a saving of 1.33 € a day, between 0.13 € and 2.40 €.

Add `--json` for a machine-readable report, or `--cold-start` to rehearse the first day after installation: the report then shows where the initial load estimate came from and how much of the day relies on it.

### The reference household

Every reference day uses the same house unless the day says otherwise: a common German single-family home in 2026.

| | |
|---|---|
| Roof | 9.8 kWp of modules on an 8 kW inverter |
| Battery | 10 kWh, 5 kW both ways, 10 % kept back for a power cut, wear priced at 8 ct/kWh of throughput |
| Charge point | 11 kW, able to drop to one conductor; the household's own Ladelimit at 75 % |
| Heat pump | 5 kW electrical, modulating, comfort band 20–23 °C |
| Hot water | 300 litres on a 0.5 kW hot-water heat pump |
| Dishwasher | a ninety-minute programme: heat, wash, heat to dry |
| Connection | 35 A main fuse |
| § 9 EEG | an intelligent metering system since 2024, **and the 60 % cap still on** |

The reference installation has the meter but a separate controllability-test status, so the cap stays on. Add `--imsys` to run the day as though an intelligent metering system with a control device were in operation, which lifts the 60 % cap. Add `--commissioned 2027-06-01` for a roof under the EEG 2027. [§ 9 EEG explained](@/docs/background.md#ss-9-and-ss-51-eeg-the-solar-peak-rules).

### Run the seven reference days

`just demo-all` runs every scenario and a set of comparisons. To inspect one, run `cargo run -p hemsd -- simulate --day NAME`.

| Scenario | What to inspect |
|---|---|
| `winter` | The 17:00 reduction, the overnight car target and the cost of the day |
| `summer` | Rooftop surplus and three hours of negative prices |
| `deadline` | A car that has to charge through a § 14a reduction |
| `shared` | A household without storage sharing a limit that arrives between planning boundaries |
| `offline` | Local fallback with the planner switched off |
| `autumn` | A charger where the surplus can support only one phase |
| `capped` | Curtailment on a 20 kWp roof under a binding § 9 EEG export cap |

| Flag | Isolates |
|---|---|
| `--perfect-foresight` | Forecast error: the planner sees the realised weather. An upper bound no real gateway reaches. |
| `--wear-eur-per-kwh 0` | Battery wear pricing |
| `--no-phase-switching` | Charging on fixed three-phase wiring |
| `--imsys` | The temporary § 9 EEG feed-in cap, lifted |
| `--commissioned DATE` | The roof's own version of § 9 and § 51 EEG |
| `--zero-feed-in` | A declared zero feed-in: the roof exports nothing |
| `--uniform-weights` | Allocation weights in a shared reduction |
| `--sharing` | Membership of a § 42c EnWG energy-sharing community |

A savings comparison needs the same site, service expectations and grid limits in both runs.

### One day cannot answer some questions

```sh
just backtest summer 20
just risk deadline 20
```

`backtest` varies the seeded weather and scores the forecast bands over twenty days. `risk` compares planning policies across repeated deadline scenarios. Inspect the worst outcome and unmet service alongside the mean cost: an ordinary day with no missed deadline says little about a tight evening.

In the household demo, **Day** and **Month** compare electricity bills only when both minute-by-minute trajectories deliver the same service: both rooms within 0.1 K of the comfort band, and departure energy, daily unmet hot water and final stored energy equal to within 1 Wh. Different grid-control regimes withhold the comparison. The CLI additionally reports its economic benchmark including wear and discomfort.

A wall-clock solver budget can change the selected solution on a busy machine. A field savings claim needs metered costs and comparable service at the installation. [Forecast quality](@/docs/forecasting.md) · [How receipts use measured data](@/docs/household.md#the-month).

## Run the virtual house

The virtual house is a household on the wire: an inverter, a connection meter and a battery over Modbus TCP, and a Steuerbox over EEBUS. It writes `house.toml` for the gateway and then lives a reference day in real time.

```sh
cargo run -p hemsd --features house -- house --run --at 16:58
```

`--run` starts the managing gateway in the same process; without it, run `hemsd run --config house.toml` in a second terminal. `--at 16:58` starts two minutes before the winter § 14a reduction, which the virtual Steuerbox then sends over EEBUS. The `grid` entry in `/readyz` shows whether the paired Steuerbox is connected, and Setup shows the last LPC heartbeat. Keep the owner-only `.steuerbox.pem` beside the generated configuration to keep the pairing across restarts.

| Flag | Adds |
|---|---|
| `--with-tank` | Hot-water cylinder on Modbus unit 4 |
| `--with-room` | Space-heating heat pump on Modbus unit 5 |
| `--with-ev` | Three-phase Modbus wallbox and the scenario car |
| `--manage-storage` | Lets the gateway control the battery with bounded watt commands |
| `--keep-history` | Keeps the gateway's quarters and closed-day reports in `house.toml.redb` |
| `--day NAME` | Lives another reference day |

The simulated devices behave like real ones: the charger refuses a request below its minimum current, the battery loses energy depending on power, an inverter takes time to reach its ceiling, and the Steuerbox can stop sending heartbeats during a reduction. Use the meter readings and command outcomes to tell what was requested from what happened. [How a power limit becomes a device command](@/docs/devices.md#how-a-power-limit-becomes-a-device-command).

### Measure space and water heating

Both appliances run on loopback. The gateway reads temperature (0.1 °C) at holding register 0 and electrical power (W) at register 1. Their draw also appears at the connection meter.

| Flag | Modbus unit | Control at holding register 2 |
|---|---|---|
| `--with-tank` | 4 · hot-water cylinder | 0 switches the relay off, 1 enables the heater. Draws and standing losses cool the tank. |
| `--with-room` | 5 · space heating | 1 limits the compressor to zero, 2 uses the normal thermostat, 3 raises its target to the top of the comfort band. |

### Exercise battery control

Run `cargo run -p hemsd --features house -- house --run --manage-storage` to let the gateway control the simulated battery. In **Now**, open the battery's control detail to compare requested watts, the setting the device confirmed and measured AC power. When feedback goes quiet, the detail keeps the last confirmation time. Without the flag the battery stays in self-consumption.

`just house-storage-trial` runs the gateway driver and an independent controller against the battery over Modbus TCP. Unit 3 reports AC power in SunSpec model 701, state of charge in 802 and the active setting in 704. Negative device watts charge the battery. The gateway renews a target on each fresh control decision; the battery releases it after 30 simulated seconds without renewal, or on explicit disable.

To drive the battery from your own controller, discover model 704 on unit 3 and send a four-register write starting at `WSetEna`: enable and watt mode set to 1, then the signed 32-bit `WSet`, high word first. Read back the setting and `WSetRvrtRem`. Writing 0 to `WSetEna` releases the battery at once. [SunSpec model 704](https://github.com/sunspec/models/blob/master/json/model_704.json)

### Reconcile the virtual household meter

`just house-meter-trial` reads import and export over Modbus TCP for three Berlin dates, advancing the plant one second at a time: a winter day with 96 quarters, the spring clock change with 92 and the autumn change with 100. The closing midnight reading belongs to the last quarter of the preceding day.

- Each quarter must agree with the integrated device power within 1 Wh per direction.
- Daily totals must agree with a separately stepped minute model within the larger of 50 Wh and 1 % in each direction.
- A fixture bill (import 25 ct/kWh before 18:00 Berlin time and 40 ct/kWh after, export 8 ct/kWh) must agree with the plant's own calculation within one cent.

### Compare the gateway with a reference plan

Start the house in an empty working directory, and in a second terminal there run the planner once the gateway has written its configuration:

```sh
hemsd house --run --day winter --with-room --with-tank --with-ev --manage-storage --keep-history
```

```sh
hemsd simulate --day winter --cold-start --site-from house.toml --json > reference.json
```

The reference uses the same installed ratings with its own clock, weather and prices. Compare `battery_soc_end`, `tank_closing_kwh` and the service at each deadline before comparing cost.

## Household trials at the meter

These trials ask whether a service goal was met, measured at an independent register, and print a receipt.

### Check a winter hot-water target

```sh
cargo run --locked -p hemsd --features house -- thermal-trial --target-wh 2300 --html > winter.html
```

Two simulated tanks start in the same state, and an S2 controller requests full power from one and half power from the other ([S2 explained](@/docs/background.md#s2-and-sunspec-talking-to-devices-and-to-other-managers)). Independent appliance readings show 2,380 Wh and 2,005 Wh of usable heat at the deadline; only the first meets the 2,300 Wh goal. The SunSpec meter measures whole-house import. Omit `--html` for JSON.

| Flag | Effect |
|---|---|
| `--missing-close` | Withholds the final sensor observation, so the receipt is incomplete |
| `--disconnect` | Disconnects the controller after its first five-minute lease, so the instruction expires |
| `--departure-wh 3600` | Continues on the same meter through an OCPP departure at 07:00 UTC |

### Read a winter day with storage

```sh
cargo run --locked -p hemsd --features house -- winter-day
```

This replays the Berlin winter day from midnight to midnight in accelerated time. Both runs share rooftop production, household demand and a self-managed battery; only the morning heater request differs. The managed run imports 6,475 Wh with the full heater request and the baseline 6,350 Wh with the half request. Both batteries finish at 9.78 % after standby losses. The cheaper baseline misses the 06:15 UTC hot-water target by 295 Wh.

Use `--html` to save the report and inspect any quarter offline, or `--json` for the 97 cumulative meter readings and each battery's opening and closing state of charge. `--target-wh` and `--departure-wh` change the service goals. In the household demo built with the `house` feature, the same report is under **Day → Winter trial**.

<a href="../../screens/winter-meter-day.png"><img src="../../screens/winter-meter-day.png" width="600" style="max-width:100%;height:auto" loading="lazy" alt="Winter receipt comparing meter totals, battery charge and the baseline hot-water shortfall"></a>

### Check an EV departure

OCPP is the protocol between a charge point and its management system. This trial runs one household wallbox and its controller over local OCPP 1.6J WebSockets. The car plugs in at 06:15 UTC, the station loses power at 06:30 and reconnects at 06:45, and the car leaves at 07:00. The 45 simulated minutes run in seconds.

```sh
cargo run -p hemsd --features house -- ev-departure
```

| Run | What the outlet register proves |
|---|---|
| Default, 3,600 Wh goal | 1,200 Wh by reconnection and 3,600 Wh by departure. The goal is met. |
| `--goal-wh 6000` | 4,750 Wh delivered. The 11 kW wallbox can add at most 2,750 Wh in the last quarter, so the shortfall is 1,250 Wh. |
| `--missing-close` | 1,200 Wh by reconnection. The departure total stays unknown. |

The **Connection meter** line covers the whole 45 minutes: with the default goal the house imports 4,281 Wh, including 230 Wh while charging is paused, and the outlet accounts for 3,600 Wh. With `--missing-close` the grid total is the same, but the last verified outlet delivery is 1,200 Wh. Roof production and household loads run on the same clock as the outlet, with storage disabled.

The guard reads connection power over Modbus TCP before each charging decision. The wallbox applies a 15-minute transaction profile, and its cumulative Wh register survives the interruption. The goal is measured at the outlet; vehicle state of charge and charging losses are outside this trial.

### Verify a vehicle departure

```sh
hemsd house --day winter --at 03:00 --with-ev --run
```

This commissions a three-phase wallbox over loopback Modbus TCP. The winter car starts at 18 kWh and needs 38 kWh at 07:00 Berlin simulation time. Open the household view to pause or boost charging. Add `--with-room --with-tank --manage-storage` to share the connection meter with heating and storage.

`just house-session-trial` compares a 01:30 and a 02:00 start at 6 A per phase through the 07:00 departure. The outlet measures AC energy; the car reports its stored energy at departure.

| Charging starts | Outlet delivery | Car at 07:00 | 38 kWh target |
|---|---:|---:|---|
| 01:30 | 22.770 kWh | 38.946 kWh | Met |
| 02:00 | 20.700 kWh | 37.044 kWh | Short by 0.956 kWh |

## Replay a benchmark scenario

[SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark) publishes houses as a scenario JSON plus 15-minute load, PV and price CSVs. `hemsd benchmark` runs the gateway's planner over that year:

```sh
hemsd benchmark --scenario dataset/california-standard-residential.json \
  --load …/load/california/csv/10kwh_2024.csv \
  --pv …/pv/california/csv/10kw_2024.csv \
  --prices …/price/california/uk_format/california_hems_uk_format_2024.csv \
  --perfect-foresight
```

Every row uses the same house, battery and quarter hours:

| Row | What decides the battery |
|---|---|
| Grid only | Nothing: no PV, no battery. The benchmark's E1 baseline. |
| PV, no battery | Nothing: the roof only. |
| Self-consumption | It charges from surplus and covers the house, as a home battery does out of the box. |
| ems | The gateway's planner, re-planning every hour from what a real gateway would know: the published tariff and the quarter hours already metered. |
| ems, perfect foresight (bound) | The same planner shown the realised load and PV, which is what the benchmark's AI-TOU strategy sees. No real gateway can reach it. |

Results for the benchmark's 2024 California house, 10 kWp with 20 kWh of storage:

| Row | Cost | Import | Export | SSR | Saving |
|---|---:|---:|---:|---:|---:|
| Grid only | 1,455.97 | 3,654 kWh | 0 kWh | 0 % | −2,044.92 |
| PV, no battery | 22.11 | 1,910 kWh | 15,012 kWh | 48 % | −611.06 |
| Self-consumption | −588.95 | 0 kWh | 12,884 kWh | 100 % | 0.00 |
| ems | −1,497.96 | 1,258 kWh | 13,722 kWh | 66 % | 909.01 |
| ems, bound | −1,558.44 | 1,129 kWh | 13,562 kWh | 69 % | 969.49 |

- **Cost** is signed and in the price file's own unit, so a negative cost is a year that earned money.
- **Saving** is measured against self-consumption, the row with the same battery.
- **SSR** (self-sufficiency rate) is 1 − import/load, so energy the battery moves through the grid counts against it.

The causal planner earns 94 % of what perfect foresight earns. Part of that trades self-sufficiency for money: the tariff pays 26 for an evening export and charges 12 for a night import, so ems buys at night and sells at the peak. Two mechanisms keep it close to the bound: each re-plan corrects the PV forecast with the [clear-sky index of the last hour](@/docs/forecasting.md#solar-production-and-roof-performance), and the arbiter [holds a battery to the plan's grid figure](@/docs/architecture.md#the-arbiter), so a wrong forecast is not paid for at the peak.

A year takes about six minutes per ems row. `--replan 15m` follows the plan more closely and takes four times as long; `--from` and `--days` shorten the span. `--dispatch ems.csv` writes the ems row's battery, PV, import, export and state of charge for every quarter hour, in the input's own timestamps, so any evaluator can recompute the figures; with `--perfect-foresight` the bound's dispatch goes to `ems.bound.csv` beside it. `--feed-in-limit 6` holds every row to 6 kW at the connection point. Add `--json` for a machine-readable report.

### Household forecast score

Under the costs, the report scores the household load forecast on its own: what the planner uses, beside three baselines from [`probcast`](https://docs.rs/probcast) (the same quarter hour two days or one week earlier, and the last 28 days). Each forecasts the next day at 14:00, and only days all four could forecast count. The weighted interval score (WIS) rates the whole 10–90 % band, the mean absolute error (MAE) its median, and "in band" says how often the household stayed inside, which should be 80 %.

The report names a baseline that beats ems. It needs more than a week of data, and it says so when a load series repeats itself every week, as the California file does: last week's value is then exact, and the comparison means nothing for a real household.

### Score the forecast on metered homes

`hemsd forecast-score` scores the same forecasts on metered homes, one CSV per home:

```sh
hemsd forecast-score home-a.csv home-b.csv
```

```csv
time,load_w
2026-01-01T00:00:00+01:00,214
2026-01-01T00:15:00+01:00,198
```

`time` is RFC 3339 and `load_w` the mean power of the quarter hour, left empty where nothing was metered. Each row of the report compares ems with the best baseline of that home and says what a gateway there would plan with: its own profile, or the last four days alone. A closing line asks the question without hindsight: the forecast chosen once for all homes on the first half of the days, scored on the second half.

The table shows the household meters of [WPuQ](https://doi.org/10.5281/zenodo.5642902), single-family homes in Lower Saxony (CC BY 4.0), without the four homes whose meter sits behind a PV system and without homes metered for less than 40 % of the year. The model was chosen on 2019; 2020 is the check.

| Year | Homes | ems beats the best baseline | WIS against the best baseline | WIS against the 28-day climatology, second half of the year |
|---|---|---|---|---|
| 2019 | 32 | 28 | 0.976 | 0.981 |
| 2020 | 29 | 27 | 0.983 | 0.983 |

The best baseline is picked per home in hindsight, which no gateway could do. Where ems loses to it, it loses by about 2 % at most.

### How the replay reads the files

The benchmark's files hold kW in columns named `…_watth_value`, and their timestamps carry no time zone. The report's second line states how each was read:

- **Unit.** The PV peak is compared with the inverter's AC limit (DC capacity divided by `dc_ac_size_ratio`). A peak up to 1.1 × the limit is kW. A peak between 0.2 and 1.1 times 250 × the limit is Wh per quarter hour, since one kW held for a quarter hour is 250 Wh. Anything else is refused with both readings named. `--series-unit kw|wh` states the unit instead.
- **UTC offset.** The mean PV day is fitted against the clear-sky day at the file's coordinates and rounded to the nearest half hour. The California files fit at −08:14 and read as −08:00, Pacific standard time. A `--utc-offset` more than 90 minutes from the fit is refused unless `--trust-offset` is also given.

A gap, a duplicate, a negative or non-finite value, a quoted field, a file above 64 MiB or a span above 400 days is refused with its row. The replay never fills a value in.

### What the benchmark does not cover

- **The guard.** A benchmark house has no § 14a limit, fuse or device envelope. Its topology flags (`grid2ess`, `pv2grid`, `ess2grid`) bound the plan and the executed quarter hour, and the report counts each quarter hour where execution cut the plan.
- **`final_soc`.** ems values the energy left at the end of its horizon instead; the report gives the closing state of charge.
- **Separate charge and discharge efficiencies.** The simulator applies their geometric mean in both directions, so the round trip is exact.

## Replay a building handover

The building gateway `bemsd` serves a read-only replay of a synthetic office building with two OCPP 1.6J charging stations. Run `cargo run -p bemsd -- demo` and open [the simulated Westgebäude](http://127.0.0.1:8081/). The handover page, in German, shows grid headroom, PV, shared loads and the last charging reduction.

Each station first draws 14 kW and receives a 12 kW limit, 24 kW for the bank. Open **Nachweis je Ladestation** and choose a case; reloading keeps the selected case.

| Case | What it shows |
|---|---|
| `?case=stale-charger` | Both stations accepted the profile, but West-02 has no aligned reading, so the bank total is unknown. |
| `?case=idle-station` | West-02 reports 0 kW. Both readings count, and the bank total can be calculated. |
| `?case=above-request` | Each station draws 1 kW above its limit after ramp-down: 26 kW at 09:12:15 against the 24 kW request. The 24 kW snapshot at 09:15 belongs to a later observation. |
| [`?case=delayed-arrival&moment=deadline`](http://127.0.0.1:8081/?case=delayed-arrival&moment=deadline) | At 09:12:15 one station's reading is still missing. Advance to the handover to see when it arrived and what it confirms; step back to the original uncertainty. |
| *Bestätigung fehlt* | The same request with its final meter sample missing. |

### When a charger reconnects

In **Beispielfall wechseln**, choose **West-02 nach Verbindungsabbruch**. At the deadline West-01 reports 12 kW and West-02 is disconnected. Follow **Weiter**: West-02 reconnects and resends a reading from before the loss, so the bank total stays unknown until the 09:13:30 MEZ samples arrive. The stations then report 12 and 14 kW, 2 kW above the original request. **Zurück** restores the evidence available at the selected instant.

### Check the heating reserve

With the building demo running, open [Heizreserve](http://127.0.0.1:8081/comfort). BACnet/IP and KNX are the building-automation networks the sensors use. Analog Input 1 reports 21.5 °C over BACnet/IP.

- While the point is healthy, the two stations can share 24 kW.
- A sensor fault at the same temperature keeps 6 kW back for heating.
- When the point goes silent, the last good reading stays visible with its age.

Compare the requested ceiling with the independently received station readings in each case. The 24 kW budget and 6 kW reserve are inputs to this fixture.

In the sensor-fault case, open **KNX-Zähler am Ladeabgang vergleichen**. A separate virtual feeder meter sends signed watts on group `2/1/3` (DPT 14.056) over loopback UDP. All three alternatives use the same 18 kW station total. A 22 kW feeder reading shows a 4 kW excess. A telegram received three seconds before the station deadline is too old to compare: the rehearsal allows 100 W of difference and at most two seconds of receipt age.

## Control a rented building

A Mietshaus has one connection and many devices: here a 9 kW heat pump, six tenants' 11 kW wallboxes over OCPP 1.6J and a 30 kWp roof. Run:

```sh
cargo run -p bemsd -- building          # the journal, for a person
cargo run -p bemsd -- building --json   # the day as one JSON document
```

The network operator dims the connection from 18:00 to 20:00 to the EMS minimum for the building's seven controllable devices, 18.06 kW [BK6-22-300 A1 4.5.2]. The guard that runs every household splits it each minute:

- A wallbox runs at its 6 A floor or not at all. When the budget cannot hold every running wallbox, the tenant priority from the tenancy agreement decides who waits; the heat pump takes what the floors leave.
- Each wallbox limit goes out as a `ChargePointMaxProfile` in watts to a station admitted by its own password, made for the run.
- A station that does not confirm its profile is no longer commanded: the guard counts its measured draw, or its nameplate without a reading, before sharing the rest. A reading that is not a number is no reading.

```text
§ 14a instruction 18:00–20:00: 18.1 kW at the connection, the EMS minimum for its devices; the devices drew at most 18.1 kW
00:00  wallbox-6      11.0 kW  profile not confirmed: counted at its nameplate
18:00  waermepumpe     1.5 kW  § 14a EnWG limit
18:00  wallbox-2       5.6 kW  § 14a EnWG limit
18:38  wallbox-1       4.5 kW  § 14a EnWG limit
```

The journal records every limit each device received, with its time, value, reason and whether the device confirmed it. It names devices by id and never tenants. The day runs on a logical clock, so the journal is the same on every run.

## Compare community allocations

An energy-sharing community divides its members' generation each quarter hour by an agreed allocation key ([§ 42c EnWG explained](@/docs/background.md#ss-42c-enwg-sharing-with-the-neighbours)). Run:

```sh
cargo run -p bemsd -- community --viewer coordinator
```

Open [the allocation replay](http://127.0.0.1:8083/) and sign in with the login printed in the terminal.

1. Compare the two keys on 10 kWh of supply. The static key leaves 3 kWh undistributed; the cascading key assigns those 3 kWh to the member with unmet demand.
2. Switch to the second 02:00 interval of the autumn clock change and check its UTC offset.
3. With a member reading missing, the coordinator sees incomplete coverage and the final allocation is withheld.
4. Select **Welche Messung entscheidet?** and reveal meter A or B with the keyboard. The page shows what that single reading establishes, and withholds final shares until both meters are measured. Back and reload restore the selected evidence.

Restart with `--viewer member-a` and the new login to see one member's own share. The other viewers are `member-b` and `former-member`.

## Replay an industrial shift

The industrial gateway `cemsd` serves a replay of a plant whose quarter-hour mean import decides its demand charge. For a five-minute version in the browser, try the [peak challenge](@/peak-challenge.md); it uses the same meter trace. The local demo adds stale meter readings, uncertain battery capacity and the repeated clock hour.

Run `cargo run -p cemsd -- demo` and open [the industrial shift replay](http://127.0.0.1:8082/).

| Battery dispatch | Quarter-hour mean |
|---|---:|
| 02:55 UTC+2 | 1,100 kW |
| 02:57 UTC+2 | 1,116 kW |
| None (original close at 02:00 UTC+1) | 1,140 kW |

The 120 kW battery holds the mean to 1,100 kW only if dispatched early. Reveal the unmodified meter trace to see the original close. The battery alternative uses a synthetic fixed annual demand rate. The same figures are at `/v1/demo/industrial?moment=delayed`.

## Check a shift against its meter

```sh
cargo run -p cemsd -- reconcile crates/ems-sim/fixtures/shift-trace.json
cargo run -p cemsd -- reconcile --format html crates/ems-sim/fixtures/shift-trace.json > review.html
```

The command compares a cumulative import register with the closed quarter-hour energy of the billing meter for one delivery point. Supply whole Wh, explicit UTC offsets and a tolerance in Wh; each closed reading uses its interval start. Export the latest corrected values before running. The example crosses the repeated autumn clock hour, and its two differences are 0 Wh and +1 Wh (register minus closed meter).

Open `review.html` offline. **Go to first exception** jumps to the affected quarter and **Next exception** skips matching intervals. Each quarter shows both readings, the signed difference and its Berlin offset.

| Outcome | Result |
|---|---|
| All quarters within tolerance | Coverage and the largest difference on the terminal; the JSON report on stdout |
| Missing boundary, decreasing register, missing closed interval or excessive difference | Nonzero exit, with the interval report |
| Conflicting duplicates or malformed input | Diagnostic on stderr |

Input files are limited to 4 MiB and the window to 31 days. To capture the register from a live OPC UA server, see [Commission an industrial OPC UA meter](@/docs/devices.md#commission-an-industrial-opc-ua-meter).

## Replay an aggregator request

OpenADR is the demand-response protocol between an aggregator's server (VTN) and a site's client (VEN). This optional simulation uses OpenADR 3 (1.1.0):

```sh
cargo run --locked -p cemsd --features openadr -- openadr
cargo run --locked -p cemsd --features openadr -- openadr --cancel-before-dispatch --json
```

The first command starts a temporary aggregator and site client on loopback. The aggregator requests a **1,100 kW mean over one quarter hour**, using the private payload `EMS_QUARTER_MEAN_LIMIT` in `KW`; an instantaneous import ceiling would be a different constraint. Starting the battery early projects 1,100 kW and waiting projects 1,116 kW. The recorded interval contains 285 kWh, or 1,140 kW on average, and only that recorded energy goes into the usage report. The second command withdraws the event before dispatch. Add `--json` to either run for a machine-readable receipt.
