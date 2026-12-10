//! `tariffd` — fetch, reconcile, serve.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use clap::Parser;
use ems_service::{Health, Server, Shutdown, shutdown};
use ems_tariff::cache::PriceCache;
use ems_tariff::source::Source;
use tariffd::api::{Prices, router};
use tariffd::{Http, Poller, Settings, poller};
use tokio::sync::RwLock;

#[derive(Parser)]
#[command(name = "tariffd", version, about = "The hems price service")]
struct Cli {
    /// The configuration file. Absent, or absent from disk, means the defaults.
    #[arg(long, global = true, env = "EMS_TARIFFD_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Ask every configured source once and say what it covers, or why it fails.
    Check,
}

/// Every endpoint with its credential read, or why it could not be.
fn resolved_sources(
    settings: &Settings,
) -> BTreeMap<Source, anyhow::Result<tariffd::config::Endpoint>> {
    settings
        .sources
        .iter()
        .map(|(source, endpoint)| (*source, endpoint.resolved(*source)))
        .collect()
}

/// `tariffd check`. Exits non-zero unless every source works.
async fn check(settings: &Settings) -> anyhow::Result<()> {
    if settings.sources.is_empty() {
        anyhow::bail!("no source is configured: add `[sources.smard]`, which needs nothing else");
    }
    let sources = resolved_sources(settings);
    let ready = sources
        .iter()
        .filter_map(|(source, endpoint)| Some((*source, endpoint.as_ref().ok()?.clone())))
        .collect();
    let upstream = http(settings, ready)?;
    let reports = tariffd::check::check(&upstream, &sources, time::OffsetDateTime::now_utc()).await;
    for report in &reports {
        println!("{report}");
    }
    let failed = reports.iter().filter(|r| r.result.is_err()).count();
    if failed > 0 {
        anyhow::bail!("{failed} of {} sources do not work", reports.len());
    }
    if !sources.keys().any(|source| source.publishes_prices()) {
        anyhow::bail!("no configured source publishes prices: add `[sources.smard]`");
    }
    Ok(())
}

fn http(
    settings: &Settings,
    sources: BTreeMap<Source, tariffd::config::Endpoint>,
) -> anyhow::Result<Http> {
    Http::new(
        sources,
        &settings.service.http,
        std::time::Duration::from_secs(settings.request_timeout_s),
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let settings: Settings = ems_service::load(cli.config.as_deref(), "EMS_TARIFFD")?;
    if let Some(Command::Check) = cli.command {
        return check(&settings).await;
    }
    ems_service::init_tracing(
        ems_service::identity!(),
        &settings.service.log_filter,
        settings.service.log_json,
    );
    if settings.sources.is_empty() {
        // Not an error and not a silence: a `tariffd` with nothing to fetch will
        // never become ready, and saying so once at startup is cheaper than
        // working it out from a readiness probe at three in the morning.
        tracing::warn!("no price sources are configured; this service cannot become ready");
    }

    // The curated Modul 3 catalogue, validated before a socket exists: a fleet
    // serving windows nobody may sell is a whole Netzgebiet priced against a
    // tariff nobody may be billed on (D126, at scale).
    let catalogue = Arc::new(tariffd::Catalogue::curate(&settings.modul3)?);
    if !catalogue.is_empty() {
        tracing::info!(
            calendars = catalogue.len(),
            "the Modul 3 catalogue is curated"
        );
    }

    let cache = Arc::new(RwLock::new(PriceCache::new()));
    // The grid's own carbon intensity, kept beside the prices. One publisher,
    // so nothing to reconcile — see `ems_tariff::cache::CarbonCache`.
    let carbon = Arc::new(RwLock::new(ems_tariff::cache::CarbonCache::new()));
    let health = Health::new();
    health.bad("prices", "no fetch has succeeded yet");

    let sources = resolved_sources(&settings)
        .into_iter()
        .map(|(source, endpoint)| {
            let endpoint = endpoint.with_context(|| format!("[sources.{}]", source.name()))?;
            Ok((source, endpoint))
        })
        .collect::<anyhow::Result<_>>()?;
    let upstream = http(&settings, sources)?;
    let poller = Poller::new(
        upstream,
        settings.sources.keys().copied(),
        time::OffsetDateTime::now_utc(),
        time::Duration::seconds(settings.poll_interval_s as i64),
        time::Duration::seconds(settings.max_backoff_s as i64),
    );

    let (signal, trigger) = Shutdown::channel();
    tokio::spawn(shutdown::on_signal(trigger));
    // **Vital**: this is the loop every box in the fleet asks for a price curve
    // every five minutes. A tariffd whose fetch loop has died serves yesterday's
    // prices and answers `/livez` with a 200, so nothing restarts it and every
    // household plans against a day that has already happened (D132).
    health.vital(
        "fetch",
        signal.clone(),
        fetch_loop(
            poller,
            Arc::clone(&cache),
            Arc::clone(&carbon),
            health.clone(),
            settings.ready_slots,
            signal.clone(),
        ),
    );

    // The two surfaces answer from the same cache, so they cannot disagree. The
    // MCP one is off unless an operator switched it on: an endpoint that speaks
    // to whatever can reach it is one somebody should have to ask for.
    let mut app = router(Prices::new(cache.clone()).with_carbon(Arc::clone(&carbon)))
        .merge(tariffd::modul3::router(catalogue));
    if settings.mcp.enabled {
        let auth = ems_service::McpAuth::gated(&settings.mcp)?;
        app = app.merge(tariffd::mcp_server::router(
            Arc::new(tariffd::mcp_server::State { cache }),
            auth,
            ems_service::mcp::cancel_on(&signal),
        )?);
        tracing::info!("the Model Context Protocol surface is mounted at /mcp");
    }

    Server::new(
        ems_service::identity!(),
        settings.service.clone(),
        health,
        app,
    )
    .run_until(signal)
    .await?;
    Ok(())
}

/// Ask, merge, sleep, repeat — until the process is asked to stop.
///
/// The readiness it publishes is computed from what the **cache covers**, not
/// from whether the last request returned. A daemon whose upstream is down but
/// which still holds tomorrow can serve every plan the box will make today, and
/// taking it out of rotation for that would be taking a working service away.
async fn fetch_loop(
    mut poller: Poller<Http>,
    cache: Arc<RwLock<PriceCache>>,
    carbon: Arc<RwLock<ems_tariff::cache::CarbonCache>>,
    health: Health,
    ready_slots: usize,
    signal: Shutdown,
) {
    loop {
        let now = time::OffsetDateTime::now_utc();
        let answers = poller.ask(now).await;
        let outcome = poller.take(
            answers,
            &mut *cache.write().await,
            &mut *carbon.write().await,
            now,
        );
        for (source, why) in &outcome.failed {
            tracing::warn!(source = source.name(), why, "a price source did not answer");
        }
        if !outcome.stale.is_empty() {
            tracing::info!(sources = ?outcome.stale, "answered with nothing new");
        }

        {
            let guard = cache.read().await;
            if poller::is_ready(&guard, now, ready_slots) {
                health.good("prices", now);
            } else {
                health.bad(
                    "prices",
                    format!(
                        "only {:.0} % of the next {ready_slots} quarter hours are priced",
                        poller::coverage(&guard, now, ready_slots) * 100.0
                    ),
                );
            }
        }

        // Sleep until the next source is due, or a minute if none is scheduled
        // — a service with nothing configured should still notice a shutdown.
        let wait = poller
            .next_due()
            .map_or(time::Duration::minutes(1), |due| due - now)
            .max(time::Duration::seconds(1));
        let sleep = tokio::time::sleep(std::time::Duration::from_secs(
            wait.whole_seconds().max(1).unsigned_abs(),
        ));
        tokio::select! {
            () = sleep => {}
            () = signal.clone().wait() => {
                tracing::info!("fetch loop stopping");
                return;
            }
        }
    }
}
