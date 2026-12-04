# ems-service

This is the shell the EMS daemons share. It handles HTTP, configuration, authentication, lifecycle, the CloudEvents envelope and Standard Webhooks delivery. The building and industrial previews use its loopback demo server.

**Internal.** This crate is no longer published. Versions up to 0.10.0 stay on crates.io. Under the stack's rule that only services speak on the wire, an envelope, a delivery and a daemon shell belong to the services. To build your own service against EMS, use [`ems-events`](../ems-events/README.md), the published catalogue.

| Endpoint | What to use it for |
|---|---|
| `/livez` | Check whether the process and its vital background loops are running. |
| `/readyz` | Inspect dependency health and last successful checks before sending traffic. |
| `/version` | Identify the running build. |
| `/metrics` | Scrape the `ems_` series (OpenMetrics text). |

Set `[service].operations` to serve these four on their own plain-HTTP listener, for the orchestrator and the scraper (OPS-1). The public port then no longer answers them. Without it, the public port does, which suits a single box on loopback.

Keep liveness and readiness probes separate. An unavailable upstream can make the service unready while its polling loop is healthy, and restarting the service in that state would interrupt recovery.

`config::load_from` accepts an environment lookup supplied by the caller. Tests can therefore exercise configuration overrides without changing process-wide variables.

## Events

`envelope::Event::new` takes a catalogued `EventType` and the site as partition key. It sets `dataschema`, `dataclassification`, `dataregulation` and `datacategory` from the catalogue and writes `time` in UTC, so a handler cannot forget any of them.

`Event::parse` refuses each of the following with its own error:

- an unknown type, or the wrong type;
- a missing attribute or an unrecognised value;
- a different schema;
- the wrong data.

`webhook::sign` and `webhook::verify` cover the message id, the timestamp and the exact body bytes. They take the caller's clock and accept timestamps within 300 seconds of it, inclusive. During key rotation, verify returns which configured key matched.

[Guide](https://hupe1980.github.io/ems/docs/security/)

## License

MIT OR Apache-2.0
