+++
title = "Fleet services"
description = "The ems fleet daemons for prices, weather, meter history, settlement, gateway enrolment, operator monitoring and household portals, with routes and setup."
weight = 15

[extra]
group = "Integration and operations"
+++

The ems fleet services supply market data, keep records and give operators and households a view across many gateways. None of them is required for control: a household gateway (`hemsd`) enforces its § 14a and § 9 EEG limits without a fleet connection. Install only the services for the data you need to supply, keep or aggregate. Each ships an example configuration in its directory under [`services/`](https://github.com/hupe1980/ems/tree/main/services).

| Service | Use it for | Scope |
|---|---|---|
| `tariffd` | Day-ahead prices, carbon intensity and published Modul 3 network charge windows | Public market inputs |
| `forecastd` | Quarter-hour weather and a production estimate for a configured location | Weather for a configured location |
| `histd` | Meter registers, grid-control evidence, settlement and erasure | One authorised household site |
| `fleetd` | Enrolment, offered and running configuration, signed releases and the operator desk | The operator credential's tenant |
| `portald` | Household energy history and charging receipts | The signed-in household |
| `obsd` | Signed day reports, forecast quality and operating incidents | Authorised reporting site or operator |
| `agentd` | Advisory reviews across permitted services | Proposals for review |

## `tariffd` — the price stack

`tariffd` serves the market prices a gateway plans against. Use `GET /v1/prices` for a time window and `GET /v1/prices/coverage` to see how much of it is priced. Carbon intensity is at `/v1/carbon`, and operator-specific Modul 3 windows are at `/v1/modul3` and `/v1/modul3/{netzbetreiber}`. The gateway combines these inputs with its own retail contract. A missing wholesale price and a price of zero lead to different settlement outcomes, so the service never reports one as the other.

Run `tariffd check --config tariffd.toml` to query every configured source once and see what each answers. [Sources and tokens](@/docs/tariffs.md#market-sources-and-units).

## `forecastd` — weather and production forecasts

`forecastd` serves quarter-hour weather at `/v1/weather/{location}` and a production estimate at `/v1/production/{location}`. The household gateway requests only the weather and models its own array from the site's orientation, installed inverter capacity and local measurements. [Household forecasts](@/docs/forecasting.md).

## Site history and settlement

`histd` is the historian: it stores § 14a grid events and quarter-hour meter registers for each site, separately. A site credential can write only the site it represents.

| Route | Answers |
|---|---|
| `GET /v1/sites/{site}/quarter-hours` | The registers received |
| `GET /v1/sites/{site}/nachweis` | Control evidence: when a reduction arrived and what the gateway observed |
| `GET /v1/sites/{site}/mispel` | Settlement over a billing period under the site's declared method |
| `POST /v1/sites/{site}/erasure` | Erase the household's record |

Settlement needs the site's declared method, complete quantities and the applicable prices. Measured energy is kept when price data is missing. A MiSpeL settlement with missing quarter hours is refused with HTTP 422. [Grid rules](@/docs/grid-rules.md).

### Late corrections and reproducible settlements

A register carries three times: the start of its measurement interval, the gateway's revision time (`recorded_at` in the POST body) and the time the historian accepted it. When a gateway reconnects and sends a late correction, the current settlement changes. To retrieve the same register versions later, save the settlement's `as_of` value and pass it back. Every response states the cutoff it used, including the first one. An omitted or future cutoff uses the database clock.

Retry a lost acknowledgement with the original revision time. HTTP 409 means that revision already exists with different values, and the whole batch is refused. [Historian README](https://github.com/hupe1980/ems/tree/main/services/histd).

### Register storage

Configure `[register_meters.<site>]` with the market location (`malo`) and the responsible market participant (`operator`) before the first submission. For that site, `histd` keeps registers in MeterStore's PostgreSQL hot tier for ingestion, settlement and historical exports. The historian stamps each accepted revision: a correction becomes visible at the time it was received, and earlier exports keep their original values. Verify locally with `just histd-registers`.

### Erase a household

An operator erases a household's record with `POST /v1/sites/{site}/erasure`, which requires the `hems.erasure.write` capability. The historian deletes the household's quarter hours and registers, keeps the § 14a control events until their retention expires, and answers with an `erasure@1` notice that says so. Configured subscribers receive the notice as a signed CloudEvent. Erasures are also written to a journal outside the database and replayed on every start, so restoring a backup does not bring an erased household back. [Erase a household](https://github.com/hupe1980/ems/tree/main/services/histd#erase-a-household).

## Fleet administration and monitoring

`fleetd` enrols gateways and keeps two configurations apart: the one it offers a gateway and the one the gateway reports as running. Operators work in its desk at `/desk`.

Sign in with your organisation account (see [Household portal](#household-portal) for how sign-in is deployed). Filter to sites needing attention or search by site name; the desk link keeps the search, status and page, so a colleague with access sees the same view. Expand a site and choose **Feeder reading age**, **Report age** or **Delivery delay**. Each point is one check-in at its UTC send time, and squares mark stale readings. A rising feeder age with a steady delivery delay points to a meter that stopped updating while the gateway kept reporting. The desk keeps the latest 32 check-ins per site.

`fleetd` distributes signed release manifests; install the release itself through the installer or the operating system. [Trust and updates](@/docs/security.md#release-verification).

<a href="../../screens/operator-desk.png"><img src="../../screens/operator-desk.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Operator desk showing a feeder reading growing stale across successive gateway check-ins"></a>

### Investigate meter history

Open **Metered energy**, choose the date the period ends and select 1, 7, 30 or 90 days. Each bar is one quarter hour of grid exchange: import above zero, export below. Drag across a week to zoom, or use **Peak import** and **Zoom to day**. The cursor reads both directions in kWh.

<a href="../../screens/meter-history.png"><img src="../../screens/meter-history.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Thirty days of grid exchange with gaps in the final week and the exact reading at the highest import"></a>

Choose **First gap** to find a missing reading, and **Open meter day** to bring the selected quarter into focus. Use the arrow keys to step through adjacent readings, or open the table for exact kWh and Berlin times with their UTC offset. **Return to range** restores the earlier zoom and quarter.

<a href="../../screens/metered-energy.png"><img src="../../screens/metered-energy.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Operator meter day with directional import and export bars and a gap in the morning readings"></a>

### Day reports and fleet summaries

`obsd` accepts a household's day report only with a valid signature. The report names its household by the gateway's `[site] id`, which must be the site the signing key belongs to. Fleet summaries keep outcome counts next to averages, because a single missed reduction needs investigating even when the fleet-wide average looks good. Coverage and missing quantities decide which sites count towards a cost or forecast metric. [Agents and MCP](@/docs/agents.md).

### Review a gateway update rehearsal

Run `just canary-trial` to rehearse an update on a disposable fleet of 100 simulated gateways. The operator desk shows the selected canary, its verified candidate and the build that reported ready after restart. A readiness report expires after 120 seconds. While the canary is a healthy gateway still running the previous build, the next simulated site stays on hold.

<a href="../../screens/update-rehearsal.png"><img src="../../screens/update-rehearsal.png" width="800" style="max-width:100%;height:auto" loading="lazy" alt="Operator desk showing the candidate digest, running build and readiness of a simulated gateway"></a>

## Household portal

`portald` shows a household its own energy history and charging receipts at `/portal`. Households sign in with their own account. In production, `/portal` and `/desk` sit behind an OAuth2 Proxy that handles OpenID Connect (OIDC) sign-in and maps each verified identity to a household or operator credential, so the browser never holds an API token. [Configure browser sign-in](https://github.com/hupe1980/ems/tree/main/deploy/oidc).

Choose **Grid import**, **Grid export** or **Generation** and a 7- or 30-day period ending on the latest report. Select a date for its reading, or jump to the highest reported day or the latest gap. The scale stays fixed when you switch measures within a period. **No report** marks a missing day. Open **Daily readings** for the underlying kWh values.

### Household departure receipt

The receipt compares what a household asked for with what the car received. In the reference household the request is 6.00 kWh; when the outlet closes at 4.75 kWh delivered, the portal shows **1.25 kWh short**. Expand **Outlet meter readings** for the start, reconnection and departure registers, or download the receipt as JSON. If the departure reading is missing, the receipt shows what was confirmed at reconnection. [Rehearse a departure](https://github.com/hupe1980/ems/tree/main/services/portald).

<a href="../../screens/household-portal.png"><img src="../../screens/household-portal.png" width="560" style="max-width:100%;height:auto" loading="lazy" alt="Household portal showing a week of energy history and a charging receipt 1.25 kWh short"></a>

## Run the fleet locally

```sh
just fleet-demo
```

The demo starts a disposable PostgreSQL container and the `obsd` collector on loopback, generates a household signing key and submits a signed day from the gateway simulator. It checks that the household appears in the fleet view and removes the database on exit.

For a persistent installation, start each daemon from its example configuration and configure its store and credentials. Secret references such as `env:EMS_OBSD_SECRET_REFERENCE_HOUSEHOLD` name an environment variable the process reads at start-up. [Secrets and transport](@/docs/security.md#secrets-and-transport).

## Health probes and metrics

Every fleet daemon serves `/livez` to detect a stalled process, `/readyz` to check its dependencies and `/metrics` for the `ems_` Prometheus series. Set `[service].operations` to serve them on a separate listener (the examples use the API port plus one); the public port then does not answer them. A live process can still refuse requests while its database is unavailable, which `/readyz` reports. [Writing a service on the shell](@/docs/service-shell.md#health-probes).
