+++
title = "Getting started"
description = "Install ems, run the home, building, community or industrial demo, simulate a house over Modbus and EEBUS, then validate and run a real household gateway."
weight = 1

[extra]
meta_title = "Install and run an open-source HEMS"
group = "Start"
+++

ems runs from a source checkout with one Cargo command per demo. Each demo uses synthetic inputs, listens on loopback only and needs no hardware. To try ems without installing anything, open the [industrial peak challenge](@/peak-challenge.md) in the browser and choose when the battery starts.

## Prerequisites

- The Rust toolchain pinned in `rust-toolchain.toml`.
- CMake and a C++ compiler. The household gateway `hemsd` builds the HiGHS solver for its plan.
- libclang (the C interface, not only `libclang-cpp`). The `highs-sys` build uses bindgen, which needs `libclang.so`; on Debian/Ubuntu install `libclang-dev` (or a versioned package such as `libclang-19-dev`) and set `LIBCLANG_PATH` if bindgen cannot find it.

```sh
git clone https://github.com/hupe1980/ems
cd ems
```

## Quickstart: run a demo

Start a demo and open the local address it prints.

| Environment | Command | Address | First task |
|---|---|---|---|
| Home | `cargo run -p hemsd -- demo` | `127.0.0.1:8080` | Open **Plan** and compare two departure goals. |
| Building | `cargo run -p bemsd -- demo` | `127.0.0.1:8081` | Open the handover and step from the request to the arrival of the last station reading. |
| Rented building | `cargo run -p bemsd -- building` | terminal | Read 18:00 to 20:00: the § 14a limit shared between the heat pump and six wallboxes, and the station counted at its nameplate. |
| Energy community | `cargo run -p bemsd -- community --viewer member-a` | `127.0.0.1:8083` | Sign in with the printed login and check your share for the second 02:00 quarter hour of the clock-change night, 25 October 2026. |
| Industrial site | `cargo run -p cemsd -- demo` | `127.0.0.1:8082` | Compare the battery decision at 02:55 with waiting until 02:57, just before the autumn clock change. |

To compare an industrial meter trace with closed intervals, follow [Check a shift against its meter](@/docs/simulation.md#check-a-shift-against-its-meter).

## Watch a day

`cargo run -p hemsd -- simulate --day winter` prints the energy and cost report for a January reference day. `cargo run -p hemsd -- demo --days 30` adds thirty earlier days, so the browser shows a month of receipts. See [Winter report](@/docs/simulation.md#winter-report) for the reference days.

## A house without hardware

```sh
cargo run -p hemsd --features house -- house --run --at 16:58
```

The command starts a virtual inverter, meter and battery that answer real Modbus TCP requests, and a simulated Steuerbox (the network operator's control box) that connects over EEBUS. At 17:00 the Steuerbox sends a § 14a reduction, a limit on the house's grid draw ([background](@/docs/background.md)). The gateway that manages the house runs in the same process. Open the printed household URL and sign in with the code from the terminal. The command writes the gateway configuration to `house.toml`. [Using the household gateway](@/docs/household.md).

## Manage a real house

For a new installation with a serial grid meter, start with [Commission a serial grid meter](@/docs/devices.md#commission-a-serial-grid-meter).

To configure an installation by hand:

1. Copy `services/hemsd/hemsd.example.toml` to `house.toml`.
2. Set the site, the installed assets, the driver addresses and a writable store path.
3. Enter the roof orientation and the battery reserve, which the plan depends on.
4. Validate the file, then start the gateway.

```sh
cargo run -p hemsd -- run --check --config house.toml
cargo run -p hemsd -- run --config house.toml
```

`run --check` builds the site and the drivers and exits without opening a socket.

## Check a running gateway

Device health is shown in **Setup**. From a terminal, `hemsd doctor --config house.toml` checks the configuration, device responses, Steuerbox pairing and the gateway clock. It authenticates with the household credential from `HEMS_TOKEN` or `[api].token`. For a gateway with a private HTTPS certificate, add `--ca-cert hems.pem`.

Setup and `doctor` show the time since the last accepted Steuerbox heartbeat. For monitoring, alert on the Prometheus gauge `ems_control_box_needs_attention == 1`: it is 1 while the configured control box is unpaired, silent or in failsafe.

[Drivers](@/docs/devices.md) · [Signing in and the network](@/docs/household.md#signing-in-and-the-network-it-runs-on) · [Local API](@/docs/api.md)

## Run the checks

Install `just`, `cargo-deny`, `cargo-nextest` and a container runtime, then run `just ci`. It checks formatting, Clippy, domain-crate purity, tests, workspace contracts, packaging, dependencies and rustdoc. The database tests share a local PostgreSQL container; set `EMS_TEST_POSTGRES` to use an existing test server instead.

For the browser regression run, start the three edge demos on their default ports, then run `node xtask/media.mjs release-preview` with Node 24 and Chrome installed. On Linux, set `CHROME` to the browser executable.

[Edge architecture](@/docs/architecture.md) · [Fleet services](@/docs/services.md)
