# emstest

Test a home energy manager from pytest. emstest puts the household it manages
on the wire: a PV inverter, a battery and the grid connection meter, all
SunSpec over Modbus TCP. It also puts the network operator's control box above
it, sending § 14a power limits over EEBUS LPC. Point your HEMS at them, change
the sun and the load, write a limit, and assert on what the household did.

```
pip install emstest
```

No runtime dependencies. One abi3 wheel per platform for Python 3.11 and later.

The devices and the box are [ems](https://github.com/hupe1980/ems)'s own: its
SunSpec register images, its battery and inverter physics, and `eebus`'s Energy
Guard over SHIP with mutual TLS. They speak only public protocols, so they
test any HEMS (OpenEMS, evcc, your own, or ems itself).

## Sixty seconds

```python
import emstest as et


def test_the_battery_takes_the_surplus(house):  # a fixture: started, stopped after
    house.sun_kw = 6
    house.load_kw = 1
    house.wait(30)
    assert house.reading.battery_kw > 4
```

`pytest` runs it with no configuration. The household listens on a free
loopback port. Unit 1 is the inverter (SunSpec models 1, 103, 123 and 701),
unit 2 the connection meter (1 and 203) and unit 3 the battery (1, 802, 704
and 701).

## Hold your HEMS to a limit

```python
def test_a_limit_is_held(house, steuerbox):  # steuerbox: connected to your HEMS
    house.load_kw = 9  # something your HEMS has to curb
    ack = steuerbox.limit(4.2)  # § 14a reduction over EEBUS LPC
    assert ack.active and ack.kw == 4.2
    house.assert_import_at_most(4.2, within=15, hold=60)
```

```
pytest --emstest-port 1502 --emstest-hems 192.0.2.10:4712 --emstest-hems-ski "1A2B 3C4D …"
```

Configure your HEMS once:

- Read Modbus TCP from `127.0.0.1:1502`, units 1, 2 and 3.
- Trust the box's SKI. `emstest ski` prints it, and so does the header of a
  pytest run that names a HEMS.
  It is kept in `~/.emstest/steuerbox.pem` (or `$EMSTEST_IDENTITY`), so it does
  not change between runs.

LPC lets an Energy Guard write each data point at most once every five minutes
(implementation guide §2.10), a minute later after each refusal (§2.5). A
`limit()` or `failsafe()` that `eebus` holds past its timeout raises a
`ValueError` that says when it goes out and why; the box keeps it and writes it
then. `steuerbox.next_write_in()` gives the
seconds until the limit last required goes out.

When something fails, the message shows the evidence:

```
AssertionError: grid import ≤ 4.20 kW was not reached within 15 s (at worst 12:00:07  grid  +9.53 kW …)

  readings:
    12:00:12  grid  +9.51 kW  pv  0.00 kW  battery  +0.00 kW  50%  load  9.00 kW
    …
  writes from the HEMS:
    (the HEMS wrote nothing)
```

An `AssertionError` (`emstest.HemsError`, `LimitRefused`, `NoAnswer`,
`NotConnected`) means the HEMS is wrong. A `ValueError` means the test is:
a negative bound, a SKI that is not one, a non-loopback address without
`exposed=True`. An `OSError` means the machine is, for example a port that is
already taken.

## The box

```python
box = et.Steuerbox(trust="<HEMS SKI>", identity="steuerbox.pem")
box.connect("192.0.2.10:4712")  # or: box.listen(port=4712); box.wait_ready()
box.limit(4.2, duration=7200)  # → Acknowledgement(active=True, kw=4.2, …)
box.clear()  # deactivates the limit
box.failsafe(4.2, duration=7200)  # failsafe values (2–24 h), after the limit
box.silence()  # stops heartbeats and drops the connection
box.silence(close=False)  # …or holds the connection open and stays quiet
box.events  # what the box saw
```

The box trusts only the SKI it is given. `accept_first=True` takes the first
peer instead; such a box may dial any address but listen only on loopback. `feed_in=True` makes the box the
Energy Guard of LPP (§ 9 EEG) as well as LPC; some devices take no limit from a
box that speaks LPC alone.

## The household

```python
house = et.House(
    pv_kw=8,
    battery_kwh=10,
    battery_kw=5,
    soc=0.5,
    sun_kw=0,
    load_kw=0.5,
    clock="wall",
    speed=1,
    port=0,
)
house.address, house.units  # where to point the HEMS
house.sun_kw = 6
house.load_kw = 2  # the scenario
house.reading  # Reading: grid, PV, battery, SoC, load, counters
house.history()  # one Reading per second, the last 24 h
house.writes  # every Modbus write the HEMS made, with its answer
house.wait(60)  # wall clock: sleeps; manual clock: steps at once
house.wait_until(lambda r: r.soc > 0.8, within=3600)
house.assert_import_at_most(4.2, within=15, hold=60)
house.assert_export_at_most(0, within=15)
house.feed_in_cap_kw = 5.88  # from now on, every step is judged against it
house.breaches  # each run of steps past the cap, with its worst export
house.assert_feed_in_cap_held()
house.limit_import(4.2)  # a § 14a limit on import, judged after 15 s
house.assert_limits_taken()  # LostLimit: a limit no device took
house.silence("meter")  # its line is cut: is the limit still kept?
house.answer("meter")
```

A household with a feed-in cap fails its test on any step past it: a
`with House(...)` block on exit, a fixture's household at teardown. Every
physics step counts, not only the recorded seconds. A limit the HEMS
acknowledged but no device took fails the same way, as `LostLimit`:
`box.watch(house)` records each acknowledged limit on the household.

Without a setpoint, the battery manages itself like a hybrid inverter: it stores
the surplus and covers the deficit. A model 704 setpoint takes over and reverts
after 30 seconds unless it is renewed. A model 123 ceiling holds the roof down.
Counters (`imported_kwh` and the others) are the meter's registers as exact
`Decimal`s.

`clock="manual"` moves time only when the test calls `wait()`. That suits a
HEMS written in Python and driven from the test, and a day runs in seconds.

## On the desk

```
emstest house --sun 6 --load 1 --steuerbox 192.0.2.10:4712 --limit 4.2
```

This prints the address, the units and the box's SKI, then one live line:

```
12:00:05  grid ▲  1.20 kW  pv  6.00 kW  battery ▼  3.20 kW  54%  load  1.00 kW  last write battery model 704 ✓  § 14a 4.20 kW ✓ acknowledged
```

On a terminal, `s`/`S` change the sun, `l`/`L` the load, and `q` quits.

## pytest options

| Option | ini key | Default |
|---|---|---|
| `--emstest-port` | `emstest_port` | a free port per household |
| `--emstest-host` | `emstest_host` | `127.0.0.1` |
| `--emstest-clock` | `emstest_clock` | `wall` |
| `--emstest-hems` | `emstest_hems` | none: the `steuerbox` fixture skips |
| `--emstest-hems-ski` | `emstest_hems_ski` | the first peer; a listening box then needs loopback |
| `--emstest-identity` | `emstest_identity` | `~/.emstest/steuerbox.pem` |

## Against other HEMS

```
pip install 'emstest[peers]'
emstest interop evcc --write interop.md
emstest interop jeebus --check interop.md
```

Each peer runs in a container through testcontainers (Docker or Podman), ports
on loopback only, and is removed afterwards, even when the run is killed. evcc
comes from an image pinned by digest, jEEBus is built from a pinned commit. The
six steps are connection, limit, acknowledgement, expiry, failsafe values and a
silent box. `--write` puts the result table into each page; `--check` exits 1
when a page says otherwise. In pytest, set `EMSTEST_PEERS=evcc,jeebus` for the
`evcc` and `jeebus` fixtures.

Each peer is a class in `emstest.peers` that configures, starts and reads
one HEMS; the steps are shared. [Interoperability results](https://hupe1980.github.io/ems/docs/interop/)

## What it does not decide

The assertions measure. What an installation has to hold under § 14a EnWG, and
how fast, depends on how its devices are connected. So the test states the
bound and the household checks it.

[Testing with emstest](https://hupe1980.github.io/ems/docs/emstest/)

## Licence

MIT OR Apache-2.0.
