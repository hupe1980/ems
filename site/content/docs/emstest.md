+++
title = "Testing with emstest"
description = "Test any home energy manager from pytest with emstest: a simulated SunSpec household and an EEBUS § 14a Steuerbox that catch missed limits and caps."
weight = 13

[extra]
meta_title = "Test a HEMS with pytest and a virtual Steuerbox"
group = "Integration and operations"
+++

`emstest` is a Python test kit for home energy management systems (HEMS):
ems's own `hemsd`, or any other. It simulates the household a HEMS manages —
a PV inverter, a battery and the grid connection meter, all SunSpec over
Modbus TCP — and the network operator's control box (Steuerbox), which sends
§ 14a EnWG power limits over EEBUS LPC (Limitation of Power Consumption). A
test sets the sun and the load, writes a limit, and asserts on what the
household did.

```console
pip install emstest
```

The package has no runtime dependencies and ships one abi3 wheel per
platform for Python 3.11 and later. Its errors say who is at fault:
`AssertionError` (and its subclass `HemsError`) means the HEMS is wrong,
`ValueError` that the test is, and `OSError` that the machine is, for example
a port already taken.

The devices and the box are built on ems's crates: the SunSpec register images
the virtual house serves, `ems-sim`'s battery and inverter physics, and
`eebus`'s Energy Guard over SHIP with mutual TLS. They speak only public
protocols, so any HEMS that implements them can be tested.

## A first test

```python
def test_the_battery_takes_the_surplus(house):   # started, and stopped after
    house.sun_kw = 6
    house.load_kw = 1
    house.wait(30)
    assert house.reading.battery_kw > 4
```

`pytest` runs it without configuration: the `house` fixture starts a
household on a free loopback port and stops it after the test. Its Modbus
units are:

| Unit | Device | SunSpec models |
|---|---|---|
| 1 | Inverter | 1, 103, 123 (ceiling), 701 |
| 2 | Connection meter | 1, 203 |
| 3 | Battery | 1, 802, 704 (setpoint), 701 |

Without a setpoint, the battery manages itself like a hybrid inverter: it
stores the surplus and covers the deficit. A model 704 setpoint takes over and
lapses after 30 seconds unless it is renewed. A model 123 ceiling caps the PV
output. `house.writes` records every write the HEMS made, with the model,
the point and the answer.

## Test a § 14a limit

The `steuerbox` fixture connects a control box to the HEMS named by `--emstest-hems`, and skips the test when none is named.

```python
def test_a_limit_is_held(house, steuerbox):   # steuerbox: connected to the HEMS
    house.load_kw = 9
    ack = steuerbox.limit(4.2)                 # § 14a reduction over EEBUS LPC
    assert ack.active and ack.kw == 4.2
    house.assert_import_at_most(4.2, within=15, hold=60)
```

```console
pytest --emstest-port 1502 --emstest-hems 192.0.2.10:4712 --emstest-hems-ski "1A2B 3C4D …"
```

Configure the HEMS once: read Modbus TCP from port 1502, units 1 to 3, and
trust the box's SKI (the subject key identifier of its certificate, which
EEBUS uses as the device identity). `emstest ski` prints it, and so does the
pytest header of a run that names a HEMS. The identity is kept in
`~/.emstest/steuerbox.pem`, or at `$EMSTEST_IDENTITY`, so the SKI stays the
same between runs.

A failure shows its evidence. When a bound breaks while it had to hold, that is
the readings around the moment it broke:

```text
HemsError: grid import ≤ 4.20 kW was reached at 10:09:08 but broken during the 180 s it had to hold — first at 10:11:40  grid  +6.00 kW …

  readings:
    … 132 earlier readings
    10:11:38  grid  +1.00 kW  pv  0.00 kW  battery  -5.00 kW   0%  load  6.00 kW
    10:11:39  grid  +3.05 kW  pv  0.00 kW  battery  -2.95 kW   0%  load  6.00 kW
  ▶ 10:11:40  grid  +6.00 kW  pv  0.00 kW  battery  +0.00 kW   0%  load  6.00 kW
    … 41 later readings
  writes from the HEMS:
    (the HEMS wrote nothing)
```

### Write timing

LPC lets an Energy Guard, the role the control box plays, write each data
point at most once every five minutes (implementation guide §2.10), and each
refusal adds a minute to the retry delay (§2.5); `eebus` enforces both. When the next
permitted write is later than a `limit()` or `failsafe()` call's `timeout`, the
call raises a `ValueError` that says when the write goes out and why; the box
keeps the value and writes it then. `steuerbox.next_write_in()` gives the seconds until the most recently
requested limit goes out.

The failsafe values follow an acknowledged limit (implementation guide §2.11):
without one, the box first writes the limit it holds. `failsafe()` returns once
both values are in force on the HEMS, at once if the HEMS holds them already.

## Test a feed-in cap

A roof under a § 9 EEG cap may export only a share of its installed power, and
a cloud edge or a kettle switching off is when a HEMS lets it slip. Give the
household the cap and it judges every physics step against it, not only the
recorded seconds:

```python
def test_the_cap_holds(make_house):
    house = make_house(sun_kw=8, load_kw=0.5)
    house.wait(60)                       # let the HEMS take over
    house.feed_in_cap_kw = 5.88          # 60 % of 9.8 kWp, from now on
    for sun, load in ((3, 0.5), (8, 0.5), (8, 2.5), (8, 0.3)):
        house.sun_kw, house.load_kw = sun, load
        house.wait(15)
```

A test with a cap fails on any step past it: a `with House(...)` block on exit,
a fixture's household at teardown, and `house.assert_feed_in_cap_held()` at
once. `house.breaches` lists each run of steps past the cap with its worst
export. Pass `feed_in_cap_kw=` to `House` to judge from the first step.

`house.silence("meter")` cuts the line to the grid meter, `"inverter"` or
`"battery"`: its reads and writes fail while the rest of the household runs on,
so a test can require that a limit is kept without it. `house.answer("meter")`
restores it.

```text
HemsError: grid export went past the 4.00 kW feed-in cap in 23 step(s), 1 run(s); worst 6.50 kW

  runs:
    10:00:32–10:00:52 (20 s)  worst 6.50 kW at 10:00:37
  readings: …
```

## A lost limit is a failure

A HEMS that acknowledges a limit and then lets every device run past it has
lost the curtailment, and a test that only checks the acknowledgement passes.
`box.watch(house)` records each limit the HEMS acknowledges on the household;
`house.limit_import(4.2)` records one by hand. Once a limit's response time has
passed (`response=`, 15 s by default, `et.RESPONSE_S`), any reading past it is
a `LostLimit`, raised where a feed-in breach is: on exit, at teardown, or at
once with `house.assert_limits_taken()`. A feed-in cap counts too. A limit
lifted before its response time ends is not judged.

```python
def test_the_limit_is_taken(make_house, steuerbox):
    house = make_house(load_kw=6)
    steuerbox.watch(house).limit(4.2)    # acknowledged is not taken
    house.wait(60)
```

```text
LostLimit: the § 14a limit of 4.2 kW (import) set at 10:00:05 was not taken within 15 s: 6.00 kW at 10:00:21
```

## The Steuerbox API

```python
box = et.Steuerbox(trust="<HEMS SKI>")
# feed_in=True: the box speaks LPP (§ 9 EEG) as well as LPC
box.connect("192.0.2.10:4712")       # or box.listen(port=4712); box.wait_ready()
box.limit(4.2, duration=7200)        # Acknowledgement(active=True, kw=4.2, …)
box.clear()                          # deactivates the limit
box.watch(house)                     # judge acknowledged limits on the household
box.failsafe(4.2, duration=7200)     # failsafe values (2–24 h)
box.silence()                        # heartbeats stop, the connection drops
box.silence(close=False)             # the connection stays open, and silent
box.events                           # what the box saw, with times
```

The box trusts only the SKI it is given. `accept_first=True` trusts the first
peer instead; such a box may dial any address but listens only on loopback.

## The clock

`clock="wall"` runs in real time, or faster with `speed`. `clock="manual"`
moves only when the test calls `wait()`, so a simulated day takes seconds. It
suits a HEMS written in Python and stepped by the test.

## pytest options

| Option | ini key | Default |
|---|---|---|
| `--emstest-port` | `emstest_port` | a free port per household |
| `--emstest-host` | `emstest_host` | `127.0.0.1` |
| `--emstest-clock` | `emstest_clock` | `wall` |
| `--emstest-hems` | `emstest_hems` | none: the `steuerbox` fixture skips |
| `--emstest-hems-ski` | `emstest_hems_ski` | the first peer; a listening box then needs loopback |
| `--emstest-identity` | `emstest_identity` | `~/.emstest/steuerbox.pem` |

The simulated devices accept writes from anyone who reaches them, so binding
anywhere but loopback must be explicit: pass `exposed=True` in Python or
`--exposed` to `emstest house`. Setting `--emstest-host` to a non-loopback
address implies it.

## Run a household from the command line

```console
emstest house --sun 6 --load 1 --steuerbox 192.0.2.10:4712 --limit 4.2
```

This prints the address, the units and the box's SKI, then one live line:

```text
12:00:05  grid ▲  1.20 kW  pv  6.00 kW  battery ▼  3.20 kW  54%  load  1.00 kW  last write battery model 704 ✓  § 14a 4.20 kW ✓ acknowledged
```

In a terminal, `s`/`S` change the sun, `l`/`L` the load, and `q` quits. Ctrl-C
prints what was imported, exported and written. `emstest house --help` lists
the household's ratings and the box's options.

## Test ems itself

`just emstest-ems` runs the kit against `hemsd`. The suite checks that hemsd
recognises each device with `hemsd device read`, holds the § 9 EEG
feed-in cap of a roof commissioned in 2025 through a model 123 ceiling on every
step through cloud edges and load changes, and acknowledges the box's limit and
failsafe values. The tests are in `tools/emstest/tests/test_against_ems.py`, which also shows how
to configure a box for the household. `just emstest` builds the kit and runs
its own suite.

## Test other HEMS

`emstest interop evcc` and `emstest interop jeebus` run the same household and
box against evcc or jEEBus, each in a container that is removed when the run
ends. Install `emstest[peers]` for them. [Interoperability](@/docs/interop.md)
shows the results and how to reproduce them.

## What emstest does not decide

The assertions measure; they do not certify. What an installation has to hold
under § 14a EnWG, and how fast, depends on how its devices are connected, so
each test states its own bound.
