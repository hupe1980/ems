//! Where a price list comes from, and the seam that keeps it out of the tests.

use std::collections::BTreeMap;

use ems_tariff::source::{PriceSeries, Source, SourceError};
use thiserror::Error;
use time::OffsetDateTime;

/// Why an upstream did not produce a price list.
///
/// The field naming the source is `feed` rather than `source`, and that is not
/// a style choice: `thiserror` reads a field called `source` as the *cause* of
/// an error and requires it to be one.
#[derive(Debug, Error)]
pub enum UpstreamError {
    /// The request itself failed — DNS, TLS, a refused connection, a timeout.
    #[error("the request failed: {detail}")]
    Transport {
        /// Which price source.
        feed: Source,
        /// What went wrong.
        detail: String,
    },
    /// The request succeeded and the answer was not a success.
    #[error("HTTP {status}{}", reason.as_ref().map(|r| format!(": {r}")).unwrap_or_default())]
    Status {
        /// Which price source.
        feed: Source,
        /// The status code.
        status: u16,
        /// The publisher's own words, where it sent any.
        reason: Option<String>,
    },
    /// The answer is larger than any price list.
    #[error("the answer is larger than {} MiB", MAX_BODY >> 20)]
    TooLarge {
        /// Which price source.
        feed: Source,
    },
    /// The answer arrived and could not be parsed.
    #[error("{source}")]
    Unparseable {
        /// Which price source.
        feed: Source,
        /// What the parser said.
        #[source]
        source: SourceError,
    },
}

impl UpstreamError {
    /// Which price source this is about.
    #[must_use]
    pub const fn feed(&self) -> Source {
        match self {
            Self::Transport { feed, .. }
            | Self::Status { feed, .. }
            | Self::TooLarge { feed }
            | Self::Unparseable { feed, .. } => *feed,
        }
    }

    /// What the operator can do about it.
    #[must_use]
    pub const fn fix(&self) -> &'static str {
        match self {
            Self::Transport { .. } => "check that this host may reach the publisher over HTTPS",
            Self::Status {
                status: 401 | 403, ..
            }
            | Self::Unparseable {
                source:
                    SourceError::Refused {
                        unauthorized: true, ..
                    },
                ..
            } => "check this source's `token`",
            Self::Status { status: 429, .. } => {
                "the publisher limits requests: raise `poll_interval_s`"
            }
            Self::Status {
                status: 500..=599, ..
            } => "the publisher's service is failing: nothing to do here but wait",
            Self::Unparseable {
                source: SourceError::Empty,
                ..
            } => "the publisher has nothing for today yet: try again later",
            // ENTSO-E's gateway does not always answer a wrong token with 401.
            Self::Status { feed, .. } if feed.token_header().is_some() => {
                "check this source's `token`, and leave `url` out unless you run your own mirror"
            }
            Self::Status { .. } | Self::TooLarge { .. } | Self::Unparseable { .. } => {
                "if you set `url` for this source, leave it out to use the publisher's own address"
            }
        }
    }
}

/// The most of an answer that is read: a week of quarter hours is 20 KiB.
const MAX_BODY: usize = 8 << 20;

/// One source's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    /// The prices.
    pub series: PriceSeries,
    /// The carbon intensity, where the source publishes one instead of a price.
    pub co2_g_per_kwh: BTreeMap<ems_core::prelude::Slot, f64>,
}

/// Something that can be asked for a day-ahead curve.
///
/// The whole point of the trait: production passes [`Http`], every test passes a
/// table of captured responses, and the daemon around it is the same code.
pub trait Upstream: Send + Sync {
    /// Ask `source` for what it has published for the market days around `now`.
    ///
    /// # Errors
    /// [`UpstreamError`] for a transport failure, a non-success status or a body
    /// the parser refuses.
    fn fetch(
        &self,
        source: Source,
        now: OffsetDateTime,
    ) -> impl std::future::Future<Output = Result<Fetched, UpstreamError>> + Send;
}

/// The production upstream: `reqwest` over rustls.
#[derive(Debug, Clone)]
pub struct Http {
    client: reqwest::Client,
    endpoints: BTreeMap<Source, crate::config::Endpoint>,
}

impl Http {
    /// A client for the configured endpoints.
    ///
    /// # Errors
    /// When the HTTP client cannot be built at all — a broken TLS backend,
    /// which is a deployment fault rather than a runtime one.
    pub fn new(
        endpoints: BTreeMap<Source, crate::config::Endpoint>,
        http: &ems_service::HttpSettings,
        timeout: std::time::Duration,
    ) -> anyhow::Result<Self> {
        for url in endpoints.values().filter_map(|e| e.url.as_deref()) {
            ems_service::http::confidential(url)?;
        }
        Ok(Self {
            // The shared builder — which also names this daemon in its
            // `User-Agent`, the courtesy that gets an operator a mail rather
            // than a block. This one calls the **open web**, so the platform's
            // own trust store is the question being asked.
            //
            // A redirect is not followed: the token travels in a header of the
            // publisher's own, which no client strips when the host changes.
            client: ems_service::http::client_builder(
                ems_service::identity!(),
                &http.clone().with_timeout_s(timeout.as_secs().max(1)),
            )?
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
            endpoints,
        })
    }
}

impl Http {
    /// Fetch one address. `None` where a file that may be missing is.
    async fn get(
        &self,
        source: Source,
        request: &ems_tariff::source::Request,
        token: Option<&str>,
    ) -> Result<Option<String>, UpstreamError> {
        // `without_url`: the error is logged, and an address says nothing the
        // source's name does not.
        let transport = |e: reqwest::Error| UpstreamError::Transport {
            feed: source,
            detail: chain(&e.without_url()),
        };
        let mut get = self.client.get(&request.url);
        if let (Some(header), Some(token)) = (source.token_header(), token) {
            get = get.header(header, token);
        }
        let mut response = get.send().await.map_err(transport)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND && request.may_be_missing {
            return Ok(None);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(UpstreamError::TooLarge { feed: source });
            }
            body.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&body).into_owned();
        if status.is_success() {
            return Ok(Some(body));
        }
        // ENTSO-E says why in an acknowledgement document; the others answer a
        // web page, which is not a reason.
        let reason = match (source, ems_tariff::source::entsoe_a44(&body)) {
            (Source::Entsoe, Err(SourceError::Refused { text, .. })) => Some(text),
            _ => status.canonical_reason().map(str::to_owned),
        };
        Err(UpstreamError::Status {
            feed: source,
            status: status.as_u16(),
            reason: reason.map(|text| redacted(&text, token)),
        })
    }
}

/// An error and its causes: `reqwest`'s own text stops at "error sending request".
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text = format!("{text}: {next}");
        cause = next.source();
    }
    text
}

/// A publisher's text without the token it may have echoed.
fn redacted(text: &str, token: Option<&str>) -> String {
    match token {
        Some(token) if !token.is_empty() => text.replace(token, "<token>"),
        _ => text.to_owned(),
    }
}

impl Upstream for Http {
    async fn fetch(&self, source: Source, now: OffsetDateTime) -> Result<Fetched, UpstreamError> {
        let endpoint = self.endpoints.get(&source).cloned().unwrap_or_default();
        // Resolved at startup, so this is the token itself.
        let token = endpoint
            .token
            .as_ref()
            .and_then(|token| std::str::from_utf8(token.expose()).ok());
        let mut whole: Option<Fetched> = None;
        for request in source.requests(endpoint.url.as_deref(), now) {
            let body = match self.get(source, &request, token).await {
                Ok(Some(body)) => body,
                Ok(None) => continue,
                // Today's file is in hand, and tomorrow's is asked for again.
                Err(error) if request.may_be_missing && whole.is_some() => {
                    tracing::warn!(source = source.name(), %error, "a later file did not answer");
                    continue;
                }
                Err(error) => return Err(error),
            };
            let part = match parse(source, &body) {
                // A weekly file that exists and has no price in it yet.
                Err(UpstreamError::Unparseable {
                    source: SourceError::Empty,
                    ..
                }) if request.may_be_missing => continue,
                Err(UpstreamError::Unparseable {
                    feed,
                    source: SourceError::Refused { text, unauthorized },
                }) => {
                    return Err(UpstreamError::Unparseable {
                        feed,
                        source: SourceError::Refused {
                            text: redacted(&text, token),
                            unauthorized,
                        },
                    });
                }
                part => part?,
            };
            whole = Some(match whole {
                None => part,
                Some(mut sofar) => {
                    sofar.series.points.extend(part.series.points);
                    sofar.series.published_minutes = sofar
                        .series
                        .published_minutes
                        .max(part.series.published_minutes);
                    sofar.co2_g_per_kwh.extend(part.co2_g_per_kwh);
                    sofar
                }
            });
        }
        whole.ok_or(UpstreamError::Unparseable {
            feed: source,
            source: SourceError::Empty,
        })
    }
}

/// Turn a body into a [`Fetched`], through `ems-tariff`'s own parsers.
///
/// Public because it is the whole of what a captured response has to go through
/// in a test, and a test that re-implemented the dispatch would be testing a
/// second copy of it.
///
/// # Errors
/// [`UpstreamError::Unparseable`] when the parser refuses the body.
pub fn parse(source: Source, body: &str) -> Result<Fetched, UpstreamError> {
    let unparseable = |cause| UpstreamError::Unparseable {
        feed: source,
        source: cause,
    };
    match source {
        Source::Entsoe => Ok(Fetched {
            series: ems_tariff::source::entsoe_a44(body).map_err(unparseable)?,
            co2_g_per_kwh: BTreeMap::new(),
        }),
        Source::Smard => Ok(Fetched {
            series: ems_tariff::source::smard(body).map_err(unparseable)?,
            co2_g_per_kwh: BTreeMap::new(),
        }),
        Source::Awattar => Ok(Fetched {
            series: ems_tariff::source::awattar(body).map_err(unparseable)?,
            co2_g_per_kwh: BTreeMap::new(),
        }),
        // Energy-Charts publishes carbon rather than price, so it contributes a
        // series with no points and a carbon map — which is why `Fetched` has
        // both and neither is an `Option`.
        Source::EnergyCharts => Ok(Fetched {
            series: PriceSeries {
                points: BTreeMap::new(),
                source,
                published_minutes: 15,
            },
            co2_g_per_kwh: ems_tariff::source::energy_charts_co2(body).map_err(unparseable)?,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_the_publisher_echoes_is_not_repeated() {
        assert_eq!(
            redacted("token s3cret is not known", Some("s3cret")),
            "token <token> is not known"
        );
        assert_eq!(redacted("no token", None), "no token");
    }

    #[tokio::test]
    async fn an_answer_beyond_the_limit_is_not_read_to_its_end() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let endless = axum::Router::new().fallback(|| async { "x".repeat(MAX_BODY + 1) });
        tokio::spawn(async move { axum::serve(listener, endless).await });

        let endpoint = crate::config::Endpoint {
            url: Some(url),
            ..Default::default()
        };
        let http = Http::new(
            BTreeMap::from([(Source::Smard, endpoint)]),
            &ems_service::HttpSettings::default(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let refused = http.fetch(Source::Smard, OffsetDateTime::UNIX_EPOCH).await;
        assert!(
            matches!(refused, Err(UpstreamError::TooLarge { .. })),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn next_weeks_file_failing_keeps_this_weeks_prices() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = asked.clone();
        let smard = axum::Router::new().fallback(move || {
            let first = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            async move {
                if first {
                    Ok(r#"{"series":[[1767222000000, 80.0]]}"#)
                } else {
                    Err(axum::http::StatusCode::SERVICE_UNAVAILABLE)
                }
            }
        });
        tokio::spawn(async move { axum::serve(listener, smard).await });

        let endpoint = crate::config::Endpoint {
            url: Some(url),
            ..Default::default()
        };
        let http = Http::new(
            BTreeMap::from([(Source::Smard, endpoint)]),
            &ems_service::HttpSettings::default(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let sunday = time::macros::datetime!(2026-12-13 12:00 UTC);
        let fetched = http.fetch(Source::Smard, sunday).await.unwrap();
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(fetched.series.len(), 4);
    }

    #[test]
    fn a_web_page_is_not_a_price_list() {
        for source in Source::ALL {
            let error = parse(source, "<!DOCTYPE html><html><body>Hi</body></html>")
                .expect_err("a web page");
            assert!(error.fix().contains("`url`"), "{source:?}: {error}");
        }
    }
}
