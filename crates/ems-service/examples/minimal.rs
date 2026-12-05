//! The smallest daemon on the shell: configuration, logging, one route, a
//! background task the health surface watches, metrics and a clean shutdown.
//!
//! ```sh
//! cargo run -p ems-service --example minimal
//! curl -s localhost:7979/hello        # {"greeting":"hello","ticks":3}
//! curl -s localhost:7979/readyz       # ready once the ticker has run
//! curl -s localhost:7979/metrics      # request counts and latencies
//! ```
//!
//! Configure it with `minimal.toml` (`--` then a path) or the environment:
//! `MINIMAL_LISTEN=127.0.0.1:8000`, `MINIMAL_LOG_FILTER=debug`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::{Json, Router, extract::State, routing::get};
use ems_service::{Health, Server, Shutdown};

/// The daemon's own settings, with the shell's under `[service]`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Settings {
    service: ems_service::Settings,
    greeting: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            service: ems_service::Settings {
                // Loopback, like the shell's own default: exposing a daemon is
                // a decision the operator writes down.
                listen: ([127, 0, 0, 1], 7979).into(),
                ..ems_service::Settings::default()
            },
            greeting: "hello".into(),
        }
    }
}

impl AsMut<ems_service::Settings> for Settings {
    fn as_mut(&mut self) -> &mut ems_service::Settings {
        &mut self.service
    }
}

#[derive(Clone)]
struct App {
    greeting: Arc<str>,
    ticks: Arc<AtomicU64>,
}

async fn hello(State(app): State<App>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "greeting": &*app.greeting,
        "ticks": app.ticks.load(Ordering::Relaxed),
    }))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).map(std::path::PathBuf::from);
    let settings: Settings = ems_service::load(path.as_deref(), "MINIMAL")?;
    ems_service::init_tracing(
        ems_service::identity!(),
        &settings.service.log_filter,
        settings.service.log_json,
    );

    let app = App {
        greeting: settings.greeting.into(),
        ticks: Arc::default(),
    };
    let health = Health::new();
    // Not ready until the work it exists for has happened once.
    health.bad("ticker", "has not ticked yet");

    let (shutdown, trigger) = Shutdown::channel();
    tokio::spawn(ems_service::shutdown::on_signal(trigger));

    // A background loop the liveness probe watches: if it ends on its own or
    // panics, `/livez` turns red and the orchestrator restarts the process.
    let ticks = Arc::clone(&app.ticks);
    let ticker = health.clone();
    let stop = shutdown.clone();
    health.vital("ticker", shutdown.clone(), async move {
        let mut every = tokio::time::interval(Duration::from_secs(1));
        while !stop.is_triggered() {
            every.tick().await;
            ticks.fetch_add(1, Ordering::Relaxed);
            ticker.good("ticker", time::OffsetDateTime::now_utc());
        }
    });

    let router = Router::new().route("/hello", get(hello)).with_state(app);
    Server::new(ems_service::identity!(), settings.service, health, router)
        .run_until(shutdown)
        .await?;
    Ok(())
}
