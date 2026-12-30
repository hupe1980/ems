//! Forwarding the box's own record to the fleet.
//!
//! The box records first and forwards second. `[A1 7.3]` gives a network
//! operator two years to ask about a control event, and G3 says the house is
//! never worse off when the cloud is gone — so a record that exists only once it
//! has been uploaded is an intention with a network dependency, and the day an
//! operator asks about is the day the link was down.
//!
//! What is tracked is therefore a **property of the row**: `forwarded_at` is
//! `NULL` until `histd` has taken it. A queue table beside the record could
//! disagree with the record it points at, which is two sources of truth about
//! one obligation.
//!
//! # Two records, one link
//!
//! There are **two** things the fleet's copy is for, and they leave on the same
//! loop: the `[A1 7.2]` control events, which are what a network operator may
//! come back and ask about, and the quarter-hour **registers**, which are what
//! MiSpeL's Abgrenzung and § 42c's allocation are computed from. Both are
//! tracked by `forwarded_at` on their own row.
//!
//! # Forwarded is not deleted
//!
//! The two years are the household's, not the fleet's. An acknowledgement moves
//! a row out of the backlog and never out of the store; pruning follows the
//! retention window alone.

use std::collections::BTreeSet;
use std::sync::Arc;

use ems_service::{Secret, Shutdown};
use tokio::sync::Mutex;

/// Where the fleet's copy lives, and what may write to it.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HistdSettings {
    /// `histd`'s base URL. Absent leaves the box keeping its own record and
    /// forwarding nothing, which is a household with no fleet rather than a
    /// fault.
    pub url: Option<String>,
    /// The bearer token, or an `env:`/`file:` reference to it.
    ///
    /// A credential in a configuration file is one in an image, in a backup and
    /// eventually in a repository, and no orchestrator injects secrets that way
    /// — so what is configured is the *reference* and the value is resolved at
    /// start-up.
    pub token: Option<Secret>,
    /// How often to try, seconds.
    ///
    /// Slow on purpose. What is being forwarded is a record that is already
    /// safe on the box, so the only thing urgency buys is load on a service the
    /// household does not own.
    #[serde(default = "default_every_s")]
    pub every_s: u64,
    /// How many rows to send in one round.
    ///
    /// A box that has been offline for a month has a month of backlog, and
    /// sending it in one burst is how a fleet service falls over the morning a
    /// region comes back.
    #[serde(default = "default_batch")]
    pub batch: usize,
}

fn default_every_s() -> u64 {
    300
}

fn default_batch() -> usize {
    50
}

impl HistdSettings {
    /// Whether anything is configured to forward to.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.url.is_some()
    }
}

/// Where the box's day report goes.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ObsdSettings {
    /// `obsd`'s base URL. Absent means the household has no fleet view, which
    /// is a deployment rather than a fault: the box manages the house either
    /// way, and G3 says it is never worse off for the cloud being gone.
    pub url: Option<String>,
    /// The Standard Webhooks secret, or an `env:`/`file:` reference to it.
    ///
    /// Not a bearer token. What `obsd` holds is the list of households that did
    /// *not* respect a network operator's reduction, so a report has to be
    /// provably the one this box sent — a token says who is asking and a
    /// signature says what was said.
    pub secret: Option<Secret>,
}

impl ObsdSettings {
    /// Whether anything is configured to report to.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.url.is_some()
    }
}

/// The client that sends the box's own CloudEvents to `obsd`.
pub struct Reporter {
    client: reqwest::Client,
    endpoint: String,
    secret: ems_service::webhook::Webhook,
}

impl Reporter {
    /// A reporter for a configured `obsd`, or `None` where there is none.
    ///
    /// # Errors
    /// Where the secret cannot be resolved, or where a URL would send a
    /// household's day across a network in the clear.
    pub fn new(
        settings: &ObsdSettings,
        http: &ems_service::HttpSettings,
    ) -> anyhow::Result<Option<Self>> {
        let Some(url) = &settings.url else {
            return Ok(None);
        };
        let Some(secret) = &settings.secret else {
            anyhow::bail!("an `obsd` is configured with no secret, and it will refuse every day")
        };
        let endpoint = format!("{}/v1/days", url.trim_end_matches('/'));
        // Checked at start-up rather than at the first send: a box that has been
        // publishing a household's day in the clear for a month is not fixed by
        // finding out on the thirtieth night.
        crate::report::is_confidential(&endpoint)?;
        Ok(Some(Self {
            client: ems_service::http::client(ems_service::identity!(), http)?,
            endpoint,
            secret: ems_service::webhook::parse_secret(&secret.resolve_from_process()?)?,
        }))
    }

    /// Send whatever the store has queued, and mark what landed.
    ///
    /// Returns how many the fleet took. Three outcomes per row and they are
    /// deliberately different: taken, kept for later, or given up on. See
    /// [`crate::report::DeliveryError`].
    ///
    /// # Errors
    /// Only where the store itself cannot be read or written.
    pub async fn drain(
        &self,
        store: &Arc<Mutex<crate::store::Store>>,
        batch: usize,
        now: time::OffsetDateTime,
    ) -> Result<usize, crate::store::StoreError> {
        let pending = store.lock().await.pending_outbound(batch)?;
        if pending.is_empty() {
            return Ok(0);
        }
        let mut sent = Vec::new();
        for event in &pending {
            // Signed here, at the attempt, over the stored body. A signature
            // made when the row was written carries a timestamp `obsd` refuses
            // after five minutes, so a box back from an overnight outage would
            // present a whole backlog of stale ones.
            match crate::report::deliver(
                &self.client,
                &self.endpoint,
                &self.secret,
                &event.event_id,
                &event.body,
                now,
            )
            .await
            {
                Ok(()) => sent.push(event.id),
                Err(e) if e.is_transient() => {
                    // The fleet is down for all of them, so this is warned once
                    // per round rather than once per row.
                    tracing::warn!(error = %e, event = %event.event_id, "the fleet did not take a report; keeping it");
                    store
                        .lock()
                        .await
                        .mark_attempted(event.id, &e.to_string())?;
                    break;
                }
                Err(e) => {
                    // Read and refused. Retrying asks the same rejected
                    // question again, so the row leaves the backlog with the
                    // refusal on it and the next one is still tried.
                    tracing::error!(error = %e, event = %event.event_id, "the fleet refused a report");
                    store
                        .lock()
                        .await
                        .abandon_event(event.id, &e.to_string(), now)?;
                }
            }
        }
        if sent.is_empty() {
            return Ok(0);
        }
        store.lock().await.mark_sent(&sent, now)?;
        Ok(sent.len())
    }
}

/// The client that drains the outbox.
pub struct Outbox {
    client: reqwest::Client,
    url: String,
    site: String,
    token: String,
    batch: usize,
    /// Rows the fleet has read and refused since this box started. They stay
    /// owed — the record is the household's proof, and a refusal may be the
    /// fleet's mistake — but they are not what the next round starts with.
    refused: Mutex<Refused>,
}

#[derive(Default)]
struct Refused {
    events: BTreeSet<i64>,
    registers: BTreeSet<ems_core::prelude::Slot>,
}

/// Why one request put nothing in the fleet's store.
#[derive(Debug, thiserror::Error)]
enum Failure {
    /// The fleet read this body and will not take it.
    #[error("the fleet answered {0}")]
    Refused(reqwest::StatusCode),
    /// The fleet could not be asked, or refuses everybody alike.
    #[error("{0}")]
    Unavailable(String),
}

/// One request, and what the answer means for the row it carried.
async fn send(request: reqwest::RequestBuilder) -> Result<(), Failure> {
    use reqwest::StatusCode;
    let status = match request.send().await {
        Ok(response) => response.status(),
        Err(error) => return Err(Failure::Unavailable(error.to_string())),
    };
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::BAD_REQUEST
        | StatusCode::CONFLICT
        | StatusCode::PAYLOAD_TOO_LARGE
        | StatusCode::UNPROCESSABLE_ENTITY => Err(Failure::Refused(status)),
        _ => Err(Failure::Unavailable(format!("the fleet answered {status}"))),
    }
}

impl Outbox {
    /// A client for a configured `histd`, or `None` where there is none.
    ///
    /// # Errors
    /// Where the credential cannot be resolved, or where the URL would carry
    /// this box's § 14a evidence — and the bearer token that writes it — across
    /// a network in the clear. That check was **missing** here while its
    /// neighbour twenty lines up had it: the same defect, on the endpoint that
    /// carries the record a network operator asks about.
    pub fn new(
        settings: &HistdSettings,
        site: &ems_core::prelude::SiteId,
        http: &ems_service::HttpSettings,
    ) -> anyhow::Result<Option<Self>> {
        let Some(url) = &settings.url else {
            return Ok(None);
        };
        let token = match &settings.token {
            Some(secret) => secret.resolve_from_process()?,
            None => {
                anyhow::bail!("a `histd` is configured with no token, and it will refuse every row")
            }
        };
        crate::report::is_confidential(url)?;
        Ok(Some(Self {
            client: ems_service::http::client(ems_service::identity!(), http)?,
            url: url.trim_end_matches('/').to_string(),
            site: site.to_string(),
            token,
            batch: settings.batch.max(1),
            refused: Mutex::default(),
        }))
    }

    /// Send whatever the store has not had acknowledged, and mark what landed.
    ///
    /// Returns how many rows were acknowledged. A row that fails is simply left
    /// in the backlog: it is already safe on the box, and the next round will
    /// try again.
    ///
    /// # Errors
    /// Never for a network failure — that is a warning and a retry. Only where
    /// the store itself cannot be read or written, which is a box with a broken
    /// disk and a household that is about to lose its two years.
    pub async fn drain(
        &self,
        store: &Arc<Mutex<crate::store::Store>>,
        now: time::OffsetDateTime,
    ) -> Result<usize, crate::store::StoreError> {
        let events = self.drain_events(store, now).await?;
        let registers = self.drain_registers(store, now).await?;
        Ok(events + registers)
    }

    /// The § 14a control events, `[A1 7.2]`.
    async fn drain_events(
        &self,
        store: &Arc<Mutex<crate::store::Store>>,
        now: time::OffsetDateTime,
    ) -> Result<usize, crate::store::StoreError> {
        let mut refused = self.refused.lock().await;
        let pending = store
            .lock()
            .await
            .pending_events(self.batch + refused.events.len())?;
        let mut accepted = Vec::new();
        for stored in &pending {
            if refused.events.contains(&stored.id) {
                continue;
            }
            match self.put_event(&stored.event).await {
                Ok(()) => accepted.push(stored.id),
                Err(Failure::Refused(status)) => {
                    tracing::error!(%status, event = stored.id, "the fleet refused a control event; it stays on this box");
                    refused.events.insert(stored.id);
                }
                Err(error @ Failure::Unavailable(_)) => {
                    // Warned once per round rather than once per row: a fleet
                    // that is down is down for all of them, and a box with a
                    // month of backlog would otherwise write a month of
                    // identical lines the first time it came back.
                    tracing::warn!(%error, "the fleet did not take a control event; keeping it");
                    break;
                }
            }
        }
        if accepted.is_empty() {
            return Ok(0);
        }
        store.lock().await.mark_forwarded(&accepted, &[], now)?;
        Ok(accepted.len())
    }

    /// The quarter-hour registers a settlement is computed from.
    ///
    /// A **batch** rather than a row at a time, because that is the shape
    /// `histd` serves and because ninety-six requests to place one day is a
    /// household's WAN spent on framing. The route writes a batch in one
    /// transaction or not at all, so a refused one is halved until the row the
    /// fleet will not take stands alone and the others have landed.
    async fn drain_registers(
        &self,
        store: &Arc<Mutex<crate::store::Store>>,
        now: time::OffsetDateTime,
    ) -> Result<usize, crate::store::StoreError> {
        let mut refused = self.refused.lock().await;
        let mut pending = store
            .lock()
            .await
            .pending_quarter_hours(self.batch + refused.registers.len())?;
        pending.retain(|row| !refused.registers.contains(&row.registers.slot));
        let mut landed = 0;
        let mut batches = vec![pending.as_slice()];
        while let Some(batch) = batches.pop() {
            if batch.is_empty() {
                continue;
            }
            match self.put_quarter_hours(batch).await {
                Ok(()) => {
                    store.lock().await.mark_forwarded(&[], batch, now)?;
                    landed += batch.len();
                }
                Err(Failure::Refused(status)) => {
                    if let [row] = batch {
                        tracing::error!(%status, slot = %row.registers.slot.start(), "the fleet refused a quarter hour; it stays on this box");
                        refused.registers.insert(row.registers.slot);
                    } else {
                        let (early, late) = batch.split_at(batch.len() / 2);
                        batches.extend([late, early]);
                    }
                }
                Err(error @ Failure::Unavailable(_)) => {
                    tracing::warn!(%error, "the fleet did not take the quarter-hour registers; keeping them");
                    break;
                }
            }
        }
        Ok(landed)
    }

    /// One batch of registers, to the endpoint `histd` already serves.
    async fn put_quarter_hours(
        &self,
        quarters: &[ems_grid::mispel::RegisterAssertion],
    ) -> Result<(), Failure> {
        send(
            self.client
                .post(format!("{}/v1/sites/{}/quarter-hours", self.url, self.site))
                .bearer_auth(&self.token)
                .json(quarters),
        )
        .await
    }

    /// One event, to the endpoint `histd` already serves.
    async fn put_event(&self, event: &ems_grid::evidence::ControlEvent) -> Result<(), Failure> {
        send(
            self.client
                .post(format!("{}/v1/sites/{}/events", self.url, self.site))
                .bearer_auth(&self.token)
                .json(event),
        )
        .await
    }
}

/// Drain, sleep, repeat — until the process is asked to stop.
///
/// One loop for both destinations, because they fail together far more often
/// than separately: what they share is the household's WAN.
pub async fn run(
    outbox: Option<Outbox>,
    reporter: Option<Reporter>,
    store: Arc<Mutex<crate::store::Store>>,
    every: std::time::Duration,
    batch: usize,
    shutdown: Shutdown,
) {
    let mut ticker = tokio::time::interval(every);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            () = shutdown.clone().wait() => return,
            _ = ticker.tick() => {}
        }
        let now = time::OffsetDateTime::now_utc();
        if let Some(outbox) = &outbox {
            match outbox.drain(&store, now).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(events = n, "the fleet acknowledged part of the backlog"),
                Err(error) => tracing::error!(%error, "the box's own store could not be read"),
            }
        }
        if let Some(reporter) = &reporter {
            match reporter.drain(&store, batch, now).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(reports = n, "the fleet took a day report"),
                Err(error) => tracing::error!(%error, "the box's own store could not be read"),
            }
        }
    }
}
