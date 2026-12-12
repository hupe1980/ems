<h1 align="center">⚡ ems</h1>

<p align="center">
  <strong>Energy management for homes, buildings and industrial sites on the German grid.</strong>
</p>

<p align="center">
  <a href="https://hupe1980.github.io/ems"><img alt="Documentation" src="https://img.shields.io/badge/docs-hupe1980.github.io%2Fems-blue"></a>
  <a href="https://github.com/hupe1980/ems/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/hupe1980/ems/actions/workflows/ci.yml/badge.svg"></a>
  <a href="#-licence"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.99+-orange?logo=rust">
  <img alt="Status" src="https://img.shields.io/badge/status-pre--alpha-orange">
</p>

> **Experimental.** These are pre-1.0 releases. APIs can change. Test with your counterparties before production use.

Try the [five-minute peak challenge](https://hupe1980.github.io/ems/peak-challenge/) in your browser. Choose when to start a battery, then check your projection against the original meter close.

Compare one-phase and three-phase charging in the [household solar simulator](https://hupe1980.github.io/ems/solar-charging/). To compare outlet delivery with whole-house import during a charger interruption, run `cargo run -p hemsd --features house -- ev-departure`.

## Choose an edge system

| System | What you can run | Local demo |
|---|---|---|
| [Household · hemsd](services/hemsd) | Manage a home battery, EV, heat pump and hot water within grid limits. Pre-alpha, without EEBUS certification. | `cargo run -p hemsd -- demo` · [8080](http://127.0.0.1:8080/) |
| [Building · bemsd](services/bemsd) | See a BACnet zone sensor reserve heating capacity and compare both OCPP stations with a KNX feeder meter. Compare community allocation keys with `bemsd community`. Synthetic data. | `cargo run -p bemsd -- demo` · [8081](http://127.0.0.1:8081/) |
| [Industrial · cemsd](services/cemsd) | Commission an OPC UA import meter, review closed quarters offline, compare battery start times or rehearse an OpenADR request. | `cargo run -p cemsd -- demo` · [8082](http://127.0.0.1:8082/) |

Run these commands from the workspace root with Rust 1.99. Building `hemsd` also requires CMake and a C++ compiler for HiGHS.

<p align="center">
  <img src="site/static/screens/now-reduced.png" width="240" alt="Now: the network operator is reducing the connection, and the battery carries the house">
  <img src="site/static/screens/plan.png" width="240" alt="Plan: the next two days, cheap windows in green">
  <img src="site/static/screens/day.png" width="240" alt="Day: the household electricity bill and its service comparison">
</p>
<p align="center"><a href="site/static/media/walkthrough.mp4">▶ Household demo walkthrough</a></p>

## Run a household gateway

For a new installation, start the gateway with an empty or missing configuration file:

```sh
cargo run -p hemsd -- run --config house.toml
```

Open the local address printed by the gateway and sign in with its access code. Enter the address of your connection meter or hybrid inverter: Setup recognises SunSpec devices and [profiled inverters](https://hupe1980.github.io/ems/docs/devices/#read-a-hybrid-inverter-through-a-profile) and shows what they measure before you activate anything. For an RS-485 meter, provision the adapter once and select its bus and unit in Setup. [Serial meter guide](https://hupe1980.github.io/ems/docs/devices/#commission-a-serial-grid-meter)

With a dedicated M-Bus converter, Setup shows cumulative heat in Wh after a complete reply from the commissioned meter. [Wired heat-meter guide](https://hupe1980.github.io/ems/docs/devices/#read-a-wired-heat-meter)

For an existing installation, start with the [example configuration](services/hemsd/hemsd.example.toml). Set the asset names, driver addresses and storage paths for your installation.

```sh
cargo run -p hemsd -- run --check --config /etc/hems/hemsd.toml
cargo run -p hemsd -- run --config /etc/hems/hemsd.toml
```

On a running gateway, `hemsd doctor --config /etc/hems/hemsd.toml` checks device responses and pairing. With local measurement history enabled, **Day** shows the observed range and sample count for a selected quarter hour. [Installation guide](https://hupe1980.github.io/ems/docs/getting-started/) · [Household UI](https://hupe1980.github.io/ems/docs/household/) · [Optional Matter appliance reader](services/hemsd/README.md#matter-appliance-power)

Run `cargo run -p hemsd --features house -- winter-day` to compare a winter day’s meter readings with its hot-water target, EV departure and closing battery charge. [Simulation guide](https://hupe1980.github.io/ems/docs/simulation/)

## Verify an EMS replacement

Run `just interfaces` with Docker Buildx and Python 3.11+ to build the gateway and tariff images, test all four ports on a private network, and write their manifest digests to `target/interfaces/evidence.json`. The same probe can qualify a separately deployed implementation using its gateway and tariff URLs. [Port matrix and instructions](https://hupe1980.github.io/ems/docs/api/#verify-a-replacement) · [Platform declaration](platform.toml) · [Event schemas](schemas/events)

Gateway-to-fleet reports use the official Standard Webhooks SDK and one Base64-encoded signing key per household. [Configure and rotate a signing key](https://hupe1980.github.io/ems/docs/security/#secrets-and-transport)

## Test a HEMS from Python

`pip install emstest` puts a household on the wire for any home energy manager:
a PV inverter, a battery and the grid connection meter over SunSpec Modbus TCP.
Above it, a § 14a Steuerbox sends limits over EEBUS LPC. pytest fixtures change
the sun and the load, and the assertions show the evidence when the HEMS fails
to hold a bound. `just emstest-ems` points it at ems's own gateway.
[Testing with emstest](https://hupe1980.github.io/ems/docs/emstest/) · [Package](tools/emstest/README.md)

## Workspace

The [crates](crates) implement grid rules, tariffs, forecasting, scheduling, device protocols, simulation and fleet interfaces. The domain crates, the [event catalogue](crates/ems-events/README.md) and the daemon shell [`ems-service`](crates/ems-service/README.md) are published on crates.io. [Write your own service](https://hupe1980.github.io/ems/docs/service-shell/)

The seven [fleet services](https://hupe1980.github.io/ems/docs/services/) handle prices, weather, evidence, enrolment, reporting and advisory findings. The [operator desk](services/fleetd/README.md#operator-desk) shows gateway freshness and up to 90 days of quarter-hour import and export per site. The [household portal](services/portald/README.md) shows daily energy history and simulated charging receipts. Both browser interfaces support [OIDC sign-in](deploy/oidc/README.md).

Build the site with `just site-build` (Rust via rustup, Node, Python 3.11+ and Zola). The build embeds the choices evaluated by `ems-sim` and `ems-device`, compares the Wasm exports with native results, and verifies the generated site. Preview it with `just site`.

## ✅ Quality

1 705 tests. `just ci` runs formatting, Clippy with warnings as errors, a purity
check that keeps clocks and sockets out of the domain crates, the whole suite,
the workspace guards, `cargo-deny` and the docs. Workspace guards include:

- `check-citations` — 466 citations across five document families, all 466 of them against an index of primary sources.
- `check-wire` — the 171 quantities and instants, each of which becomes money or evidence, say how they travel.
- `check-deps-used` — 340 declared dependencies, every one reached from source.
- `check-actions` — every GitHub Action pinned by commit.

Regulatory citations identify a decision, annex and clause, for example `[BK6-22-300 A1 4.5.2]`. See the [threat model](THREAT_MODEL.md) for trust boundaries and deployment assumptions.

## Part of the Open Utility Stack

ems is the platform for energy management behind the meter in the [Open Utility
Stack](https://hupe1980.github.io/open-utility-stack/), open source for energy, e-mobility
and telco. Its services are a reference implementation: run them as they are, or build
your own on `ems-events`, `ems-service` and the domain crates. It speaks the stack's event
conventions, so a system that speaks them can work beside it. See the
[platforms](https://hupe1980.github.io/open-utility-stack/docs/platforms/) and the
[contracts](https://hupe1980.github.io/open-utility-stack/docs/contracts/).

## 📄 Licence

MIT OR Apache-2.0, at your option.

ems is not affiliated with the Bundesnetzagentur, the BDEW, the EEBus Initiative
or the VDE. Regulatory documents are cited, never redistributed.
