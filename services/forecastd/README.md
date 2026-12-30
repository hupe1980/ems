# forecastd

The fleet's weather service: quarter-hourly irradiance and temperature by location, fetched from configured upstream weather models and served to the household gateways. It does not forecast a household's production; each gateway applies its own PV model and the correction it learns from its own roof.

| Endpoint | Result |
|---|---|
| `GET /v1/weather/{location}` | irradiance and temperature, quarter-hourly |
| `GET /v1/production/{location}?kwp=9.8` | the geometric model applied to a nameplate, without any roof's learned correction |
| `/mcp` | locations, weather and modelled production for an agent, when `[mcp]` is enabled |
| `GET /livez`, `/readyz`, `/version`, `/metrics` | health, build and metrics, on `[service].operations` when set |

Readiness measures coverage of the requested horizon. Configure upstream locations and polling in [forecastd.example.toml](forecastd.example.toml). [Fleet services guide](https://hupe1980.github.io/ems/docs/services/)

## Licence

MIT OR Apache-2.0
