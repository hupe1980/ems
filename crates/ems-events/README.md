# ems-events

These are the CloudEvents types EMS sends. Each type has a name, a versioned schema URI and a data classification. Use it to build your own service against EMS. With default features it has no dependencies and is `no_std`.

```console
$ cargo add ems-events
```

```rust
use ems_events::EventType;

let kind: EventType = "de.ems.grid.lpc.limit.received".parse()?;
assert_eq!(kind.dataschema(), "https://hupe1980.github.io/ems/contracts/events/v1/de.ems.grid.lpc.limit.received.json");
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

A receiver must refuse a classification value it does not recognise; `Event::parse` does. `dataschema` is the address of the JSON Schema of `data`. [Event schemas](https://github.com/hupe1980/ems/tree/main/schemas/events) · [Events guide](https://hupe1980.github.io/ems/docs/api/#events-out)

Enable `envelope` to build and read events with the code EMS sends them with. `Event::new` sets every catalogue attribute from the type. `Event::parse` refuses an invalid CloudEvent, an unknown or wrong type, a missing or unrecognised attribute, another schema and the wrong data. `Event::cloudevent` gives the event as [`cloudevents-kit`](https://docs.rs/cloudevents-kit) holds it, to match a subscription's filters or write another binding:

```rust,ignore
use ems_events::{SITE_DAY_CLOSED, envelope::Event};

let day = Event::<serde_json::Value>::parse(&body, SITE_DAY_CLOSED)?;
```

A type whose `data` follows a contract this catalogue does not own is a `RoleEvent`, declared by the service that sends it. Enable `serde` for the typed `departure::SimulatedDeparture` payload, and `schemars` for its JSON Schema. Without features the MSRV is 1.85; with them it is that of `time`.

## License

MIT OR Apache-2.0
