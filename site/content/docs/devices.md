+++
title = "Devices and drivers"
description = "Connect inverters, batteries and meters to ems over SunSpec, Modbus TCP and RTU, M-Bus, EEBUS and OPC UA, and diagnose a missing or wrong reading."
weight = 11

[extra]
meta_title = "Connect SunSpec, Modbus and EEBUS devices"
group = "Control and metering"
+++

The household gateway `hemsd` talks to each device through a driver, declared as a `[[drivers]]` entry in `house.toml`. Pick the driver that matches what the installed device supports, then let **Setup** read the device's own identity before you apply the configuration. A TCP port that answers does not prove the device is the inverter or connection meter you expect.

## Choose a driver

| Device | Driver | What to verify | Guide |
|---|---|---|---|
| Hybrid inverter with a known register map (KOSTAL, Sungrow) | `kind = "profile"` | Model, sensor position where the profile asks, each value against the device's display | [Profile](#read-a-hybrid-inverter-through-a-profile) |
| SunSpec inverter, meter or battery on the network | `kind = "sunspec"` | Unit, model list, role, rating, sign and direction of measured power | [SunSpec](#connect-a-sunspec-device-over-modbus-tcp) |
| SunSpec model 203 meter on RS-485 | `kind = "serial-sunspec"` plus `[serial_buses.NAME]` | Bus, unit address, model 203, meter serial number | [Serial meter](#commission-a-serial-grid-meter) |
| Other Modbus TCP device (heat pump, wallbox) | `kind = "registers"` | Register space and address, width, word order, scale and field from the vendor's register manual | [Vendor map](#map-a-vendor-s-modbus-registers) |
| Wired M-Bus heat meter | `[heat_meter]` table | Level converter, primary address, manufacturer code, eight-digit meter ID | [Heat meter](#read-a-wired-heat-meter) |
| Steuerbox (§ 14a control box) | `kind = "eebus-lpc"` | Peer identity, accepted reduction, time since the last heartbeat | [EEBUS](#connect-eebus-devices) |
| EEBUS charge point, hot-water circuit or heat pump | `eebus-ev`, `eebus-dhw`, `eebus-heat-pump` | Supported use case, whether it reads or commands, the pinned peer SKI | [EEBUS](#connect-eebus-devices) |
| Matter appliance | Local Matter Server | Commissioned endpoint and fabric. ems reads active power only. | [Matter appliance power](@/docs/household.md#matter-appliance-power) |
| Industrial OPC UA import meter (`cemsd`) | `cemsd capture-meter` | Register identity, pinned server certificate, independent quarter-hour closes | [OPC UA](#commission-an-industrial-opc-ua-meter) |

`services/hemsd/hemsd.example.toml` contains a commented example of every driver. To rehearse an OCPP charge point instead of connecting one, run the [EV departure simulation](@/docs/simulation.md#check-an-ev-departure).

### Modbus units and SunSpec models in brief

Modbus is a register protocol: the gateway asks for numbered 16-bit registers and the device answers with their contents. Modbus TCP runs over the house network; Modbus RTU runs over an RS-485 serial line. The *unit* is the device's address behind one connection, so several devices can share one gateway or one cable. SunSpec standardises those registers as numbered *models*, for example 103 for a three-phase inverter or 203 for a three-phase wye meter, so one driver reads devices from many manufacturers. For the protocols and roles in the German market, see [Background](@/docs/background.md#s2-and-sunspec-talking-to-devices-and-to-other-managers).

## Read a hybrid inverter through a profile

Many hybrid inverters measure the roof, the battery and the grid connection, but publish most of it in registers of their own instead of SunSpec. A device profile says which register means what, so the configuration names the device and no registers.

| Profile | Devices | Reads | Evidence |
|---|---|---|---|
| `kostal-plenticore` | Inverters that name themselves KOSTAL PLENTICORE | Grid connection, PV, battery | Manual |
| `sungrow-sh` | Sungrow SH and MG residential hybrid inverters | Grid connection, PV, battery | Manual |

**Manual** means the registers come from the manufacturer's document and are not checked against a recorded device. **Recorded** means the profile also reproduces the values of a real device. Either way, compare the first readings with the inverter's display.

1. List the profiles and read the device once:

   ```sh
   hemsd device list
   hemsd device read 192.168.1.50
   ```

   `device read` finds the Modbus port (502 or 1502) and the unit, prints the model and serial number, and states what each asset measures in words: `2500 W bought`, `800 W discharging · 55 % charged`. It only reads, and it accepts only private addresses. Stop the gateway first if the inverter serves one Modbus client at a time.
2. Write one entry per asset. Setup also recognises these devices by their address.

   ```toml
   [[drivers]]
   kind = "profile"
   profile = "kostal-plenticore"
   asset = "netzanschluss-zaehler"
   address = "192.168.1.50"
   confirmed = true
   ```

   The role follows the asset. The port and unit are the profile's unless `address` or `unit` says otherwise. Entries with the same address share one connection.
3. Answer the profile's question with `confirmed`. Some facts are not in any register: a KOSTAL meter register is the grid's power only with the sensor at the grid connection (position 2). `hemsd run --check` prints the question when the answer is missing.

A profile only reads. Use it for PV and a battery in [observation mode](@/docs/household.md#observe-a-household), and for the connection meter in any mode. The driver checks the model after every connect and reports nothing until it matches. A missing battery or meter is named in the log, never read as 0 W.

To help turn a profile's evidence into **Recorded**, run `hemsd device read ADDRESS --record FILE`. The file holds the registers behind the reading, without the serial number or the address. [Send it in](https://github.com/hupe1980/ems/tree/main/crates/ems-drv/profiles/recordings).

## Connect a SunSpec device over Modbus TCP

```toml
[[drivers]]
kind = "sunspec"
asset = "pv"
address = "192.0.2.10:502"
unit = 1
rating_kw = 8.0

[[drivers]]
kind = "sunspec"
asset = "netzanschluss-zaehler"
address = "192.0.2.11:502"
unit = 1
listens_only = true
```

The gateway walks the SunSpec model chain on the configured unit and assigns the role from what it finds:

| Role | SunSpec models read |
|---|---|
| Inverter | 101–103 (and the float variants 111–113), 701 |
| Meter | 201–204 (and 211–214) |
| Battery | 802 for state of charge; 124 where the battery publishes only the older storage model, read from `ChaState` |
| Production ceiling | 123 (`WMaxLimPct`), which needs `rating_kw` because SunSpec states the ceiling as a percentage of the rating |

Each entry reads only what belongs to its asset. A point the device marks as not implemented, or whose scale factor is missing or out of range, reads as absent, never as a number. Verify the discovered model in Setup before applying the configuration.

- **Hybrid inverters.** A device that publishes model 124 beside 103 stays an inverter. Over SunSpec it states one power for the roof minus what the battery takes, so the gateway refuses to read both a roof and a battery from it. Use a [device profile](#read-a-hybrid-inverter-through-a-profile) for both, or leave one out.
- **Read-only units.** Set `listens_only = true` for a meter, and for an inverter the household has not agreed may be curtailed.
- **Production ceilings.** On reconnect the driver rediscovers the unit before it accepts a ceiling. A Modbus write acknowledgement confirms only that the request arrived, so the driver reads back the active limit and enable state. If the inverter does not say how its limit is scaled (`WMaxLimPct_SF`), the gateway sends no ceiling and Setup's command outcome says why. Compare the outcome with measured production and the available sunlight: a roof producing below the ceiling on a cloudy day is no evidence that curtailment works.

The [virtual house](@/docs/simulation.md#exercise-battery-control) has a battery that reports AC power on model 701 and state of charge on model 802. The battery runs on self-consumption by default. Start the virtual house with `--manage-storage` to let the gateway request signed watts on model 704 (`manage_storage = true` on its driver entry). Use a control tick of 1–3 seconds for this battery. It returns to self-consumption when its 30-second control period expires without renewal.

## Map a vendor's Modbus registers

For a device that speaks neither SunSpec nor a known profile, declare its registers from the manufacturer's register table for the installed firmware:

```toml
[[drivers]]
kind = "registers"
asset = "waermepumpe"
address = "192.0.2.30:502"
unit = 1
points = [
  { space = "input", register = 507, word = "s16", scale = 0.1, field = "temperature_c" },
  { register = 2240, word = "u32", field = "power" },
]
writes = [
  { command = "thermal_mode", register = 1501, heat = 1, cool = 2 },
]
```

| Key | Values |
|---|---|
| `word` | `u16` (default), `s16`, `u32`, `s32`, `f32` |
| `order` | `big` (default), or `little` for devices that send the low word first |
| `scale` | Multiplier from the raw value to the field's unit (default 1) |
| `writes[].command` | `thermal_mode` (`heat`, `cool`), `on_off` (`on`, `off`), `operation_mode` (`modes`), `charging_amps` |

A map is read-only until it lists `writes`. Each write names one holding register and the exact raw values it may take, so a heat pump with a documented heat/cool register can change mode without permitting arbitrary writes. `operation_mode` lists one raw value per state, which is how SG Ready states are mapped. A register that holds the manufacturer's marker for "not available" reads as absent. A misspelt key is refused.

For a fixed three-phase wallbox, `charging_amps` writes a whole-ampere limit per conductor. The gateway rounds down and checks the echoed register address and count. A planned charging session also needs fresh cable presence, charge fraction, usable capacity and a household departure goal. The virtual house generates a working wallbox map and goal with `--with-ev`: [verify a vehicle departure](@/docs/simulation.md#verify-a-vehicle-departure).

## Commission a serial grid meter

Use this path for a three-phase wye meter that exposes SunSpec model 203 over Modbus RTU. The [WattNode WND-WR-MB reference manual](https://ctlsys.com/wp-content/uploads/2023/07/WND-WR-MB-WattNode-Ref-Manual.pdf) describes one meter of this kind.

Before you start, give each meter on the RS-485 line a unique unit address (1–247) and set the same baud rate (9600, 19200, 38400, 57600 or 115200), parity and stop bits on every device. Use an adapter with automatic transmit direction, or a UART whose system driver handles RS-485 direction.

1. Create a new `house.toml` containing only the bus declaration. Replace the example path with your adapter's device path. On Linux, a path under `/dev/serial/by-id/` survives renumbering.

   ```toml
   [serial_buses.cabinet]
   path = "/dev/serial/by-id/usb-grid-meter-adapter"
   baud = 19200
   parity = "even"
   stop_bits = 1
   ```

2. Start `hemsd run --config house.toml`, sign in with the printed code and choose the RS-485 bus in Setup. Enter the grid meter's unit. Compare the reported manufacturer, model and serial number with the meter label before confirming.
3. After the restart, open **Setup → Serial meters**. Check signed active power against the meter display, and check the import and export counters.

For a separately metered base load, add a second `[[drivers]]` entry with `kind = "serial-sunspec"`, `asset = "haushalt"`, the same `bus` and its own `unit`. The gateway polls both meters through one port and exposes the readings in `GET /v1/trust`.

### When a serial meter stops answering

The gateway marks the meter stale, keeps its last reading time visible, and clears its values until a new reading arrives. It logs `serial meter did not answer` once, with the reason, and again only when the reason changes:

| Reason in the log | Check |
|---|---|
| `no answer` | Unit address and A/B wiring |
| `not the answer: CRC mismatch` or `not the answer: noise on the line` | Baud rate, parity, stop bits and termination |
| `not the answer: reply from unit N where unit M was asked` | Another meter on the line answers with the same settings |

To rehearse commissioning, a meter replacement and a lost reading over a pseudo-terminal, run `just serial-meter-trial` on macOS or Linux with Chrome or Chromium installed.

## Read a wired heat meter

M-Bus (Meter-Bus) is the two-wire bus that heat and water meters use for readout. A level converter translates it to a serial port. Connect one wired M-Bus heat meter through a dedicated converter, then copy its primary address (0–250), three-letter manufacturer code and eight-digit ID into the configuration. Keep leading zeros inside the quotes.

```toml
[heat_meter]
path = "/dev/serial/by-id/usb-mbus-converter"
address = 17
manufacturer = "KAM"
meter_id = "06855817"
baud = 2400
poll_s = 60
```

| Key | Default | Allowed |
|---|---|---|
| `baud` | 2400 | 2400 or 9600 (8 data bits, even parity, one stop bit) |
| `poll_s` | 60 | 2–3600 seconds between completed reads. Choose an interval the meter manufacturer allows. |

You can add this table before first-run Setup; commissioning the electrical connection meter keeps it. Validate with `hemsd run --config house.toml --check`, restart the gateway and open **Setup → Heat meter**. Compare the cumulative thermal Wh with the meter display, converting from kWh or MWh on the dial.

**What it reads.** Plaintext long-header telegrams from a heat meter in the inlet or outlet, following up to four telegrams when the meter says more records follow. A reading needs a clear device status and exactly one unmodified current Wh-family total for the whole meter; historical, tariff and subunit registers are told apart from it. Combined heating/cooling meters, joule registers and wireless (wM-Bus) receivers are not read. A request without a valid answer is sent up to three times before the poll counts as failed. Thermal energy stays outside the electrical balance.

**What Setup shows.** The receipt time of the last accepted reading, or one of these faults. Each fault clears the current value and keeps the last successful read time.

| Setup shows | Cause |
|---|---|
| **Unexpected meter** | The reply came from a different primary address or printed meter ID |
| **Unusable reading** | A broken frame, two meters on the same address, or a meter still paging after four telegrams |
| **Reading unavailable** | The converter is silent |

Check the wiring and the commissioned identity, then wait for the next poll. The same result appears in `hemsd doctor` and under `heat_meter` in the authenticated `GET /v1/trust` response. To rehearse meter substitution, loss and recovery, run `just heat-meter-trial` on macOS or Linux with Chrome or Chromium. The M-Bus decoding comes from [mbus-kit](https://github.com/hupe1980/mbus-kit).

## Connect EEBUS devices

EEBUS is the protocol German § 14a control boxes and many appliances use. Its SHIP layer is the authenticated TLS transport; peers recognise each other by their certificate's SKI. Each capability is a *use case*. [What § 14a and the Steuerbox are](@/docs/background.md#the-steuerbox-and-eebus-how-the-limit-arrives).

| Driver | Peer | Use cases | What the gateway does |
|---|---|---|---|
| `eebus-lpc` | Steuerbox | LPC, LPP, MGCP | Accepts the SHIP connection from the paired box, reports the connection's power to it, records reduction, acknowledgement and heartbeat, and passes the limit to the guard |
| `eebus-ev` | Charge point | EVCC, EVSOC | Reads connection, state of charge and capacity. Charging commands need a separate actuator driver. |
| `eebus-dhw` | Hot-water circuit | MDT, CDSF | Reads tank temperature and can request a one-time load |
| `eebus-heat-pump` | Heat pump | LPC, OHPCF, MRT, MOT | Passes the § 14a limit to the unit and records its confirmation; starts and stops the compressor; reads room and outdoor temperatures |

For appliances, the gateway dials the appliance's SHIP endpoint (port 4712 by convention) and accepts only the SKI configured in `ski`. Open **Setup** to check the last Steuerbox heartbeat. How limits, heartbeats and the failsafe interact is described in [the EEBUS limitation machine](@/docs/grid-rules.md#the-eebus-limitation-machine).

The gateway's TLS offers the ECDHE-ECDSA suites with AES-GCM and ChaCha20-Poly1305 first, and last `TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256`, the one suite SHIP mandates. A box or appliance that offers only that suite connects too; [Interoperability](@/docs/interop.md#jeebus-results) records one.

## Commission an industrial OPC UA meter

OPC UA is the client–server protocol of industrial automation. The industrial gateway `cemsd` (built with `--features opcua`) reads one cumulative import register from a plant's OPC UA server over an encrypted session.

1. **Capture.** Run `cemsd capture-meter` with a reviewed register contract and the server's pinned certificate. Each observation keeps its source timestamp, status and original numeric precision. Import direction and reset period come from the site's point list.
2. **Review.** Run `cemsd commission-meter --format html` with the site's independent quarter-hour closes. **Go to first exception** takes you to the affected Berlin quarter. Under **First excluded reading**, find the capture line and reason. When the meter supplies a source time, the link leads to the matching quarter; a shared boundary links to both quarters.
3. **Check the edge cases.** Check the UTC offset during the repeated autumn hour. A missing boundary leaves the difference unknown. If the register is a 32-bit float, its resolution falls below 1 Wh at 16,777,216 Wh.

Command lines and a sample capture: [Commission an OPC UA import meter](https://github.com/hupe1980/ems/tree/main/services/cemsd#commission-an-opc-ua-import-meter). `just opcua-meter-trial` runs capture and review against a simulated server.

<a href="../../screens/industrial-meter-review.png"><img src="../../screens/industrial-meter-review.png" width="650" style="max-width:100%;height:auto" loading="lazy" alt="Commissioning report identifying an excluded register reading by capture line, OPC UA status and source time, with links to the two adjoining quarters"></a>

## Check a configuration before you start

```sh
hemsd run --check --config house.toml
hemsd doctor --config house.toml
```

`run --check` builds the site and the drivers and exits without opening a socket, so it catches inconsistent declarations. `doctor` checks the running gateway: device responses, pairing and clock. It needs the gateway credential and reachable devices.

In Setup, select the intended role, review the discovered identity and readings, and check the proposed configuration before applying it. Telemetry and command outcomes are in the [local API](@/docs/api.md). For a bench run with a virtual inverter, meter, battery and Steuerbox, follow [A house without hardware](@/docs/getting-started.md#a-house-without-hardware).

## How a power limit becomes a device command

The arbiter decides in watts, but devices take other units: an inverter accepts a production ceiling, an EV charger a current per conductor, and a fixed-speed appliance one of a few operating states. The device model translates the permitted range into a command the device can physically follow before the driver encodes it.

For example, a three-phase charger with a minimum of 6 A per phase needs about 4.1 kW at 230 V. If only 3 kW remains under a shared limit, the minimum on three phases would exceed it, so charging pauses unless the charger can switch to fewer phases. SG Ready contacts need an explicit mapping, because their states are operating recommendations and restrictions, not a linear watt scale.

## The driver contract

A driver declares what it measures and what it can command. One device may have separate measurement and command paths when their responsibilities do not overlap; the registry rejects conflicting ownership. `ems-drv` parses messages and emits events, and the gateway schedules reads, manages sockets and applies the site's limits.

- **Freshness.** Polled devices must answer in time, while a subscription that publishes only changes may legitimately repeat a value for a long time. The registry judges freshness by each driver's semantics and its connection state. Setup tells a quiet or disconnected device apart from one that answered a command but failed verification.
- **Clock corrections.** Setting the gateway's clock, forward or back, changes no § 14a failsafe, limit, poll, override or energy manager request. Drivers count on a clock that only runs forward and use calendar time only for stamps. The gateway logs the correction.
- **Reuse.** Another program can read SunSpec devices with `ems-drv` and its own socket loop. `ems_drv::testing::FakeSunSpec` lets it prove that its adapter only reads.
