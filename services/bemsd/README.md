# bemsd

Building energy management on a shared grid connection, shown on synthetic data. bemsd shows whether a requested charging reduction was delivered, how much capacity heating keeps, and how an energy-sharing community's generation is allocated.

It is a demonstration on loopback: its replays are read-only, and the building day commands simulated devices only.

```sh
cargo run -p bemsd -- building                     # a Mietshaus under a § 14a instruction
cargo run -p bemsd -- demo                         # charging and heating, port 8081
cargo run -p bemsd -- community --viewer member-a  # community allocation, port 8083
```

## Control a rented building

`building` runs a Mietshaus day: a heat pump, six tenants' wallboxes over OCPP 1.6J and a 30 kWp roof behind one 63 A connection. From 18:00 to 20:00 the network operator dims the connection to the EMS minimum for its devices, 18.06 kW `[BK6-22-300 A1 4.5.2]`, and the household guard splits it each minute. A wallbox runs at 6 A or not at all, the tenancy agreement's priority decides who waits, and a station that does not confirm its charging profile is counted at its nameplate. The journal lists every limit each device received, by device id, with time, value, reason and confirmation; `--json` prints the day as one document.

## Replay a charging reduction

`demo` starts two simulated charging stations and a charging management system on loopback; they exchange OCPP 1.6J messages over WebSockets. [Open the 24 kW request](http://127.0.0.1:8081/?case=delayed-arrival&moment=requested) and step through the incident with **Weiter** and **Zurück**. Each step shows what was known at that moment: which station's reading had arrived, and whether the bank's delivery was confirmed by the deadline.

[Replay a station restart](http://127.0.0.1:8081/?case=station-rejoin&moment=deadline) to follow one station disconnecting, reconnecting and delivering its buffered reading. **Nachweis je Ladestation** gives each station's profile response, power and receipt time, and **Beispielfall wechseln** switches to an exceedance, a stale reading or an incomplete bank. The [JSON view](http://127.0.0.1:8081/v1/demo/building?case=delayed-arrival&moment=deadline) takes the same `case` and `moment`; without a moment it selects the handover.

## Heating reserve

Open [Heizreserve](http://127.0.0.1:8081/comfort) in the running demo. A simulated BACnet zone sensor decides how much of the connection the charging bank may draw: with a valid reading the bank gets its full share, with a sensor fault part of it is kept back for heating, and without valid evidence the reserve holds. Each row shows both stations' measured total and the age of the last reliable reading. [JSON receipt](http://127.0.0.1:8081/v1/demo/building/comfort)

In the sensor-fault case, **KNX-Zähler am Ladeabgang vergleichen** compares the station total with a KNX feeder meter that agrees, reads higher or has expired. The comparison does not change the charging limit.

## Community allocation

`community` replays an energy-sharing community under § 42c EnWG for one signed-in viewer (`member-a`, `member-b`, `coordinator` or `former-member`). Open [the member view](http://127.0.0.1:8083/) and enter the temporary login printed in the terminal. The coordinator view compares a static and a cascading allocation key on the same supply; **Messlücke** shows the final allocation held until a missing meter reading arrives, and **Welche Messung entscheidet?** shows which reading settles it. The [JSON view](http://127.0.0.1:8083/v1/demo/community?case=cascading) uses the same credential.

[Getting started](https://hupe1980.github.io/ems/docs/getting-started/) · [Demo API](https://hupe1980.github.io/ems/docs/api/#building-demo)

## Licence

MIT OR Apache-2.0
