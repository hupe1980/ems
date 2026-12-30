+++
title = "Interoperability"
description = "How evcc and jEEBus handle a § 14a EEBUS LPC limit, its expiry, failsafe values and a silent control box, tested with emstest."
weight = 14

[extra]
meta_title = "evcc and jEEBus: § 14a EEBUS test results"
group = "Integration and operations"
+++

**evcc 0.321.0 passes all six § 14a LPC steps. jEEBus 1.1.0 takes the limit and
lets it expire, but falls back to the wrong failsafe value when the control box
goes silent.**

This page records how third-party home energy managers respond when a network
operator's control box limits a household under § 14a EnWG over EEBUS LPC.
[emstest](@/docs/emstest.md) puts each manager, or peer, in front of a
simulated household and Steuerbox, runs six steps and reads what the peer
reports about itself. The results describe behaviour; they are not a statement
of compliance with § 14a EnWG.

## The six LPC steps

| Step | The box | Passes when the peer |
|---|---|---|
| connection | listens for the peer, trusting its SKI | opens a SHIP session within 30 s |
| limit | writes 4.2 kW for 90 s | reports the limit and brings its loadpoint under it within one control cycle |
| acknowledgement | the same write | acknowledges 4.2 kW |
| expiry | waits out the 90 s | lifts the limit by itself |
| failsafe values | writes 4.2 kW for 2 h | accepts both values |
| silence | stops its heartbeat, keeps the connection open | falls back to the failsafe 4.2 kW within LPC's heartbeat timeout |

Without a session there is nothing to limit, so a failed connection ends the
run with that one row and the reason the handshake gave.

## Reproduce the results

Running a peer needs a container runtime such as Docker or Podman. emstest
starts each peer through testcontainers, publishes its ports on loopback only
and removes the container when the run ends; a reaper container removes it
even when the run is killed.

```bash
just emstest-peer evcc          # runs the steps and rewrites the evcc table below
just emstest-peer jeebus check  # fails if the page records otherwise
```

CI runs the check for every peer and fails when this page differs from
what the pinned peer does. From Python, install `emstest[peers]`, set
`EMSTEST_PEERS=evcc,jeebus`, and the `evcc` and `jeebus` pytest fixtures give
each peer with its own box as `evcc.box` or `jeebus.box`.

## evcc results

evcc applies a § 14a limit to a circuit, so the test configuration gives its
loadpoint one; without it, evcc reports itself limited while the loadpoint
keeps drawing full current. evcc 0.321.0 intermittently refuses the failsafe
duration with SPINE error 1 ("write not approved in time by application"),
in roughly two runs out of five. The step then writes the value again, and the
run's log records how many writes it took.

<!-- emstest:interop:evcc -->
**evcc 0.321.0**, run 2026-12-15

| Step | Outcome | What the peer did |
|---|---|---|
| connection | ✅ passed | opens a SHIP session with the box over mutual TLS |
| limit | ✅ passed | reports itself limited to 4.2 kW; its loadpoint goes from 11.0 kW to 4.1 kW within one control cycle |
| acknowledgement | ✅ passed | acknowledged 4.2 kW for 90 s |
| expiry | ✅ passed | lifts the limit when its duration ends |
| failsafe values | ✅ passed | accepts 4.2 kW for at least 2 h |
| silence | ✅ passed | falls back to the failsafe 4.2 kW within 2 min of silence |
<!-- /emstest:interop:evcc -->

## jEEBus results

jEEBus, the Java EEBUS stack of Fraunhofer ISE, stands in with its
Controllable System demo, the LPC and LPP side of a device. It publishes no
image, so emstest builds v1.1.0 from its pinned commit. The demo controls no
load, so the limit row shows the state it reports, not a load coming down.

The demo needs a box that speaks LPP as well as LPC. Both use cases share one
LoadControl feature there, and each checks every write against its own
partner's heartbeat. A box that speaks LPC alone has every limit refused with
SPINE error 7 ("no Heartbeat was received in time"), however often it writes.
emstest therefore runs this peer with `Steuerbox(feed_in=True)`.

When the box goes silent, the demo's consumption side falls back to the failsafe
value of its feed-in side. The box writes 4.2 kW for consumption and 0 kW for
feed-in, and both sides then report 0 kW; with 7 kW for feed-in, both report
7 kW. A household would lose the power § 14a guarantees it, or draw more than
the operator set.

jEEBus offers one TLS cipher suite, `TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256`,
the one SHIP mandates. The box and [ems's gateway](@/docs/devices.md#connect-eebus-devices)
offer it last, after the AES-GCM and ChaCha20-Poly1305 suites.

<!-- emstest:interop:jEEBus -->
**jEEBus 1.1.0**, run 2026-12-29

| Step | Outcome | What the peer did |
|---|---|---|
| connection | ✅ passed | opens a SHIP session with the box over mutual TLS |
| limit | ✅ passed | reports itself limited to 4.2 kW |
| acknowledgement | ✅ passed | acknowledged 4.2 kW for 90 s |
| expiry | ✅ passed | lifts the limit when its duration ends |
| failsafe values | ✅ passed | accepts 4.2 kW for at least 2 h |
| silence | ❌ failed | falls back to 0.0 kW, not to the failsafe 4.2 kW |
<!-- /emstest:interop:jEEBus -->

## Planning benchmark

Interoperability with a control box says nothing about how well a manager
plans. For that, ems replays the published
[SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark)
houses with `hemsd benchmark`, beside grid-only, self-consumption and
perfect-foresight rows on the same quarter hours:
[results and how to reproduce them](@/docs/simulation.md#replay-a-benchmark-scenario).

## FlexMeasures on the same days {#flexmeasures}

[FlexMeasures](https://flexmeasures.io) 1.2.2 schedules storage with its own
optimizer. It and ems were given the same house (10 kWp, a 20 kWh battery), the
same prices, load and PV, a 24-hour horizon and a new plan every hour, and one
evaluator settled both. Cost per day in the price file's unit, where a negative
cost is money earned, recorded 2026-12-29:

| Day | ems, foresight | FlexMeasures, foresight | ems as a box | ems, foresight, 5 kW limit | FlexMeasures, foresight, 5 kW limit | ems as a box, 5 kW limit |
|---|---:|---:|---:|---:|---:|---:|
| 2024-06-01 | −5.449 | −5.449 | −5.240 | −5.371 | −5.371 | −5.184 |
| 2024-06-02 | −5.273 | −5.273 | −5.320 | −5.194 | −5.194 | −5.239 |
| 2024-06-03 | −5.049 | −5.049 | −5.007 | −4.979 | −4.979 | −4.951 |

**Told the same, both find the same optimum**, to a tenth of a cent a day, with
the connection open and with feed-in limited to 5 kW. Both keep that limit and
the battery's power and charge window in every quarter hour.

"ems as a box" plans from its own forecasts. It gives up 4 % on the first day,
without any history of the house, and less than 1 % on the third. It starts the
second day with energy kept from the first, so compare the three days together.

`tools/flexmeasures/compare.py` runs both and writes the figures.

## Add a peer

A peer is one class in `emstest.peers` that says how to configure the manager
for a household and a box, how to start it from its pinned image and how to
read its state; the six steps are shared.
