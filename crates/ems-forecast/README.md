# ems-forecast

Forecasts rooftop PV, household demand and EV charging sessions from weather, site characteristics and local observations. The crate does no I/O: weather arrives as parsed series, and observation times are supplied explicitly, so a forecast replays offline.

| Model | Inputs and behaviour |
|---|---|
| PV | `PvPlant`: one inverter and one to four planes on the [`renewables`](https://docs.rs/renewables) forecast chain (NREL SPA as the quarter-hour mean, DIRINT, Perez, Faiman, PVWatts). An east–west plant clips on the sum of its planes. Apply cloud cover and a correction learned from measured production by local hour. `Nowcast` moves the next hours towards the clear-sky index of the last hour, fading back to the learned correction over two hours. |
| Load | Start with a synthetic morning and evening demand profile scaled to the household. As observations accumulate, forecast from the last 28 days blended with days of the same type over eight weeks, or from the last four days, whichever was closer over the last fourteen scored days. |
| EV | Estimate arrival, departure and required charge by weekday. Sparse session history yields no estimate. |
| Building | Fit a thermal model to indoor temperature, outdoor temperature and heat input. A record with too little variation cannot identify the response. |

Use coverage, bias, MAE and CRPS to score a forecast. PV scoring uses daylight samples. Calibration tracks independent days separately from individual quarter hours so a single well-predicted day cannot establish reliability.

[API reference](https://docs.rs/ems-forecast) · [Guide](https://hupe1980.github.io/ems/docs/forecasting/)

## Licence

MIT OR Apache-2.0
