+++
title = "Writing a service on the shell"
description = "Build your own daemon on ems-service: configuration, health, metrics, background tasks, MCP and shutdown on one port."
weight = 18

[extra]
group = "Integration and operations"
+++

Every EMS service runs on the same shell, `ems-service`, and you can use it for a service of your own. It owns the parts every daemon repeats and knows nothing about energy. Add it next to axum and tokio:

```toml
[dependencies]
ems-service = "0.17"
axum = "0.8"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
serde = { version = "1", features = ["derive"] }
```

## A complete daemon

The example in the crate is a whole service. Run it and ask it three things:

```sh
cargo run -p ems-service --example minimal
curl -s localhost:7979/hello      # {"greeting":"hello","ticks":3}
curl -s localhost:7979/readyz     # ready once the background task has run
curl -s localhost:7979/metrics    # request counts and latencies
```

It shows the five steps every service takes:

1. **Settings.** Your settings struct holds the shell's `ems_service::Settings` under `service` and implements `AsMut` for it. `ems_service::load(path, "MINIMAL")` reads the TOML file if it exists, then lets `MINIMAL_LISTEN`, `MINIMAL_LOG_FILTER` and the other shared fields be overridden from the environment. An unknown key is an error.
2. **Logging.** `init_tracing(identity!(), filter, json)` starts structured logs that name the binary and its version.
3. **Health.** `Health::new()` starts empty. Mark each dependency `bad` until it has worked once, and `good` after every success; `/readyz` lists every probe with its detail and last good time.
4. **Background work.** Start loops with `health.vital(name, shutdown, task)`. If a vital task panics or ends while nobody asked it to, `/livez` turns red and the orchestrator restarts the process. A task that ends because shutdown was requested does not.
5. **Serving.** `Server::new(identity, settings.service, health, router)` merges `/livez`, `/readyz`, `/version` and `/metrics` into your router. It panics at start-up if your router already defines one of them, so a service cannot shadow its own probe. `run_until(shutdown)` binds, serves and drains within `shutdown_grace_s`.

## Configuration

| Key under `[service]` | Default | Meaning |
|---|---|---|
| `listen` | `127.0.0.1:8080` | The service's own port. Loopback, so exposing it is a decision you write down. |
| `operations` | none | A separate plain-HTTP port for the four operations endpoints. The public port then stops answering them. |
| `log_filter` | `info` | `tracing` filter syntax. |
| `log_json` | `false` | JSON logs for a collector. |
| `shutdown_grace_s` | `20` | Match your orchestrator's grace period. |
| `[service.http]` | platform roots | Timeouts and trust anchors for outbound calls made through `ems_service::http::client`. |

Reference secrets instead of writing them into the file: `"env:MY_TOKEN"` reads a variable and `"file:/run/secrets/token"` reads a mounted file. A reference that cannot be resolved stops the service at start-up; it never falls back to the literal text. Secrets print as `<redacted>`.

## Probes

Point liveness at `/livez` and readiness at `/readyz`, and keep the two apart. An upstream outage makes a service unready while its retry loop is healthy, and restarting it then would only interrupt the recovery. With `operations` set, give the orchestrator and the scraper that port and keep it off the public network.

## More than HTTP

- **Callers.** `Credentials` maps bearer tokens to an `Authority`: a subject, its capabilities and the sites it may see. In a handler, `credentials.authority_in(header)` resolves the `Authorization` header, and `authority.may_read(site)` answers for one site.
- **Agents.** `mcp::router` mounts an MCP server at `/mcp` on the same port, behind the same credentials. Every tool must declare its autonomy level, and the mount refuses a tool that does not.
- **Webhooks.** `webhook::sign` and `webhook::verify` implement Standard Webhooks over the message id, the timestamp and the exact body bytes, with the caller's clock and a 300-second window. During key rotation, verify reports which key matched.
- **Updates.** `update` verifies Ed25519-signed releases for a named component and signed configurations for a named site.
- **PostgreSQL** (feature `postgres`). `Db` is a bounded pool with a statement timeout, a credential reference and a readiness probe, and `db::migrate` applies your migrations in order. The `testkit` feature adds a disposable database in a container for your own tests.
- **HTTPS** (feature `tls`). `Server::with_tls` serves HTTPS directly, for a service on a network nobody else secures.

The shell knows no event catalogue. To send or receive EMS events, add `ems-events` with the feature `envelope`; [Receive events in Rust](../api/#receive-events-in-rust) shows a receiver.
