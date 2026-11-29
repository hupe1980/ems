# ems-events

These are the CloudEvents types EMS sends. Each type has a name, a versioned schema URI and a data classification, and the crate includes a wildcard matcher. Use it to build your own service against EMS. It has no dependencies with default features, it is `no_std`, and its MSRV is 1.85.

```console
$ cargo add ems-events
```

```rust
use ems_events::{EventType, matches};

let kind: EventType = "de.ems.grid.lpc.limit.received".parse()?;
assert!(matches("de.ems.grid.*", kind.as_str()));
assert_eq!(kind.dataschema(), "https://hupe1980.github.io/ems/contracts/events/v1/de.ems.grid.lpc.limit.received.json#/properties/data");
# Ok::<(), ems_events::UnknownEventType>(())
```

| Type | Sent by → to | Classification |
|---|---|---|
| `de.ems.grid.lpc.limit.received`, `…limit.released`, `…failsafe.entered`, `…failsafe.left` | gateway → subscribers | confidential · GDPR · standard |
| `de.ems.grid.lpp.limit.received` | gateway → subscribers | confidential · GDPR · standard |
| `de.ems.device.lost`, `de.ems.device.deviation.detected` | gateway → subscribers | confidential · GDPR · standard |
| `de.ems.site.goal.at-risk`, `de.ems.site.day.closed` | gateway → subscribers | confidential · GDPR · standard |
| `de.ems.test.ping` | gateway → subscribers | internal |
| `de.ems.site.day.reported`, `de.ems.site.departure.rehearsed` | gateway → fleet | confidential · GDPR · standard |

Every type in this list is sent by something, and `cargo xtask check-events` fails on any type nothing sends.

Each event arrives with:

- `dataschema`, its schema URI;
- `partitionkey`, the site the event is about;
- `dataclassification`;
- `dataregulation` and `datacategory`, for personal data.

Refuse an event that has a classification value you do not recognise. The schemas describe the whole envelope, and each one is closed against extra members. [Event schemas](https://github.com/hupe1980/ems/tree/main/schemas/events) · [Events guide](https://hupe1980.github.io/ems/docs/api/#events-out)

Enable `serde` for the typed `departure::SimulatedDeparture` payload, and `schemars` for its JSON Schema.

## License

MIT OR Apache-2.0
