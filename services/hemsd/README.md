# hemsd

The household energy gateway: a box in the meter cabinet that runs the local control loop, the day planner and the household's browser UI. It reads and controls devices over SunSpec (Modbus TCP or RTU), receives the network operator's § 14a EnWG limits from the control box (Steuerbox) over EEBUS LPC, passes them on to an EEBUS heat pump, and offers its resources to an external energy manager over S2. The guard keeps every device inside the grid limits whether or not a plan, a forecast or the fleet is reachable.

hemsd is experimental and has no EEBUS certification.

## Try the interface

```sh
cargo run -p hemsd -- demo --days 1
```

Open the [household page](http://127.0.0.1:8080/). **Now** explains what the devices are doing, **Plan** prices a departure or hot-water goal, and **Day** shows the energy and cost of a closed day. Select a day in **Month** to see the matched bill difference or the first service check that failed. The demo needs no configuration, devices or credential, and listens on loopback only.

## Run a gateway

```sh
cargo run -p hemsd -- run --config house.toml
```

With an empty or missing file, sign in with the printed access code, enter the address of the three-phase connection meter or of the hybrid inverter it belongs to, and compare the live readings with the device before confirming. PV and battery observation also require the device nameplate and an identified controller enforcing site limits.

For a prepared configuration, validate it before opening any connection, then run it. [Example configuration](hemsd.example.toml) · [Installation guide](https://hupe1980.github.io/ems/docs/getting-started/)

```sh
hemsd run --check --config house.toml
```

The gateway serves its page and API over HTTPS when bound off loopback. Local evidence and its delivery outbox are kept in `redb`.

Useful settings:

- `[site] household_kwh_per_year`: annual appliance consumption. Without it, the first forecasts use a synthetic household profile. [Forecasting guide](https://hupe1980.github.io/ems/docs/forecasting/)
- `[site] id` and `[obsd].secret`: the name the fleet keeps this household under, and its `whsec_<standard Base64>` signing key, configured identically at the collector. [Key provisioning and rotation](https://hupe1980.github.io/ems/docs/security/#secrets-and-transport)
- `[series]`: local power history. **Day** then shows mean, highest and lowest power and the number of meter observations for a quarter hour at the grid connection. [History API](https://hupe1980.github.io/ems/docs/api/#local-power-history)
- `mode = "shadow"` with `external_limit_controller` and a local `store_path`: observe an installation another controller manages. The gateway reads the connection meter and previews the plan. Once the meter and actuator paths are verified, the household can authorise installer handover for one hour. [Observation and receipts](https://hupe1980.github.io/ems/docs/household/#observe-a-household)

## Devices

`hemsd device list` names the inverters the gateway reads through a device profile. `hemsd device read 192.168.1.50` recognises a device and prints what it measures. To rehearse without hardware, run `cargo run -p hemsd --example profiled_inverter`, then `hemsd device read 127.0.0.1`. [Device profiles](https://hupe1980.github.io/ems/docs/devices/#read-a-hybrid-inverter-through-a-profile)

- **RS-485 connection meter.** Provision the serial port in `house.toml`, then select its bus and unit in Setup. `just serial-meter-trial` rehearses this against a simulated SunSpec model 203 meter. [Serial meter setup](https://hupe1980.github.io/ems/docs/devices/#commission-a-serial-grid-meter)
- **Wired heat meter.** Add a `[heat_meter]` table with the M-Bus converter path, primary address, manufacturer and eight-digit meter ID. Setup and `hemsd doctor` report the cumulative delivered thermal Wh and flag a silent or swapped meter. [Supported meters](https://hupe1980.github.io/ems/docs/devices/#read-a-wired-heat-meter)
- **Matter appliance.** Build with `--features matter`, select a commissioned appliance in the local Matter Server and run `hemsd matter-read --config house.toml` for one JSON observation. `just matter-recovery` exercises peer loss and gateway restart against a simulated Matter Server. [Matter appliance power](https://hupe1980.github.io/ems/docs/household/#matter-appliance-power)

## Diagnose

Run `hemsd doctor --config house.toml` with the household credential in `HEMS_TOKEN` or `[api].token`; add `--ca-cert hems.pem` for a private trust root. Doctor checks device responses, Steuerbox trust and the gateway clock, and exits nonzero on a pending or unreadable check. Setup shows the last accepted LPC heartbeat, and both show a history warning while stored quarters are being recalculated.

## Seller price sheets

`hemsd price-sheet FILE --at 2027-01-05T17:00:00+01:00` prints the gross import price for one quarter hour. Add the net index with `--index-ct` for a dynamic contract, and `--signed` to verify an Ed25519 JWS. Try [`tests/fixtures/tariff/dynamic.jws`](tests/fixtures/tariff/README.md) with `--index-ct=-2` on the quarters before and at 17:00 Berlin time. Setup shows the signer fingerprint and asks the household to approve the effective contract. [Worked example](https://hupe1980.github.io/ems/docs/tariffs/#check-a-seller-sheet-locally)

## Simulate and benchmark

Build the simulation commands with `cargo build -p hemsd --features house`, then run them from `target/debug/`. [Simulation guide](https://hupe1980.github.io/ems/docs/simulation/)

| Command | What to inspect |
|---|---|
| `hemsd house --run --with-room --with-tank --with-ev --manage-storage` | In **Now**, compare a battery command with measured power while the heaters and wallbox share the connection meter. |
| `hemsd winter-day --html > winter.html` | All 96 quarters of a winter day, including the hot-water deadline and the closing battery charge. |
| `hemsd ev-departure --goal-wh 6000` | OCPP outlet delivery and shortfall after a charger interruption. |
| `just house-meter-trial` | Meter registers and bills reconciled for winter and both Berlin clock changes. |

`hemsd simulate --day winter` runs one simulated day through the whole control stack and reports on it. `hemsd benchmark --scenario S.json --load L.csv --pv P.csv --prices R.csv` replays a [SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark) house and compares ems with grid only, PV without a battery and self-consumption, and scores the household forecast against simple baselines; `--perfect-foresight` adds the like-for-like bound. [Benchmark replay](https://hupe1980.github.io/ems/docs/simulation/#replay-a-benchmark-scenario)

## Image and interfaces

The `hemsd` Dockerfile target runs as UID 65532. Mount the configuration at `/etc/ems/hemsd.toml` and writable storage at `/var/lib/hemsd`. The gateway owns the household REST API, structured CloudEvents and signed webhooks; `hemsd openapi` prints the [OpenAPI contract](openapi.json). `just interfaces` from the workspace root exercises a real delivery. [Event schemas](../../schemas/events) · [Replacement guide](https://hupe1980.github.io/ems/docs/api/#verify-a-replacement)

## Hand a box on

Stop the gateway and run `hemsd erase --config house.toml` to see what the box holds. Add `--yes` to erase the household and print a receipt. [Decommissioning](https://hupe1980.github.io/ems/docs/security/#decommissioning)

## Licence

MIT OR Apache-2.0
