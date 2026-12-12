+++
title = "Testing with emstest"
description = "emstest, a Python test kit on ems's crates: a SunSpec household and a § 14a Steuerbox over EEBUS LPC, for any home energy manager."
weight = 13

[extra]
group = "Integration and operations"
+++

`emstest` tests a home energy manager from pytest: ems's own `hemsd`, or any
other. It puts on the wire the household the HEMS manages: a PV inverter, a
battery and the grid connection meter, all SunSpec over Modbus TCP. Above it
sits the network operator's control box, which sends § 14a power limits over
EEBUS LPC. The test changes the sun and the load, writes a limit, and asserts
on what the household did.

```console
pip install emstest
```

No runtime dependencies. One abi3 wheel per platform for Python 3.11 and
later. `AssertionError` means the HEMS is wrong, `ValueError` that the test is,
`OSError` that the machine is (a port already taken, for example).

The devices and the box are built on ems's crates: the SunSpec register images
the virtual house serves, `ems-sim`'s battery and inverter physics, and
`eebus`'s Energy Guard over SHIP with mutual TLS. They speak only public
protocols.

## A first test

```python
def test_the_battery_takes_the_surplus(house):   # started, and stopped after
    house.sun_kw = 6
    house.load_kw = 1
    house.wait(30)
    assert house.reading.battery_kw > 4
```

`pytest` runs it without configuration. The household listens on a free
loopback port:

| Unit | Device | SunSpec models |
|---|---|---|
| 1 | Inverter | 1, 103, 123 (ceiling), 701 |
| 2 | Connection meter | 1, 203 |
| 3 | Battery | 1, 802, 704 (setpoint), 701 |

Without a setpoint, the battery manages itself like a hybrid inverter: it
stores the surplus and covers the deficit. A model 704 setpoint takes over and
reverts after 30 seconds unless it is renewed. A model 123 ceiling holds the
roof down. `house.writes` records every write the HEMS made, with the model,
the point and the answer.

## Hold a HEMS to a limit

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

Set up the HEMS once: read Modbus TCP from port 1502, units 1 to 3, and trust
the box's SKI. `emstest ski` prints it, and so does the pytest header of a run
that names a HEMS. The identity is kept in `~/.emstest/steuerbox.pem`, or in
`$EMSTEST_IDENTITY`, so the SKI stays the same between runs.

A failure shows its evidence. For a bound broken while it had to hold, that is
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

LPC lets an Energy Guard write at most once every five minutes (implementation
guide §2.10, enforced by `eebus`). A second `limit()` sooner than that raises a
`ValueError` that says when the box may write again. `steuerbox.next_write_in()`
gives the same figure.

## The box

```python
box = et.Steuerbox(trust="<HEMS SKI>")
box.connect("192.0.2.10:4712")       # or box.listen(port=4712); box.wait_ready()
box.limit(4.2, duration=7200)        # Acknowledgement(active=True, kw=4.2, …)
box.clear()                          # deactivates the limit
box.failsafe(4.2, duration=7200)     # failsafe limit and duration minimum (2–24 h)
box.silence()                        # heartbeats stop, the connection drops
box.silence(close=False)             # the connection stays open, and silent
box.events                           # what the box saw, with times
```

The box trusts only the SKI it is given. `accept_first=True` takes the first
peer instead, and is allowed only on loopback.

## The clock

`clock="wall"` runs in real time, or faster with `speed`. `clock="manual"`
moves only when the test calls `wait()`, and a day then takes seconds. It suits
a HEMS written in Python and stepped by the test.

## Options

| Option | ini key | Default |
|---|---|---|
| `--emstest-port` | `emstest_port` | a free port per household |
| `--emstest-host` | `emstest_host` | `127.0.0.1` |
| `--emstest-clock` | `emstest_clock` | `wall` |
| `--emstest-hems` | `emstest_hems` | none: the `steuerbox` fixture skips |
| `--emstest-hems-ski` | `emstest_hems_ski` | the first peer, loopback only |
| `--emstest-identity` | `emstest_identity` | `~/.emstest/steuerbox.pem` |

Binding anywhere but loopback needs `exposed=True` (`--exposed` on the command
line), because the simulated devices take writes from anyone who reaches them.

## On the desk

```console
emstest house --sun 6 --load 1 --steuerbox 192.0.2.10:4712 --limit 4.2
```

This prints the address, the units and the box's SKI, then one live line:

```text
12:00:05  grid ▲  1.20 kW  pv  6.00 kW  battery ▼  3.20 kW  54%  load  1.00 kW  last write battery model 704 ✓  § 14a 4.20 kW ✓ acknowledged
```

On a terminal, `s`/`S` change the sun, `l`/`L` the load, and `q` quits. Ctrl-C
prints what was imported, exported and written.

## Against ems itself

`just emstest-ems` runs the kit against `hemsd`. hemsd recognises each device
with `hemsd device read`, holds a 2025 roof's § 9 EEG feed-in cap through a
model 123 ceiling, and acknowledges the box's limit and failsafe values. The
tests are in `tools/emstest/tests/test_against_ems.py`, which also shows how
to configure a box for the household. `just emstest` builds the kit and runs
its own suite.

## What it does not decide

The assertions measure. What an installation has to hold under § 14a EnWG, and
how fast, depends on how its devices are connected, so the test states the
bound.
