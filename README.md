<h1 align="center">⚡ ems</h1>

<p align="center">
  <strong>An open-source energy manager for homes, buildings and industrial sites on the German grid, written in Rust.</strong>
</p>

<p align="center">
  <a href="https://hupe1980.github.io/ems"><img alt="Documentation" src="https://img.shields.io/badge/docs-hupe1980.github.io%2Fems-blue"></a>
  <a href="https://github.com/hupe1980/ems/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/hupe1980/ems/actions/workflows/ci.yml/badge.svg"></a>
  <a href="#-licence"><img alt="Licence" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.99+-orange?logo=rust">
  <img alt="Status" src="https://img.shields.io/badge/status-experimental-orange">
</p>

> **Experimental, pre-1.0.** APIs and configuration can change between releases. The household gateway has no EEBUS certification. Test with your counterparties before production use.

ems plans and controls batteries, EV chargers, heat pumps, hot water and PV within the limits the German grid sets. Under § 14a EnWG the network operator may reduce the grid draw of controllable devices to a guaranteed minimum, and § 9 EEG limits what a PV system feeds in. ems enforces both locally, so the house is never worse off when the cloud is gone.

## What it does

- **Guards the connection.** A deterministic guard enforces § 14a and § 9 EEG limits, fuses and device ratings on every control tick. Nothing a plan, forecast or fleet service says can widen it.
- **Plans the day.** A quarter-hour optimiser schedules storage, charging and heating against prices, forecasts and deadlines, and replans as measurements change.
- **Speaks the devices' protocols.** SunSpec over Modbus TCP and RTU, EEBUS LPC/LPP for the network operator's control box and LPC for heat pumps, S2, OCPP 1.6J, M-Bus heat meters, OPC UA meters and OpenADR 3.
- **Prices and proves.** Wholesale prices, grid fees, levies and taxes per quarter hour, and a two-year record of every § 14a limit and how the site responded.
- **Runs a fleet.** Seven fleet services for prices, weather, enrolment, history, reporting, a household portal and an operator desk. An advisory agent can read and propose; it never sets a device.
- **Tests other energy managers.** [`emstest`](tools/emstest/README.md) puts a simulated household and a § 14a control box on the wire for any HEMS, from pytest.

## Quick start

Try the [peak challenge](https://hupe1980.github.io/ems/peak-challenge/) or the [household solar simulator](https://hupe1980.github.io/ems/solar-charging/) in your browser. To run the edge systems locally, use Rust 1.99 from the workspace root. Building `hemsd` also needs CMake, a C++ compiler for HiGHS, and libclang (the C interface, e.g. `libclang-dev` on Debian/Ubuntu) for the bindgen step in `highs-sys`. Set `LIBCLANG_PATH` if bindgen cannot find it automatically.

| System | What you can try | Local demo |
|---|---|---|
| [Household · hemsd](services/hemsd) | A home battery, EV, heat pump and hot water managed within grid limits. | `cargo run -p hemsd -- demo` · [8080](http://127.0.0.1:8080/) |
| [Building · bemsd](services/bemsd) | A Mietshaus sharing a § 14a limit between a heat pump and six tenants' wallboxes over OCPP, a BACnet zone sensor reserving heating capacity, and community allocation keys. Synthetic data. | `cargo run -p bemsd -- demo` · [8081](http://127.0.0.1:8081/) |
| [Industrial · cemsd](services/cemsd) | An OPC UA import meter commissioned offline, closed quarters reviewed, battery start times compared and an OpenADR request rehearsed. | `cargo run -p cemsd -- demo` · [8082](http://127.0.0.1:8082/) |

<p align="center">
  <img src="site/static/screens/now-reduced.png" width="240" alt="Now: the network operator is reducing the connection, and the battery carries the house">
  <img src="site/static/screens/plan.png" width="240" alt="Plan: the next two days, cheap windows in green">
  <img src="site/static/screens/day.png" width="240" alt="Day: the household electricity bill and its service comparison">
</p>
<p align="center"><a href="site/static/media/walkthrough.mp4">▶ Household demo walkthrough</a></p>

Simulate a household with the `house` feature: `cargo run -p hemsd --features house -- winter-day` replays a winter day against its hot-water target, EV departure and closing battery charge, and `-- ev-departure` compares outlet delivery with whole-house import during a charger interruption. [Simulation guide](https://hupe1980.github.io/ems/docs/simulation/)

## Run a household gateway

For a new installation, start the gateway with an empty or missing configuration file:

```sh
cargo run -p hemsd -- run --config house.toml
```

Open the address the gateway prints and sign in with its access code. Enter the address of the connection meter or hybrid inverter: Setup recognises SunSpec devices and [profiled inverters](https://hupe1980.github.io/ems/docs/devices/#read-a-hybrid-inverter-through-a-profile) and shows what they measure before you activate anything. Setup also commissions [RS-485 grid meters](https://hupe1980.github.io/ems/docs/devices/#commission-a-serial-grid-meter) and [wired M-Bus heat meters](https://hupe1980.github.io/ems/docs/devices/#read-a-wired-heat-meter).

For a prepared installation, start from the [example configuration](services/hemsd/hemsd.example.toml), check it, then run it:

```sh
cargo run -p hemsd -- run --check --config /etc/hems/hemsd.toml
cargo run -p hemsd -- run --config /etc/hems/hemsd.toml
```

`hemsd doctor --config /etc/hems/hemsd.toml` checks device responses and pairing on a running gateway. [Installation guide](https://hupe1980.github.io/ems/docs/getting-started/) · [Household UI](https://hupe1980.github.io/ems/docs/household/) · [hemsd](services/hemsd/README.md)

## Test a HEMS from Python

`pip install emstest` gives any home energy manager a household to manage: a PV inverter, a battery and the grid connection meter over SunSpec Modbus TCP, and above it a § 14a control box (Steuerbox) that sends limits over EEBUS LPC. pytest fixtures change the sun and the load, and a failed assertion shows the evidence. `just emstest-ems` points it at ems's own gateway, and `just emstest-peer evcc` or `jeebus` at another HEMS. [Testing with emstest](https://hupe1980.github.io/ems/docs/emstest/) · [Interoperability](https://hupe1980.github.io/ems/docs/interop/) · [Package](tools/emstest/README.md)

## Replace a part

Every port is a published contract. `just interfaces` (Docker Buildx, Python 3.11+) builds the gateway and tariff images, tests all four ports on a private network and writes the image digests to `target/interfaces/evidence.json`. The same probe qualifies another implementation from its gateway and tariff URLs. [Port matrix](https://hupe1980.github.io/ems/docs/api/#verify-a-replacement) · [Platform declaration](platform.toml) · [Event schemas](schemas/events)

Gateway-to-fleet reports are signed with the Standard Webhooks SDK, one key per household. [Signing keys](https://hupe1980.github.io/ems/docs/security/#secrets-and-transport)

## Workspace

| Part | Where | Guide |
|---|---|---|
| Domain crates: grid rules, tariffs, forecasting, optimiser, devices, drivers, real-time control, simulation | [crates](crates), on crates.io | [Architecture](https://hupe1980.github.io/ems/docs/architecture/) |
| Event catalogue and daemon shell | [`ems-events`](crates/ems-events/README.md), [`ems-service`](crates/ems-service/README.md), on crates.io | [Write your own service](https://hupe1980.github.io/ems/docs/service-shell/) |
| Edge systems | [hemsd](services/hemsd), [bemsd](services/bemsd), [cemsd](services/cemsd) | [Getting started](https://hupe1980.github.io/ems/docs/getting-started/) |
| Fleet services | [services](services), with the [operator desk](services/fleetd/README.md#operator-desk), the [household portal](services/portald/README.md) and [OIDC sign-in](deploy/oidc/README.md) | [Fleet services](https://hupe1980.github.io/ems/docs/services/) |
| Tools | [emstest](tools/emstest), [replacement kit](tools/conformance), [browser simulations](tools/ems-wasm) | [API](https://hupe1980.github.io/ems/docs/api/) |

Build the documentation site with `just site-build` (Rust via rustup, Node, Python 3.11+ and Zola) and preview it with `just site`.

## ✅ Quality

1 797 tests. `just ci` runs formatting, Clippy with warnings as errors, a purity
check that keeps clocks and sockets out of the domain crates, the whole suite,
the workspace guards, `cargo-deny` and the docs. Workspace guards include:

- `check-citations` — 476 citations across five document families, all 476 of them against an index of primary sources.
- `check-wire` — the 172 quantities and instants, each of which becomes money or evidence, say how they travel.
- `check-deps-used` — 343 declared dependencies, every one reached from source.
- `check-actions` — every GitHub Action pinned by commit.

Regulatory citations identify a decision, annex and clause, for example `[BK6-22-300 A1 4.5.2]`. The [threat model](THREAT_MODEL.md) describes trust boundaries and deployment assumptions; report vulnerabilities as [SECURITY.md](SECURITY.md) describes.

## Part of the Open Utility Stack

ems is the behind-the-meter energy-management platform of the [Open Utility Stack](https://hupe1980.github.io/open-utility-stack/), open source for energy, e-mobility and telco. Its services are a reference implementation: run them as they are, or build your own on `ems-events`, `ems-service` and the domain crates. It follows the stack's event conventions, so any system that does the same can work beside it. [Platforms](https://hupe1980.github.io/open-utility-stack/docs/platforms/) · [Contracts](https://hupe1980.github.io/open-utility-stack/docs/contracts/)

## 📄 Licence

MIT OR Apache-2.0, at your option.

ems is not affiliated with the Bundesnetzagentur, the BDEW, the EEBus Initiative
or the VDE. Regulatory documents are cited, never redistributed.
