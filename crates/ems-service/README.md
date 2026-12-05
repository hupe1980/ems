# ems-service

The daemon shell the EMS services share, published for anyone writing a Rust service on axum and tokio. It owns the parts that are the same in every daemon and owns nothing about energy:

- configuration from a TOML file with environment overrides, and secrets by reference (`config`);
- structured logging (`telemetry`);
- one HTTP server with `/livez`, `/readyz`, `/version` and `/metrics` merged in, graceful shutdown, and HTTPS behind `tls` (`serve`, `health`, `shutdown`, `metrics`);
- background tasks whose failure turns liveness red (`Health::vital`);
- an outbound HTTP client with one trust decision (`http`);
- bearer credentials with capabilities and site scopes (`auth`);
- an MCP endpoint on the same port (`mcp`);
- Standard Webhooks signing and verification (`webhook`);
- signed releases and configurations (`update`);
- a PostgreSQL pool and migrations behind `postgres`, and a container fixture behind `testkit` (`db`, `testdb`).

```sh
cargo run -p ems-service --example minimal
curl -s localhost:7979/hello
curl -s localhost:7979/readyz
```

[`examples/minimal.rs`](examples/minimal.rs) is a complete daemon in about 100 lines: its own settings beside the shell's `[service]` table, one route, a background task the health surface watches, and a clean stop on `SIGINT` or `SIGTERM`.

| Endpoint | What to use it for |
|---|---|
| `/livez` | Is the process and every vital background loop running? |
| `/readyz` | May it take traffic? Every probe with its detail and last good time. |
| `/version` | Which build is running. |
| `/metrics` | Request counts and latencies, OpenMetrics text. |

Set `[service].operations` to serve these four on their own plain-HTTP listener for the orchestrator and the scraper; the public port then no longer answers them. Without it, the public port does, which suits a single box on loopback. The default `listen` is loopback: exposing a daemon is a decision the operator writes down.

Keep liveness and readiness apart. An unavailable upstream makes a service unready while its polling loop is healthy, and restarting it then would interrupt the recovery.

`config::load_from` takes the environment lookup as a function, so tests exercise overrides without changing process-wide variables.

| Feature | Adds |
|---|---|
| `tls` | HTTPS from the shell itself, for a daemon on a network nobody else secures |
| `postgres` | `Db`, the pool with statement timeout, credential reference and readiness probe |
| `testkit` | `testdb`, a disposable PostgreSQL in a container for a daemon's own tests |

[Guide](https://hupe1980.github.io/ems/docs/service-shell/)

## License

MIT OR Apache-2.0
