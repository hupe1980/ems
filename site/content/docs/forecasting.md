+++
title = "Household energy forecasts"
description = "How ems forecasts rooftop PV output and household demand per quarter hour, learns from the meter, and scores forecasts with bias, MAE, coverage and CRPS."
weight = 9

[extra]
group = "Control and metering"
+++

The ems gateway forecasts each quarter hour of rooftop solar production, household demand, car availability and building temperature for the next two days, so the planner can decide tonight what to do with tomorrow's sun. It combines a weather forecast and the roof's geometry with the household's own meter history, and it gives each forecast as a band of plausible outcomes rather than one number. A wide band means that committing a battery or a car to the median alone carries more risk.

| Input | How the gateway estimates it |
|---|---|
| Rooftop PV | Solar geometry, irradiance, panel orientation and temperature, inverter conversion and clipping, then a correction learned from the local roof |
| Household load | The last eight weeks of quarter hours, by recency and by day type, with a prior for sparse observations |
| Car availability | Arrival, departure and charge from weekday session history, superseded by fresh device observations |
| Building temperature | A thermal model fitted to informative periods with indoor and outdoor temperature and heating data |

Weather comes from `forecastd`, the fleet weather service; the gateway models its own roof. [Fleet services](@/docs/services.md).

## Solar production and roof performance

Describe the roof as its inverter and each plane of modules behind it, one to four planes:

```toml
[site]
pv_ac_kw = 8.0
pv_planes = [{ kwp = 6.0, tilt_deg = 15.0, azimuth_deg = 90.0 },
             { kwp = 6.0, tilt_deg = 15.0, azimuth_deg = 270.0 }]
```

Tilt is 0° for flat and 90° for vertical; azimuth runs clockwise from north (90° east, 180° south, 270° west). The orientation decides when the roof produces: an east–west roof has two shoulders where a south roof has one midday peak, and the learned correction cannot turn one shape into the other. The planes share the inverter, so the plant clips on their sum.

The model, from the [renewables](https://crates.io/crates/renewables) crate, chains:

- NREL's solar position algorithm with refraction, averaged over each quarter hour;
- the DIRINT split of irradiance into beam and diffuse light;
- Perez transposition onto each plane;
- Faiman cell temperature;
- the PVWatts losses and inverter curve.

An inverter loses proportionally more power at low load and clips above its AC rating; both matter on a small roof around dawn and on clear summer days. On top of the model the gateway learns a multiplicative correction by local hour, so regular morning shading lowers the forecast for that part of the day.

### Correcting for today's clouds

The learned correction describes the average day; on an overcast morning it still expects a clear afternoon. For the next few hours the gateway also uses the roof's clear-sky index, the ratio of what the roof produced in the last hour to what the model predicted:

- each re-plan weights the index fully for the next quarter hour, fading to the learned correction with a time constant of two hours;
- after a night or more than an hour without a reading, the learned correction is used alone;
- readings where the model predicts less than 100 W, as at dawn, are ignored;
- the index is capped at 1.5 times the model.

### Detecting a loss in roof performance

A slower monitor compares recent roof performance with a longer baseline, which can reveal a persistent loss, such as soiling or a failed string, that the adaptive correction has already absorbed. Its irradiance is modelled, not measured, so treat a change as a reason to inspect the installation. An instrumented performance assessment needs an independent irradiance sensor and meter.

## Household demand

The gateway keeps the household's last eight weeks of quarter hours and forecasts from two views of them, averaged:

- every day of the last four weeks, which has many samples and follows the season;
- days of the same type (workday, Saturday, Sunday or public holiday) from all eight weeks, which knows that a Sunday lunch is not a Tuesday's.

Each view pools the two quarter hours before and after, because nobody boils a kettle at the same minute every day.

Some changes are faster than that: a family returns from holiday, or a dryer runs for weeks. The gateway scores its forecast on every finished day against a second one built from the last four days alone, and plans with whichever was better over the last two weeks.

On 61 metered home-years from Lower Saxony, this beat the best simple baseline of each home in 55. [How it was measured](@/docs/simulation.md#score-the-forecast-on-metered-homes).

## The first evening

A new gateway has no history, so it estimates household demand from a synthetic load shape with morning and evening peaks on the local public-holiday calendar (`bundesland`). Scale it by setting annual appliance consumption, excluding heat pump, EV charging and battery:

```toml
[site]
household_kwh_per_year = 3500
```

Without that figure, the gateway scales the shape from a bounded current meter reading, then fits it to the household once all 96 quarter hours of a day type have readings. After four observations of a given quarter hour and day type, measured history alone supplies the forecast for that cell. Learning survives restarts.

## Reading forecast quality

The Day and Month views compare forecasts with observed outcomes wherever enough measurements cover the quarter hour; incomplete PV or connection-meter coverage leaves the interval unscored. For solar production, the simulation reports the number of daylight slots alongside the score, so predictable darkness cannot inflate apparent accuracy.

| Metric | What it tells you |
|---|---|
| Bias | Whether a forecast systematically runs high or low |
| Mean absolute error | Typical size of the error, in the measured unit |
| Coverage | Share of outcomes inside the stated prediction band |
| CRPS | Continuous ranked probability score: the error of the whole predicted distribution, in the measured unit. Lower is better |

The quarter hours of one day share weather and occupancy, so they are not independent samples. Judge calibration across several independent days or seeded episodes. A simulated score describes those scenarios only; a field evaluation needs held-out measurements from the installation.

## Reproduce a comparison

```sh
cargo run -p hemsd -- simulate --day winter
cargo run -p hemsd -- simulate --day winter --perfect-foresight
cargo run -p hemsd -- backtest --day summer --days 20
```

The first two runs use the same simulated weather and household; `--perfect-foresight` hands the planner the realised inputs. The cost difference is what forecast error costs, and the unmanaged baseline must be identical in both. `backtest` scores the forecast band across 20 independent weather realisations. [Simulation and evaluation](@/docs/simulation.md#one-day-cannot-answer-some-questions).

To score the household load forecast on your own meter's record, beside simple baselines, use `hemsd forecast-score`. [Score the forecast on metered homes](@/docs/simulation.md#score-the-forecast-on-metered-homes).
