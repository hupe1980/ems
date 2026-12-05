# ems-forecast

Forecasts rooftop PV, household demand and EV charging sessions from weather, site characteristics and local observations. Supply the observation times explicitly to replay a forecast offline.

| Model | Inputs and behaviour |
|---|---|
| PV | `PvPlant`: one inverter and one to four planes on renewables' forecast chain (NREL SPA as the quarter-hour mean, Erbs, Perez, Faiman, PVWatts). An east–west plant clips on the sum of its planes. Apply cloud cover and a correction learned from measured production by local hour. `Nowcast` moves the next hours towards the clear-sky index of the last hour, fading back to the learned correction over two hours. |
| Load | Start with a synthetic morning and evening demand profile scaled to the household. As observations accumulate, replace the prior with empirical demand by slot and day type. |
| EV | Estimate arrival, departure and required charge by weekday. Sparse session history yields no estimate. |
| Building | Fit a thermal model to indoor temperature, outdoor temperature and heat input. A record with too little variation cannot identify the response. |

Use coverage, bias, MAE and CRPS to score a forecast. PV scoring uses daylight samples. Calibration tracks independent days separately from individual quarter hours so a single well-predicted day cannot establish reliability.

[API reference](https://docs.rs/ems-forecast) · [Guide](https://hupe1980.github.io/ems/docs/forecasting/)

## License

MIT OR Apache-2.0
