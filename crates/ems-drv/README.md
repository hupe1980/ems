# ems-drv

Protocol adapters for the EMS edge systems. The caller supplies bytes and timestamps, handles socket I/O and sends outgoing frames. Device drivers report measurements and capabilities. Grid drivers report limits to the guard.

The `ems-core` types the API takes and returns, such as `AssetId`, `Power`, `Measurement`, `Soc` and `Command`, are re-exported at the crate root together with `time`'s `OffsetDateTime` and `Duration`, so a driver needs this crate alone. MSRV 1.89.

| Feature | Purpose |
|---|---|
| `mbus` | A configured mbus-kit `Readout` for the commissioned wired heat meter, and the exact cumulative thermal Wh across its telegrams. `frame_of` cuts one frame out of a reply and refuses two meters answering at once; `explain` maps what mbus-kit heard on the line to a silent, garbled or foreign meter |
| `modbus` | SunSpec and vendor register drivers, with read-only RTU framing for serial meters |
| `profiles` | Device profiles as data (`profiles/*.toml`): which registers of a hybrid inverter are the grid connection, the roof and the battery, what identifies it, and the document they come from. `Profile::driver` builds the driver, `Recording` replays a real device |
| `eebus` | SHIP/SPINE household and grid-control drivers |
| `ocpp` | Read OCPP 1.6J station inlet power and transaction-scoped outlet energy |
| `matter` | Map signed appliance power for the household gateway |
| `flexibility` | Exact conversions between `Power` and `flexibility::Power` |
| `testing` | `testing::FakeSunSpec` and `testing::FakeRegisters`: devices behind Modbus TCP framing that record every function code. `testing::Unit`: the SunSpec inverter, meter and battery images the virtual house and `emstest` serve. This crate's own tests run on them. |

```mermaid
sequenceDiagram
  participant S as socket (hemsd)
  participant D as Driver (sans-I/O)
  participant R as registry
  S->>D: on_bytes(&[u8], now)
  Note over D: or on_timeout(now) when<br/>poll_deadline passes — which is<br/>where a failsafe is entered
  D-->>R: poll_event() → Measured / GridLimit
  D-->>S: poll_transmit() → bytes to send
  R->>D: command(&Command, now)
```

A battery's state of charge comes from model 802, or from model 124's `ChaState` where 802 is absent. A device with 124 and no inverter model is discovered as a battery. A hybrid inverter that publishes 103 and 124 stays an inverter. `SunSpec::reading_as(Kind)` gives each asset of one device its own driver, which reports only what belongs to that asset.

Drivers of one device share its connection through `modbus::line::Line`: one request at a time, writes first, and each answer only to the driver that asked.

To prove that an adapter only reads, run it against the fake:

```rust
use ems_drv::modbus::{Cadence, SunSpec};
use ems_drv::testing::FakeSunSpec;
use ems_drv::{AssetId, Driver, LinkState, Now, OffsetDateTime};

let mut device = FakeSunSpec::new().model(1, vec![0; 66]).model(124, vec![0; 24]);
let mut driver = SunSpec::new(AssetId::new("battery")?, 1, Cadence::default()).listening_only();
let now = Now::simulated(OffsetDateTime::UNIX_EPOCH);
driver.on_link(LinkState::Up, now);
device.serve(&mut driver, now, 20);
assert!(device.function_codes().iter().all(|f| *f == 0x03));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Every call takes a `Now`: calendar time for stamps, and a steady time that deadlines and the § 14a failsafe count on. A gateway that boots with the wrong time and corrects it by hours changes no failsafe, limit or poll. `poll_deadline` returns the steady time to wake the driver at; `Steady::until` turns it into a wait.

Read-only SunSpec units reject commands. Writable units rediscover their register map after reconnect and verify each inverter ceiling by readback. An explicitly managed virtual battery accepts bounded model 704 watt targets. Its register confirmation and measured AC power are separate observations.

Framing is [modbus-kit](https://crates.io/crates/modbus-kit)'s, sans-I/O. A request is refused rather than shortened: a read of more than 125 registers, a write of more than 123, or a range past address 65535 is an error before anything reaches the wire. A reply is decoded against the request it answers, so a stale transaction or another unit's reply is discarded.

For serial grid meters, `modbus::Meter` reads the common identity and verifies SunSpec model 203 before publishing signed power and import/export counters. The bus owner supplies one complete RTU reply at a time. `modbus::rtu::ReadRequest` verifies the unit, function, length and checksum before the driver sees the reading.

A commissioned Modbus wallbox can report cable presence, charge fraction, usable capacity and cumulative outlet Wh. Declare `command = "charging_amps"` only for a whole-ampere current register. The driver rounds down fractional ceilings and checks the address and count in the write reply.

See the [device guide](https://hupe1980.github.io/ems/docs/devices/) for driver registration, command delivery and measurement freshness.

## Licence

MIT OR Apache-2.0
