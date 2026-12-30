//! Binding a socket and letting go of it again.
//!
//! One function that every daemon's `main` ends in: take the router the daemon
//! built, add the three endpoints they all have, bind, serve until a signal, and
//! stop within the grace period.
//!
//! # The three endpoints
//!
//! | Path | Question | Who asks |
//! |---|---|---|
//! | `/livez` | is this process wedged? | the orchestrator, to decide whether to restart it |
//! | `/readyz` | can it serve traffic? | the orchestrator, to decide whether to route to it |
//! | `/version` | what is running here? | a person, and the fleet's own inventory |
//!
//! With `[service].operations` set they move, with `/metrics`, to that
//! operations listener and leave the public port (OPS-1): an orchestrator and a
//! scraper reach them, a household or a partner on the API does not. Without
//! it they are added *last* to the public router, so a daemon cannot shadow its
//! own health probe with a route of its own and discover it during an incident.

use std::net::SocketAddr;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use thiserror::Error;

use crate::{Health, Identity, Settings, Shutdown, shutdown};

/// Why a server could not run.
#[derive(Debug, Error)]
pub enum ServerError {
    /// The socket could not be bound — usually already in use.
    #[error("cannot bind {address}: {source}")]
    Bind {
        /// The address that was asked for.
        address: SocketAddr,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The server stopped with an error rather than because it was asked to.
    #[error("the server stopped: {0}")]
    Serve(#[source] std::io::Error),
}

/// A daemon's HTTP surface.
pub struct Server {
    settings: Settings,
    health: Health,
    router: Router,
    /// The probes and `/metrics`, when they have a listener of their own.
    operations: Option<Router>,
    /// Serve HTTPS with this configuration rather than plain HTTP.
    #[cfg(feature = "tls")]
    tls: Option<std::sync::Arc<rustls::ServerConfig>>,
}

impl Server {
    /// A server for `identity`, serving `router` on top of the shared
    /// endpoints.
    ///
    /// # Panics
    /// When `router` already defines `/livez`, `/readyz` or `/version`. The
    /// merge happens **here**, in the constructor, rather than at the moment the
    /// socket is bound — so a daemon that would shadow the orchestrator's own
    /// probe fails in `main` on the first line, loudly, instead of coming up
    /// healthy and answering the probe with something of its own. It is the one
    /// place in this crate a panic is the right answer: there is no runtime
    /// recovery from a daemon whose readiness endpoint is not its readiness.
    #[must_use]
    pub fn new(identity: Identity, settings: Settings, health: Health, router: Router) -> Self {
        let shared = shared_routes(identity, health.clone()).merge(crate::metrics::routes());
        // The recording layer is applied last so it wraps every route,
        // including the probes and `/metrics` itself: a health endpoint that has
        // stopped being answered promptly is exactly the thing worth seeing.
        let record = || axum::middleware::from_fn(crate::metrics::record);
        let (router, operations) = if settings.operations.is_some() {
            (router.layer(record()), Some(shared.layer(record())))
        } else {
            (router.merge(shared).layer(record()), None)
        };
        Self {
            settings,
            health,
            router,
            operations,
            #[cfg(feature = "tls")]
            tls: None,
        }
    }

    /// Serve HTTPS with `config` rather than plain HTTP.
    #[cfg(feature = "tls")]
    #[must_use]
    pub fn with_tls(mut self, config: std::sync::Arc<rustls::ServerConfig>) -> Self {
        self.tls = Some(config);
        self
    }

    /// The health this server reports, so background tasks can update it.
    #[must_use]
    pub fn health(&self) -> Health {
        self.health.clone()
    }

    /// Bind, serve until a signal, and return when everything in flight is done
    /// or the grace period has run out.
    ///
    /// # Errors
    /// [`ServerError::Bind`] when the address is unavailable, and
    /// [`ServerError::Serve`] when the server itself fails.
    pub async fn run(self) -> Result<(), ServerError> {
        let (signal, trigger) = Shutdown::channel();
        tokio::spawn(shutdown::on_signal(trigger));
        self.run_until(signal).await
    }

    /// The same, stopping on `signal` rather than on a process signal.
    ///
    /// This is what a test drives, and it is the same code path production
    /// takes — a shutdown reachable only by sending a real signal is a shutdown
    /// nothing covers.
    ///
    /// # Errors
    /// As [`Server::run`].
    pub async fn run_until(self, signal: Shutdown) -> Result<(), ServerError> {
        let listener = tokio::net::TcpListener::bind(self.settings.listen)
            .await
            .map_err(|source| ServerError::Bind {
                address: self.settings.listen,
                source,
            })?;
        self.serve_on(listener, signal).await
    }

    /// Serve the configured HTTP or HTTPS routes on an already bound listener.
    ///
    /// # Errors
    /// Returns an error if serving fails.
    pub async fn serve_on(
        self,
        listener: tokio::net::TcpListener,
        signal: Shutdown,
    ) -> Result<(), ServerError> {
        let Self {
            settings,
            health: _,
            router: app,
            operations,
            #[cfg(feature = "tls")]
            tls,
        } = self;

        if let (Some(address), Some(routes)) = (settings.operations, operations) {
            let listener = tokio::net::TcpListener::bind(address)
                .await
                .map_err(|source| ServerError::Bind { address, source })?;
            tracing::info!(bound = %listener.local_addr().unwrap_or(address), "operations listening");
            let stop = signal.clone();
            tokio::spawn(async move {
                let served = axum::serve(listener, routes)
                    .with_graceful_shutdown(async move { stop.wait().await });
                if let Err(e) = served.await {
                    tracing::error!(error = %e, "the operations listener stopped");
                }
            });
        }

        let bound = listener.local_addr().unwrap_or(settings.listen);
        tracing::info!(%bound, "listening");

        let grace = std::time::Duration::from_secs(settings.shutdown_grace_s);
        #[cfg(feature = "tls")]
        if let Some(config) = tls {
            tracing::info!(%bound, "serving HTTPS");
            return serve_tls(listener, app, config, signal, grace).await;
        }
        let stopping = signal.clone();
        let served = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                signal.wait().await;
                tracing::info!(grace_s = settings.shutdown_grace_s, "draining");
            })
            .into_future();
        tokio::pin!(served);

        // Serve until asked to stop; only then does the grace period start. A
        // timeout around the whole future is a server that stops answering
        // `shutdown_grace_s` after it started.
        tokio::select! {
            result = &mut served => return result.map_err(ServerError::Serve),
            () = stopping.wait() => {}
        }

        // The grace period is bounded on purpose: an unbounded one is not a
        // graceful shutdown, it is a hang that ends in the `SIGKILL` the
        // graceful path existed to avoid.
        let Ok(result) = tokio::time::timeout(grace, served).await else {
            tracing::warn!(
                grace_s = settings.shutdown_grace_s,
                "grace period expired with work still in flight"
            );
            return Ok(());
        };
        result.map_err(ServerError::Serve)
    }
}

/// The endpoints every daemon has.
fn shared_routes(identity: Identity, health: Health) -> Router {
    Router::new()
        .route("/livez", get(livez))
        .route("/readyz", get(readyz))
        .route("/version", get(version))
        .with_state(SharedState { identity, health })
}

#[derive(Clone)]
struct SharedState {
    identity: Identity,
    health: Health,
}

async fn livez(State(state): State<SharedState>) -> StatusCode {
    if state.health.is_live() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

/// Readiness answers with the **whole picture**, not a bare code.
///
/// A `503` tells an orchestrator what to do and tells a person nothing. The body
/// names every dependency, whether it is passing and when it was last good, so
/// the first thing anybody does in an incident — open the readiness endpoint —
/// is also the last thing they need to do to know which upstream is down.
async fn readyz(State(state): State<SharedState>) -> (StatusCode, axum::Json<crate::Readiness>) {
    let readiness = state.health.readiness();
    let code = if readiness.ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, axum::Json(readiness))
}

async fn version(State(state): State<SharedState>) -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "name": state.identity.name,
        "version": state.identity.version,
    }))
}

/// How long a client may take over its handshake, and over each request's head.
#[cfg(feature = "tls")]
const QUIET_CLIENT: std::time::Duration = std::time::Duration::from_secs(20);

/// Serve `app` over TLS on `listener` until `signal`, then drain for `grace`.
///
/// The same router and the same connection driver `axum::serve` uses, with a
/// TLS handshake in front: HTTP/1.1 and HTTP/2, and upgrades, so a WebSocket —
/// an S2 session — works over `wss://`. A failed handshake is one client's
/// problem and is dropped; it never stops the listener.
///
/// A client that says nothing is let go: without a bound on the handshake and
/// on the request head, a handful of open sockets on the household's network
/// holds the box's file descriptors for good.
#[cfg(feature = "tls")]
async fn serve_tls(
    mut listener: tokio::net::TcpListener,
    app: axum::Router,
    config: std::sync::Arc<rustls::ServerConfig>,
    signal: Shutdown,
    grace: std::time::Duration,
) -> Result<(), ServerError> {
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    let tracker = tokio_util::task::TaskTracker::new();
    let stopped = signal.clone().wait();
    tokio::pin!(stopped);
    loop {
        tokio::select! {
            () = &mut stopped => break,
            // Axum's own accept, which waits before trying again when the
            // process has run out of file descriptors.
            (tcp, _) = axum::serve::Listener::accept(&mut listener) => {
                let (acceptor, app, stop) = (acceptor.clone(), app.clone(), signal.clone());
                tracker.spawn(async move {
                    let Ok(Ok(tls)) =
                        tokio::time::timeout(QUIET_CLIENT, acceptor.accept(tcp)).await
                    else {
                        return;
                    };
                    let mut builder = hyper_util::server::conn::auto::Builder::new(
                        hyper_util::rt::TokioExecutor::new(),
                    );
                    builder
                        .http1()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(QUIET_CLIENT);
                    let connection = builder.serve_connection_with_upgrades(
                        hyper_util::rt::TokioIo::new(tls),
                        hyper_util::service::TowerToHyperService::new(app),
                    );
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = connection.as_mut() => {}
                        () = stop.wait() => {
                            connection.as_mut().graceful_shutdown();
                            let _ = connection.await;
                        }
                    }
                });
            }
        }
    }
    tracing::info!(grace_s = grace.as_secs(), "draining");
    tracker.close();
    if tokio::time::timeout(grace, tracker.wait()).await.is_err() {
        tracing::warn!(
            grace_s = grace.as_secs(),
            "grace period expired with work still in flight"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// Start a server on an ephemeral port and return the address and the
    /// trigger that stops it.
    async fn start(
        health: Health,
        router: Router,
    ) -> (SocketAddr, crate::shutdown::ShutdownTrigger) {
        let settings = Settings {
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            shutdown_grace_s: 2,
            ..Settings::default()
        };
        // Bind first so the test knows the port, then hand the listener's own
        // address back through the settings.
        let listener = tokio::net::TcpListener::bind(settings.listen)
            .await
            .unwrap();
        let bound = listener.local_addr().unwrap();
        drop(listener);
        let settings = Settings {
            listen: bound,
            ..settings
        };
        let (signal, trigger) = Shutdown::channel();
        let server = Server::new(crate::identity!(), settings, health, router);
        tokio::spawn(async move {
            server.run_until(signal).await.unwrap();
        });
        // Wait for the port to answer rather than sleeping a guessed amount.
        for _ in 0..200 {
            if tokio::net::TcpStream::connect(bound).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        (bound, trigger)
    }

    /// The smallest HTTP/1.1 client that can ask one question, so the crate
    /// needs no HTTP client dependency to test its own server.
    #[tokio::test]
    async fn a_request_is_counted_against_the_route_it_matched_and_not_its_path() {
        // The label a site identifier must never reach. `mako-service` decides
        // this with a heuristic — a segment is variable if it is a UUID, is more
        // than four digits, or is very long — and a hems site is called
        // `reference-household`, which is none of those. Every household would
        // get a Prometheus label of its own: a cardinality explosion
        // proportional to the fleet, and a household identifier in an endpoint
        // that is scraped and kept for months.
        let app = Router::new().route(
            "/v1/sites/{site}/export",
            get(|| async { "everything, machine-readable, free" }),
        );
        let (address, trigger) = start(Health::new(), app).await;

        assert_eq!(
            http_get(address, "/v1/sites/reference-household/export")
                .await
                .0,
            200
        );
        let (_, body) = http_get(address, "/metrics").await;

        assert!(
            body.contains(r#"route="/v1/sites/{site}/export""#),
            "the label is the matched route:\n{body}"
        );
        assert!(
            !body.contains("reference-household"),
            "and it never carries the household:\n{body}"
        );
        trigger.trigger();
    }

    #[tokio::test]
    async fn a_route_that_matched_nothing_does_not_become_a_label() {
        // An unrouted URI is attacker-controlled, so it is the one string that
        // must never reach a label — a monitoring system can be filled from
        // outside by asking for a million different 404s.
        let (address, trigger) = start(Health::new(), Router::new()).await;
        assert_eq!(http_get(address, "/../nonsense-9f3c").await.0, 404);
        let (_, body) = http_get(address, "/metrics").await;

        assert!(body.contains(r#"route="unmatched""#), "{body}");
        assert!(!body.contains("nonsense-9f3c"), "{body}");
        trigger.trigger();
    }

    async fn http_get(address: SocketAddr, path: &str) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let status = raw
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = raw.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned();
        (status, body)
    }

    #[tokio::test]
    async fn the_three_shared_endpoints_answer() {
        let health = Health::new();
        let (address, trigger) = start(health, Router::new()).await;

        assert_eq!(http_get(address, "/livez").await.0, 200);
        assert_eq!(http_get(address, "/readyz").await.0, 200);
        let (code, body) = http_get(address, "/version").await;
        assert_eq!(code, 200);
        assert!(body.contains("ems-service"), "{body}");
        trigger.trigger();
    }

    #[tokio::test]
    async fn a_bad_dependency_is_a_503_that_names_it_and_the_process_stays_live() {
        // The whole point of separating the two probes: an upstream outage takes
        // the daemon out of rotation and does *not* get it restarted, and the
        // body says which upstream so the first click in an incident is also the
        // last.
        let health = Health::new();
        health.good("prices", datetime!(2026-06-21 12:00:00 UTC));
        let (address, trigger) = start(health.clone(), Router::new()).await;

        assert_eq!(http_get(address, "/readyz").await.0, 200);
        health.bad("prices", "ENTSO-E returned 503");

        let (code, body) = http_get(address, "/readyz").await;
        assert_eq!(code, 503);
        assert!(body.contains("ENTSO-E returned 503"), "{body}");
        assert_eq!(http_get(address, "/livez").await.0, 200, "still live");
        trigger.trigger();
    }

    #[test]
    #[should_panic(expected = "Overlapping method route")]
    fn a_daemon_that_would_shadow_its_own_health_probe_does_not_start() {
        // The alternative is a daemon that comes up healthy, answers the
        // orchestrator's readiness probe with something of its own, and is found
        // out during an incident. Failing in the constructor means failing in
        // `main` before a socket exists.
        let router = Router::new().route("/readyz", get(|| async { "mine" }));
        let _ = Server::new(
            crate::identity!(),
            Settings::default(),
            Health::new(),
            router,
        );
    }

    #[tokio::test]
    async fn with_an_operations_listener_the_public_port_serves_no_probe_or_metric() {
        let free = || {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let (public, operations) = (free(), free());
        let settings = Settings {
            listen: public,
            operations: Some(operations),
            shutdown_grace_s: 1,
            ..Settings::default()
        };
        let app = Router::new().route("/v1/ping", get(|| async { "pong" }));
        let (signal, trigger) = Shutdown::channel();
        let server = Server::new(crate::identity!(), settings, Health::new(), app);
        tokio::spawn(async move { server.run_until(signal).await.unwrap() });
        for _ in 0..200 {
            if tokio::net::TcpStream::connect(operations).await.is_ok()
                && tokio::net::TcpStream::connect(public).await.is_ok()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        assert_eq!(http_get(public, "/v1/ping").await.0, 200);
        for path in ["/livez", "/readyz", "/version", "/metrics"] {
            assert_eq!(
                http_get(public, path).await.0,
                404,
                "{path} on the public port"
            );
            assert_eq!(
                http_get(operations, path).await.0,
                200,
                "{path} on operations"
            );
        }
        let (_, metrics) = http_get(operations, "/metrics").await;
        assert!(metrics.contains("ems_http_requests_total"), "{metrics}");
        trigger.trigger();
    }

    #[tokio::test]
    async fn the_server_stops_when_it_is_asked_to() {
        let (address, trigger) = start(Health::new(), Router::new()).await;
        assert_eq!(http_get(address, "/livez").await.0, 200);
        trigger.trigger();
        for _ in 0..200 {
            if tokio::net::TcpStream::connect(address).await.is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the server did not stop");
    }
}

#[cfg(all(test, feature = "tls"))]
mod tls_tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A self-signed certificate for `localhost`, a server configuration over
    /// it, and a client that trusts exactly that certificate.
    fn a_certificate() -> (Arc<rustls::ServerConfig>, tokio_rustls::TlsConnector) {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = rcgen::KeyPair::generate().unwrap();
        let certificate = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let der = CertificateDer::from(certificate.der().to_vec());
        let key = PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap();
        let server = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(der).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        (
            Arc::new(server),
            tokio_rustls::TlsConnector::from(Arc::new(client)),
        )
    }

    /// Serve the shared routes over TLS on an ephemeral port.
    async fn start(
        config: Arc<rustls::ServerConfig>,
    ) -> (
        SocketAddr,
        crate::shutdown::ShutdownTrigger,
        tokio::task::JoinHandle<Result<(), ServerError>>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bound = listener.local_addr().unwrap();
        let app = shared_routes(crate::identity!(), Health::new());
        let (signal, trigger) = Shutdown::channel();
        let served = tokio::spawn(serve_tls(
            listener,
            app,
            config,
            signal,
            std::time::Duration::from_secs(2),
        ));
        (bound, trigger, served)
    }

    /// One HTTP/1.1 request over a fresh TLS connection; the status line.
    async fn get(connector: &tokio_rustls::TlsConnector, at: SocketAddr, path: &str) -> String {
        let tcp = tokio::net::TcpStream::connect(at).await.unwrap();
        let mut tls = connector
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .expect("the handshake to complete against the pinned certificate");
        tls.write_all(
            format!("GET {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut answer = Vec::new();
        let _ = tls.read_to_end(&mut answer).await;
        String::from_utf8_lossy(&answer)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[tokio::test]
    async fn the_router_answers_over_tls() {
        let (config, connector) = a_certificate();
        let (at, _trigger, _served) = start(config).await;
        assert_eq!(get(&connector, at, "/livez").await, "HTTP/1.1 200 OK");
    }

    /// A failed handshake is one client's problem. A port scanner, a browser
    /// that typed `http://`, a client that rejects the certificate: none of
    /// them may stop the listener for the next one.
    #[tokio::test]
    async fn a_client_that_speaks_clear_does_not_stop_the_listener() {
        let (config, connector) = a_certificate();
        let (at, _trigger, _served) = start(config).await;

        let mut clear = tokio::net::TcpStream::connect(at).await.unwrap();
        clear
            .write_all(b"GET /livez HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut answer = Vec::new();
        let _ = clear.read_to_end(&mut answer).await;
        assert!(
            !String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 200"),
            "the TLS port answered a request in clear"
        );

        // And one that does not trust the certificate.
        let (_, stranger) = a_certificate();
        let tcp = tokio::net::TcpStream::connect(at).await.unwrap();
        assert!(
            stranger
                .connect(ServerName::try_from("localhost").unwrap(), tcp)
                .await
                .is_err(),
            "a client that trusts another certificate completed the handshake"
        );

        assert_eq!(get(&connector, at, "/livez").await, "HTTP/1.1 200 OK");
    }

    /// A browser keeps its connection open between two looks at the page, and
    /// a restart must not wait out the grace period for it.
    #[tokio::test]
    async fn an_idle_connection_does_not_hold_up_a_shutdown() {
        let (config, connector) = a_certificate();
        let (at, trigger, served) = start(config).await;
        let tcp = tokio::net::TcpStream::connect(at).await.unwrap();
        let mut tls = connector
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        tls.write_all(b"GET /livez HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut head = [0_u8; 15];
        tls.read_exact(&mut head).await.unwrap();

        trigger.trigger();
        tokio::time::timeout(std::time::Duration::from_secs(1), served)
            .await
            .expect("the two-second grace period was waited out")
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_client_that_never_says_hello_is_let_go() {
        let (config, _) = a_certificate();
        let (at, _trigger, _served) = start(config).await;
        let mut silent = tokio::net::TcpStream::connect(at).await.unwrap();
        tokio::time::pause();
        let mut nothing = Vec::new();
        let read = tokio::time::timeout(
            QUIET_CLIENT + std::time::Duration::from_secs(5),
            silent.read_to_end(&mut nothing),
        )
        .await;
        assert!(read.is_ok(), "the socket is still open");
    }

    #[tokio::test]
    async fn a_signal_stops_the_listener_within_the_grace_period() {
        let (config, connector) = a_certificate();
        let (at, trigger, served) = start(config).await;
        assert_eq!(get(&connector, at, "/livez").await, "HTTP/1.1 200 OK");
        trigger.trigger();
        let stopped = tokio::time::timeout(std::time::Duration::from_secs(5), served)
            .await
            .expect("the server to stop inside its grace period");
        assert!(matches!(stopped, Ok(Ok(()))));
        assert!(
            tokio::net::TcpStream::connect(at).await.is_err(),
            "the port is still open after shutdown"
        );
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;

    #[tokio::test]
    async fn a_server_outlives_its_grace_period_and_stops_when_asked() {
        // The grace period bounds the *drain*. Wrapped around the whole serving
        // future it bounded the server instead: every plain-HTTP daemon stopped
        // answering `shutdown_grace_s` after it started.
        let free = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("a free port");
        let settings = Settings {
            listen: free,
            shutdown_grace_s: 1,
            ..Settings::default()
        };
        let server = Server::new(crate::identity!(), settings, Health::new(), Router::new());
        let (signal, trigger) = Shutdown::channel();
        let running = tokio::spawn(server.run_until(signal));

        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert!(
            !running.is_finished(),
            "still serving after the grace period"
        );
        tokio::net::TcpStream::connect(free)
            .await
            .expect("and still accepting");

        trigger.trigger();
        tokio::time::timeout(std::time::Duration::from_secs(5), running)
            .await
            .expect("it stops when asked")
            .expect("the task")
            .expect("cleanly");
    }
}
