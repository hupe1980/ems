//! Erasing a household's record, and saying so (`erasure@1`).
//!
//! The controller's operator erases a site's quarter hours and registers
//! (Art. 17 GDPR). The § 14a control evidence stays until its own expiry,
//! because `[A1 7.3]` obliges keeping it for two years, and the announcement
//! says so in `retained` (Art. 17(3)(b) GDPR).
//!
//! Every erasure is appended to a journal **before** the database commits, and
//! every start re-applies the journal. A database restored from a dump taken
//! before an erasure therefore loses the erased rows again on its first start:
//! the restore drill and the steady state are the same code path.
//!
//! The site id outlives the household (a new one moves in), so an erasure
//! covers only what was recorded up to `erased_at`.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use ems_events::envelope::{Event, RoleEvent};
use ems_events::{Classification, PersonalData};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::Store;

/// `erasure@1`: a household's record was erased. It names the household only by
/// references, which are personal data. The type is EMS's, the contract the
/// stack's, so its `dataschema` is the role's URN rather than an EMS schema.
pub const SITE_ERASED: RoleEvent = RoleEvent::new(
    "de.ems.site.erased",
    "urn:open-utility-stack:erasure:1",
    Classification::Confidential,
    Some(PersonalData::Standard),
);

/// Why the record was erased; the `basis` of `erasure@1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Basis {
    /// The household asked (Art. 17(1)(a) GDPR).
    Request,
    /// The household withdrew its consent.
    ConsentWithdrawn,
    /// The household objected (Art. 21 GDPR).
    Objection,
    /// A court or authority ordered it.
    Order,
}

/// What an operator sends to erase a site.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Why.
    pub basis: Basis,
    /// The household's request, so its handling can be traced.
    #[serde(default)]
    pub client_reference: Option<String>,
}

/// A reference consumers know the household by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    /// `unit` for a site, `metering-point` for its market location.
    pub kind: String,
    /// The id as consumers received it.
    pub id: String,
    /// Whose id it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

/// What histd keeps after an erasure, and until when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retained {
    /// What.
    pub category: String,
    /// The norm that requires it.
    pub basis: String,
    /// The last day it is kept.
    #[serde(with = "ems_core::wire::iso_date")]
    pub until: time::Date,
}

/// The `erasure@1` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Always `erasure@1`.
    pub profile: String,
    /// The household's request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_reference: Option<String>,
    /// The site.
    pub subject: Reference,
    /// Its metering point, where histd knows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_known_as: Vec<Reference>,
    /// Why.
    pub basis: Basis,
    /// When; data recorded later is a later household's.
    #[serde(with = "time::serde::rfc3339")]
    pub erased_at: OffsetDateTime,
    /// What histd keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retained: Vec<Retained>,
}

/// One erasure: its event id, its site and its notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Erasure {
    /// The CloudEvent `id`, unique for this source.
    pub id: String,
    /// The site erased.
    pub site: String,
    /// What was announced.
    pub notice: Notice,
}

impl Notice {
    /// The notice for `site` erased at `at`, before histd adds what it keeps.
    #[must_use]
    pub fn new(site: &str, request: &Request, at: OffsetDateTime) -> Self {
        Self {
            profile: "erasure@1".into(),
            client_reference: request.client_reference.clone(),
            subject: Reference {
                kind: "unit".into(),
                id: site.into(),
                scheme: Some("ems".into()),
            },
            also_known_as: Vec::new(),
            basis: request.basis,
            erased_at: at,
            retained: Vec::new(),
        }
    }
}

/// The record of the erasure itself, kept three years from the end of its
/// year as proof it was answered (Art. 5(2) GDPR; § 195 BGB), as the stack's
/// retention table states it.
#[must_use]
pub fn proof_of_answer(at: OffsetDateTime) -> Retained {
    Retained {
        category: "erasure request and answer".into(),
        basis: "Art. 5(2) GDPR; limitation of claims, § 195 BGB".into(),
        until: time::Date::from_calendar_date(at.year() + 3, time::Month::December, 31)
            .unwrap_or(time::Date::MAX),
    }
}

/// The § 14a evidence kept after an erasure, until the last event's expiry.
#[must_use]
pub fn control_evidence(until: OffsetDateTime) -> Retained {
    Retained {
        category: "§ 14a control evidence".into(),
        basis: "BK6-22-300 Anlage 1 Ziffer 7.3".into(),
        until: until.date(),
    }
}

/// The append-only file every erasure is written to before it commits.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    /// A journal at `path`; created on the first erasure.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one erasure and flush it to disk.
    ///
    /// # Errors
    /// The I/O error; the erasure must then not commit.
    pub fn append(&self, erasure: &Erasure) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(erasure)?;
        line.push(b'\n');
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&line)?;
        file.sync_all()
    }

    /// Every erasure recorded, oldest first; none when the file does not exist.
    ///
    /// # Errors
    /// The I/O error, or a line that is not an erasure: a journal that cannot
    /// be read must stop the start, or a restored record would stay restored.
    pub fn read(&self) -> std::io::Result<Vec<Erasure>> {
        let file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        std::io::BufReader::new(file)
            .lines()
            .filter(|line| line.as_ref().map_or(true, |l| !l.trim().is_empty()))
            .map(|line| Ok(serde_json::from_str(&line?)?))
            .collect()
    }
}

/// Where erasures are announced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscriber {
    /// A stable name; deliveries are tracked under it.
    pub name: String,
    /// The receiving endpoint, `https://`.
    pub url: String,
    /// The Standard Webhooks key for this receiver, `whsec_…`.
    pub signing_key: ems_service::Secret,
}

/// `[erasure]` in histd's configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// The journal, on a different volume than the database and kept as long
    /// as the oldest backup. Without it a restore brings an erased household
    /// back.
    pub journal: Option<PathBuf>,
    /// The CloudEvents `source`, naming this deployment.
    pub source: String,
    /// Who is told.
    pub subscribers: Vec<Subscriber>,
}

impl Settings {
    /// The configured `source`, or `ems://histd`.
    #[must_use]
    pub fn source(&self) -> &str {
        if self.source.is_empty() {
            "ems://histd"
        } else {
            &self.source
        }
    }

    /// The subscribers' names.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.subscribers.iter().map(|s| s.name.clone()).collect()
    }
}

/// The CloudEvent that announces `erasure`.
#[must_use]
pub fn event<'a>(erasure: &'a Erasure, source: &str) -> Event<&'a Notice> {
    Event::new(
        SITE_ERASED,
        source,
        erasure.id.clone(),
        erasure.notice.erased_at,
        erasure.site.clone(),
        &erasure.notice,
    )
    .about(erasure.site.clone())
}

/// Re-apply every journaled erasure; returns how many rows a restore had
/// brought back.
///
/// # Errors
/// A journal that cannot be read, or a store error.
pub async fn reapply(
    store: &Store,
    journal: &Journal,
    subscribers: &[String],
) -> anyhow::Result<u64> {
    let mut restored = 0;
    for erasure in journal.read()? {
        restored += store.apply_erasure(&erasure, subscribers).await?;
    }
    Ok(restored)
}

/// Deliver undelivered announcements until `signal`, every 30 seconds.
pub async fn deliver(
    store: Store,
    settings: Settings,
    client: reqwest::Client,
    signal: ems_service::Shutdown,
) {
    loop {
        if let Err(e) = deliver_once(&store, &settings, &client).await {
            tracing::warn!(error = %e, "erasure delivery failed; retrying");
        }
        tokio::select! {
            () = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
            () = signal.clone().wait() => return,
        }
    }
}

/// One pass over undelivered announcements.
///
/// # Errors
/// A store error. A receiver that refuses is logged and retried later.
pub async fn deliver_once(
    store: &Store,
    settings: &Settings,
    client: &reqwest::Client,
) -> anyhow::Result<()> {
    let mut keys = std::collections::BTreeMap::new();
    for subscriber in &settings.subscribers {
        let key = subscriber
            .signing_key
            .resolve_from_process()
            .map_err(|e| e.to_string())
            .and_then(|k| ems_service::webhook::parse_secret(&k).map_err(|e| e.to_string()));
        match key {
            Ok(key) => {
                keys.insert(subscriber.name.clone(), (subscriber, key));
            }
            Err(error) => {
                tracing::error!(subscriber = %subscriber.name, %error, "no usable signing key; nothing is announced to it");
            }
        }
    }
    let names: Vec<String> = keys.keys().cloned().collect();
    for (erasure, name) in store.undelivered_erasures(&names).await? {
        let Some((subscriber, key)) = keys.get(&name) else {
            continue;
        };
        let body = event(&erasure, settings.source()).to_bytes()?;
        // Signed when sent, so a retry carries a fresh timestamp (G8).
        let signed =
            ems_service::webhook::sign(key, &erasure.id, OffsetDateTime::now_utc(), &body)?;
        let mut request = client
            .post(&subscriber.url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/cloudevents+json",
            )
            .body(body);
        for (header, value) in signed.headers() {
            request = request.header(header, value);
        }
        match request.send().await {
            Ok(response) if response.status().is_success() => {
                store
                    .erasure_delivered(&erasure.id, &name, OffsetDateTime::now_utc())
                    .await?;
                tracing::info!(subscriber = %name, erasure = %erasure.id, "erasure announced");
            }
            Ok(response) => {
                store.erasure_attempted(&erasure.id, &name).await?;
                tracing::warn!(subscriber = %name, status = %response.status(), "erasure announcement refused");
            }
            Err(e) => {
                store.erasure_attempted(&erasure.id, &name).await?;
                tracing::warn!(subscriber = %name, error = %e, "erasure announcement not delivered");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// The document as the umbrella's `contracts/check.py erasure@1` accepted it.
    const CONFORMING: &str = r#"{"profile":"erasure@1","client_reference":"dsar-2026-0042","subject":{"kind":"unit","id":"haus-1","scheme":"ems"},"also_known_as":[{"kind":"metering-point","id":"12345678905"}],"basis":"request","erased_at":"2026-02-01T09:00:00Z","retained":[{"category":"§ 14a control evidence","basis":"BK6-22-300 Anlage 1 Ziffer 7.3","until":"2028-01-15"},{"category":"erasure request and answer","basis":"Art. 5(2) GDPR; limitation of claims, § 195 BGB","until":"2029-12-31"}]}"#;

    #[test]
    fn the_notice_is_the_profile_document() {
        let at = datetime!(2026-02-01 09:00:00 UTC);
        let request = Request {
            basis: Basis::Request,
            client_reference: Some("dsar-2026-0042".into()),
        };
        let mut notice = Notice::new("haus-1", &request, at);
        notice.also_known_as.push(Reference {
            kind: "metering-point".into(),
            id: "12345678905".into(),
            scheme: None,
        });
        notice
            .retained
            .push(control_evidence(datetime!(2028-01-15 17:00:00 UTC)));
        notice.retained.push(proof_of_answer(at));
        assert_eq!(serde_json::to_string(&notice).unwrap(), CONFORMING);
    }
}
