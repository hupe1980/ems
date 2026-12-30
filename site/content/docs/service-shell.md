+++
title = "Writing a service on the shell"
description = "Build a Rust daemon on ems-service, the shell every ems service uses: TOML and env configuration, health probes, metrics, MCP, webhooks and graceful shutdown."
weight = 19

[extra]
group = "Integration and operations"
+++

`ems-service` is the Rust crate every ems daemon is built on, and you can build a service of your own on it. It handles what every daemon repeats — configuration, logging, health probes, Prometheus metrics, caller authentication, an MCP endpoint and graceful shutdown — and knows nothing about energy. It builds on axum and tokio:

```toml
[dependencies]
ems-service = "0.23"
axum = "0.8"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
serde = { version = "1", features = ["derive"] }
```

## A complete daemon

The crate's `minimal` example is a whole service. Run it and query it:

```sh
cargo run -p ems-service --example minimal
curl -s localhost:7979/hello      # {"greeting":"hello","ticks":3}
curl -s localhost:7979/readyz     # ready once the background task has run
curl -s localhost:7979/metrics    # request counts and latencies
```

It takes the five steps every service takes:

1. **Settings.** Your settings struct holds the shell's `ems_service::Settings` under `service` and implements `AsMut` for it. `ems_service::load(path, "MINIMAL")` reads the TOML file if one is given, then applies environment overrides for the shared fields, such as `MINIMAL_LISTEN` and `MINIMAL_LOG_FILTER`. An unknown key is an error.
2. **Logging.** `init_tracing(identity!(), filter, json)` starts structured logs that name the binary and its version.
3. **Health.** `Health::new()` starts empty. Mark each dependency `bad` until it has worked once and `good` after every success. `/readyz` lists every probe with its detail and the last time it was good.
4. **Background work.** Start loops with `health.vital(name, shutdown, task)`. If a vital task panics or ends unasked, `/livez` fails and the orchestrator restarts the process. A task that ends because shutdown was requested does not count as a failure.
5. **Serving.** `Server::new(identity, settings.service, health, router)` adds `/livez`, `/readyz`, `/version` and `/metrics`. Without an `operations` listener they are merged into your router, and `Server::new` panics if your router already defines one of them, so a service cannot shadow its own probe. `run_until(shutdown)` binds, serves and drains open requests within `shutdown_grace_s`.

## Configuration

The shell's settings live under `[service]` in your daemon's TOML file.

| Key under `[service]` | Default | Meaning |
|---|---|---|
| `listen` | `127.0.0.1:8080` | The service's own address. Loopback by default, so exposing a service is an explicit setting. |
| `operations` | none | A separate plain-HTTP address for `/livez`, `/readyz`, `/version` and `/metrics`. When set, the public port does not answer them. |
| `log_filter` | `info` | `tracing` filter syntax. |
| `log_json` | `false` | JSON logs for a collector. |
| `shutdown_grace_s` | `20` | Seconds to drain before connections are dropped. Match your orchestrator's grace period. |
| `[service.http]` | platform roots | Timeouts and trust anchors for outbound calls made through `ems_service::http::client`. |

Reference secrets instead of writing them into the file: `"env:MY_TOKEN"` reads an environment variable and `"file:/run/secrets/token"` reads a mounted file. A reference that cannot be resolved stops the service at start-up; it never falls back to the literal text. Secrets appear as `<redacted>` in logs and debug output.

## Health probes

Point the orchestrator's liveness check at `/livez` and its readiness check at `/readyz`, and keep the two apart. An upstream outage makes a service unready while its retry loop is still healthy; restarting it then would only interrupt the recovery. With `operations` set, give the orchestrator and the metrics scraper that address and keep it off the public network.

## Authentication, MCP, webhooks and databases

- **Callers.** `Credentials` maps bearer tokens to an `Authority`: a subject, its capabilities and the sites it may see. In a handler, `credentials.authority_in(header)` resolves the `Authorization` header, and `authority.may_read(site)` answers for one site.
- **Agents.** `mcp::router` mounts a Model Context Protocol (MCP) server at `/mcp` on the same port, behind the same credentials, so language-model clients can call your tools. Every tool must declare its autonomy level (`read` or `propose`), and the mount refuses a tool that does not. [Agents and MCP](@/docs/agents.md).
- **Webhooks.** `webhook::sign` and `webhook::verify` implement Standard Webhooks signatures over the message ID, the timestamp and the exact body bytes, using the caller's clock and a 300-second window. During key rotation, `verify` reports which key matched.
- **Updates.** `update` verifies Ed25519-signed releases for a named component and signed configurations for a named site.
- **PostgreSQL** (feature `postgres`). `Db` is a bounded connection pool with a statement timeout, a credential reference and a readiness probe, and `db::migrate` applies your migrations in order. The `testkit` feature adds a disposable database in a container for your own tests.
- **HTTPS** (feature `tls`). `Server::with_tls` serves HTTPS directly, for a service on a network with no TLS-terminating proxy in front of it.

The shell has no event catalogue. To send or receive ems CloudEvents, add `ems-events` with the feature `envelope`; [Receive events in Rust](@/docs/api.md#receive-events-in-rust) shows a receiver.
