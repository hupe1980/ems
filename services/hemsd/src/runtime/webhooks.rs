//! Events out: the box tells the systems a household names what it told the
//! household.
//!
//! The push detector's events also leave as **CloudEvents 1.0**, structured JSON,
//! signed per **Standard Webhooks** with a secret the box issues per
//! subscription.
//!
//! - **At least once, with a stable id.** A delivery not answered `2xx` is tried
//!   again with growing gaps for 24 hours, then dropped and logged. The
//!   CloudEvent's id is the `webhook-id`, so a receiver can de-duplicate. What is
//!   owed is kept in the subscription's row and survives a restart.
//! - **Nothing blocks the control loop.** Deliveries run on their own task, each
//!   bounded in time. Only the HTTP status is used.
//! - **Only where the household pointed it.** A private address over `http` or
//!   `https`; a public one over `https` only and only with the household's
//!   explicit consent; never loopback, link-local, unspecified or multicast. This
//!   is checked at subscription **and** when each delivery resolves. No redirect
//!   is followed.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use base64::Engine as _;
use ems_core::prelude::{Now, Steady};
use ems_events::envelope::cloudevents_kit::{self, Limits, Refusal, filter::Filters};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use tokio::sync::Mutex;

use crate::runtime::push::{Event as Detected, Grid, Occurrence, Signals};
use crate::store::Store;

/// The most subscriptions a box keeps.
pub const AT_MOST: u64 = 8;

/// How long a delivery is tried before it is dropped.
pub const GIVE_UP_AFTER: Duration = Duration::hours(24);

/// How long the log remembers a delivery.
pub const LOG_KEEPS: Duration = Duration::days(7);

/// The most a subscription is owed at once; beyond it the oldest is dropped.
const MOST_OWED: usize = 200;

/// The most log entries a subscription keeps.
const MOST_LOGGED: usize = 500;

/// How long one attempt may take, connection to answer.
const ATTEMPT: std::time::Duration = std::time::Duration::from_secs(10);

/// The gaps between attempts. The last repeats until [`GIVE_UP_AFTER`].
const BACKOFF_S: [i64; 6] = [30, 120, 600, 1_800, 3_600, 10_800];

/// Every type this box sends to a subscriber, and nothing else.
pub const EMITTED: [ems_events::EventType; 10] = [
    ems_events::GRID_LPC_FAILSAFE_LEFT,
    ems_events::GRID_LPP_LIMIT_RECEIVED,
    ems_events::DEVICE_LOST,
    ems_events::GRID_LPC_LIMIT_RECEIVED,
    ems_events::GRID_LPC_LIMIT_RELEASED,
    ems_events::GRID_LPC_FAILSAFE_ENTERED,
    ems_events::SITE_GOAL_AT_RISK,
    ems_events::DEVICE_DEVIATION_DETECTED,
    ems_events::SITE_DAY_CLOSED,
    ems_events::TEST_PING,
];

// ── The data each event carries ─────────────────────────────────────────────

/// `de.ems.grid.lpc.limit.received`: the network operator reduced the
/// connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LimitReceived {
    /// The ceiling on the controllable devices, W.
    pub limit_w: f64,
    /// What § 14a guarantees the household meanwhile, W.
    pub minimum_w: Option<f64>,
}

/// `de.ems.grid.lpc.limit.released`: the reduction ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LimitReleased {
    /// How long it lasted, seconds, where the box saw it begin.
    pub lasted_s: Option<i64>,
}

/// `de.ems.grid.lpc.failsafe.entered`: the control box fell silent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FailsafeEntered {
    /// The failsafe ceiling now in force, W.
    pub failsafe_w: Option<f64>,
}

/// The operator's feed-in limit in watts.
#[derive(Serialize, schemars::JsonSchema)]
pub struct FeedInLimit {
    /// New export ceiling, W.
    pub limit_w: f64,
}
/// The last observation made by this device. None when it never reported.
#[derive(Serialize, schemars::JsonSchema)]
pub struct DeviceLost {
    /// Time of the last sample, if the device has reported.
    pub last_seen: Option<String>,
}
/// Whether a reduction remains after the failsafe ended.
#[derive(Serialize, schemars::JsonSchema)]
pub struct FailsafeLeft {
    /// True when a reduction still applies.
    pub reduced: bool,
}

/// `de.ems.site.goal.at-risk`: a goal turned tight or impossible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalAtRisk {
    /// `tight` or `impossible`.
    pub verdict: String,
    /// Target and local deadline set by the household.
    pub goal: HouseholdGoal,
    /// Reachable state of charge (fraction) or water temperature (°C).
    pub reachable: Option<f64>,
}

/// Household goal in the units of the subject device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum HouseholdGoal {
    /// Departure charge and time.
    Car(crate::home::CarGoal),
    /// Water temperature and time.
    Tank(crate::home::TankGoal),
}

/// `de.ems.device.deviation.detected`: a device has not done what it was
/// asked for ten minutes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeviationDetected {
    /// Requested power, W, when available.
    pub commanded_w: Option<f64>,
    /// Observed power, W, when available.
    pub measured_w: Option<f64>,
}

/// `de.ems.test.ping`: sent on request, to check a receiver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TestPing {
    /// Always `true`; a receiver can tell a test from an event by its type.
    pub test: bool,
}

// ── Subscriptions ───────────────────────────────────────────────────────────

/// What a household asks for.
///
/// A field this does not know is refused: a misspelt `filters` would otherwise
/// be a subscription to everything.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    /// A name the household recognises: *Home Assistant*, *the installer*.
    pub name: String,
    /// Where to deliver.
    pub url: String,
    /// What to deliver: CloudEvents Subscriptions filters, all of which must
    /// match. Absent or empty is everything the box sends.
    #[serde(default)]
    #[schemars(with = "Vec<FilterExpression>")]
    pub filters: serde_json::Value,
    /// Required, and `true`, for an address on the public internet: the
    /// household has been told the events leave its network.
    #[serde(default)]
    pub public: bool,
}

/// One filter of the CloudEvents Subscriptions API, as the interface
/// description shows it. `cloudevents_kit` reads the real ones, because it says
/// *where* a filter is wrong.
#[derive(schemars::JsonSchema)]
#[schemars(rename = "Filter", rename_all = "lowercase")]
pub enum FilterExpression {
    /// Attributes that equal these values, such as `subject`.
    Exact(std::collections::BTreeMap<String, String>),
    /// Attributes that start with these: `{"type": "de.ems.grid."}` is the
    /// whole grid family.
    Prefix(std::collections::BTreeMap<String, String>),
    /// Attributes that end with these.
    Suffix(std::collections::BTreeMap<String, String>),
    /// Every one of these matches.
    All(Vec<FilterExpression>),
    /// At least one of these matches.
    Any(Vec<FilterExpression>),
    /// This one does not match.
    Not(Box<FilterExpression>),
    /// A CloudEvents SQL expression.
    Sql(String),
}

/// How large a subscription's filters may be. They run against every event.
const FILTER_LIMITS: Limits = Limits {
    filter_depth: 8,
    filter_nodes: 64,
    ..Limits::DEFAULT
};

/// Read a subscription's filters.
fn filters(asked: &serde_json::Value) -> Result<Filters, Refused> {
    if asked.is_null() {
        return Ok(Filters::default());
    }
    let filters = Filters::parse_with(&FILTER_LIMITS, &asked.to_string())
        .map_err(|refusal| Refused::Filter(Box::new(refusal)))?;
    match unsent_type(asked, "") {
        Some((place, value)) => Err(Refused::UnknownType { place, value }),
        None => Ok(filters),
    }
}

/// The first `type` a filter asks for that this box never sends, and where.
///
/// A misspelt type is a valid filter that matches nothing for ever, which its
/// author finds out on the day of the first reduction.
fn unsent_type(filter: &serde_json::Value, at: &str) -> Option<(String, String)> {
    use serde_json::Value;
    let matches: fn(&str, &str) -> bool = match at.rsplit('/').next() {
        Some("exact") => |sent, asked| sent == asked,
        Some("prefix") => |sent, asked| sent.starts_with(asked),
        Some("suffix") => |sent, asked| sent.ends_with(asked),
        // Whatever it excludes, the rest is sent.
        Some("not") => return None,
        _ => {
            let mut inside: Box<dyn Iterator<Item = (String, &Value)>> = match filter {
                Value::Array(list) => {
                    Box::new(list.iter().enumerate().map(|(i, f)| (i.to_string(), f)))
                }
                Value::Object(map) => Box::new(map.iter().map(|(k, f)| (k.clone(), f))),
                _ => return None,
            };
            return inside.find_map(|(step, f)| unsent_type(f, &format!("{at}/{step}")));
        }
    };
    let asked = filter["type"].as_str()?;
    (!EMITTED.iter().any(|t| matches(t.as_str(), asked)))
        .then(|| (format!("{at}/type"), asked.to_owned()))
}

/// One subscription as the box keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    id: String,
    name: String,
    url: String,
    filters: serde_json::Value,
    /// Whether the household said the events may leave its network. Checked
    /// again on every attempt: a private name that later resolves to a public
    /// address is refused then.
    #[serde(default)]
    public: bool,
    /// The signing key, the bytes behind the `whsec_` the household was shown.
    key: Vec<u8>,
    created_at: i64,
    owed: VecDeque<Owed>,
    log: VecDeque<Delivery>,
}

/// One delivery still owed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owed {
    id: String,
    r#type: String,
    body: String,
    first: i64,
    next: i64,
    attempts: u32,
}

/// What the household sees of a subscription — never its secret.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct View {
    /// Its id, for `revoke` and `test`.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Where it delivers.
    pub url: String,
    /// What it takes; empty is everything.
    #[schemars(with = "Vec<FilterExpression>")]
    pub filters: serde_json::Value,
    /// The last four characters of its secret, to tell two apart.
    pub secret_hint: String,
    /// When it was made, RFC 3339.
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(with = "String")]
    pub created_at: OffsetDateTime,
    /// Deliveries still being tried.
    pub owed: usize,
}

/// A new subscription, with the secret shown this once.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Created {
    /// The subscription.
    #[serde(flatten)]
    pub view: View,
    /// The Standard Webhooks secret, `whsec_…`. Shown once; the box keeps only
    /// what it signs with.
    pub secret: String,
}

/// One attempt, as the log keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Delivery {
    /// The subscription it was for.
    pub subscription: String,
    /// The event's id — the same on every attempt.
    pub event: String,
    /// The event's type.
    pub r#type: String,
    /// When it was tried, RFC 3339.
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(with = "String")]
    pub at: OffsetDateTime,
    /// Which attempt, from 1.
    pub attempt: u32,
    /// The receiver's status, where it answered.
    pub status: Option<u16>,
    /// Why it failed, where it did.
    pub error: Option<String>,
    /// `delivered`, `retrying` or `dropped`.
    pub outcome: String,
}

/// What a test delivery found.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct TestDelivery {
    /// Whether the receiver answered `2xx`.
    pub delivered: bool,
    /// Its status, where it answered.
    pub status: Option<u16>,
    /// Why not, where not.
    pub error: Option<String>,
    /// How long it took.
    pub millis: u64,
}

/// Why a subscription was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Not a URL the box can deliver to.
    #[error("{0}")]
    Destination(String),
    /// A filter that is not one, and where it is in the list.
    #[error("{0}")]
    Filter(Box<Refusal>),
    /// A type the box does not send.
    #[error("filter at `{place}`: the box sends no event of type `{value}`")]
    UnknownType {
        /// A JSON Pointer into the filters.
        place: String,
        /// The type, or the part of one, that was asked for.
        value: String,
    },
    /// There are [`AT_MOST`] already.
    #[error("this box already tells {AT_MOST} systems; revoke one first")]
    Full,
    /// The store failed.
    #[error("it could not be kept: {0}")]
    Store(String),
}

// ── Where a delivery may go ─────────────────────────────────────────────────

/// Whether `ip` may receive a delivery at all, and if so whether it is on the
/// household's own network.
fn reachable(ip: IpAddr) -> Result<bool, String> {
    let refuse = |why: &str| Err(format!("{ip} is {why}; the box does not deliver there"));
    if ip.is_loopback() {
        return refuse("this box itself");
    }
    if ip.is_unspecified() || ip.is_multicast() {
        return refuse("not one host");
    }
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_link_local() || v4.is_broadcast() {
                return refuse("link-local");
            }
            Ok(v4.is_private())
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            if first & 0xffc0 == 0xfe80 {
                return refuse("link-local");
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return reachable(IpAddr::V4(v4));
            }
            // Unique local addresses, fc00::/7.
            Ok(first & 0xfe00 == 0xfc00)
        }
    }
}

/// Check a destination against the household's own words: a private address
/// over either scheme, a public one over `https` and only when `public`.
///
/// # Errors
/// [`Refused::Destination`] with the sentence the page shows.
pub fn destination(url: &str, addresses: &[IpAddr], public: bool) -> Result<reqwest::Url, Refused> {
    checked(url, addresses, public, false)
}

fn checked(
    url: &str,
    addresses: &[IpAddr],
    public: bool,
    loopback: bool,
) -> Result<reqwest::Url, Refused> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| Refused::Destination(format!("{url} is not a URL")))?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => {
            return Err(Refused::Destination(format!(
                "{other}:// is not a scheme the box delivers over; use https or http"
            )));
        }
    };
    if parsed.host().is_none() || addresses.is_empty() {
        return Err(Refused::Destination(format!(
            "{url} names no host the box can find"
        )));
    }
    let interfaces = if_addrs::get_if_addrs()
        .map_err(|_| Refused::Destination("the local interfaces could not be checked".into()))?;
    let mut every_private = true;
    for ip in addresses {
        if loopback && ip.is_loopback() {
            continue;
        }
        if interfaces.iter().any(|interface| {
            interface.ip().to_canonical() == ip.to_canonical() ||
            matches!(&interface.addr, if_addrs::IfAddr::V4(a) if a.broadcast.is_some_and(|b| IpAddr::V4(b) == ip.to_canonical()))
        }) {
            return Err(Refused::Destination("the address belongs to this box or its broadcast domain".into()));
        }
        every_private &= reachable(*ip).map_err(Refused::Destination)?;
    }
    if !every_private {
        if !https {
            return Err(Refused::Destination(
                "an address on the internet is delivered to over https only".into(),
            ));
        }
        if !public {
            return Err(Refused::Destination(
                "this address is on the internet: the events would leave your network — \
                 say so with `public: true`"
                    .into(),
            ));
        }
    }
    Ok(parsed)
}

/// Validate the entire current DNS answer before pinning a single socket.
fn delivery_target(
    url: &str,
    addresses: &[SocketAddr],
    public: bool,
    loopback: bool,
) -> Result<SocketAddr, Refused> {
    let ips: Vec<_> = addresses.iter().map(SocketAddr::ip).collect();
    checked(url, &ips, public, loopback)?;
    Ok(addresses[0]) // checked rejects an empty answer.
}

async fn resolve(url: &reqwest::Url) -> Vec<SocketAddr> {
    let Some(host) = url.host_str() else {
        return Vec::new();
    };
    let port = url.port_or_known_default().unwrap_or(443);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match tokio::net::lookup_host((host, port)).await {
        Ok(found) => found.collect(),
        Err(_) => Vec::new(),
    }
}

// ── The handle ──────────────────────────────────────────────────────────────

/// The webhook outlet: subscriptions, what they are owed, and delivery.
#[derive(Clone)]
pub struct Webhooks {
    store: Option<Arc<Mutex<Store>>>,
    /// Held across every read-modify-write of a subscription, so a delivery
    /// pass cannot write back a subscription that was revoked meanwhile, or
    /// drop an event queued meanwhile. Never held across a delivery.
    writing: Arc<Mutex<()>>,
    /// Deliver to loopback as well — for a receiver in a test on this machine.
    loopback: bool,
    memory: Arc<Mutex<Vec<Kept>>>,
    source: String,
    /// The partition key of every event: they are all about this site (CE-5).
    site: String,
    state: Arc<Mutex<Watch>>,
}

/// What the emitter remembers between observations.
#[derive(Default)]
struct Watch {
    reduced_since: Option<Steady>,
    grid: Option<Grid>,
    feed_in: Option<f64>,
    silent: std::collections::BTreeSet<String>,
    last_day: Option<String>,
}

impl Watch {
    fn observe(
        &mut self,
        home: &serde_json::Value,
        grid: Grid,
        out: &mut Vec<(
            uuid::Uuid,
            ems_events::EventType,
            Option<String>,
            serde_json::Value,
        )>,
    ) {
        let previous = self.grid.replace(grid);
        let feed_in = home["feed_in_limit_w"].as_f64();
        if previous.is_some()
            && feed_in != self.feed_in
            && let Some(limit_w) = feed_in
        {
            out.push((
                uuid::Uuid::new_v4(),
                ems_events::GRID_LPP_LIMIT_RECEIVED,
                None,
                json(&FeedInLimit { limit_w }),
            ));
        }
        self.feed_in = feed_in;
        if previous == Some(Grid::Failsafe) && grid != Grid::Failsafe {
            out.push((
                uuid::Uuid::new_v4(),
                ems_events::GRID_LPC_FAILSAFE_LEFT,
                None,
                json(&FailsafeLeft {
                    reduced: grid == Grid::Reduced,
                }),
            ));
        }
        let mut silent = std::collections::BTreeSet::new();
        for device in home["devices"].as_array().into_iter().flatten() {
            if device["notice"] == "silent"
                && let Some(id) = device["id"].as_str()
            {
                silent.insert(id.to_owned());
                if previous.is_some() && !self.silent.contains(id) {
                    out.push((
                        uuid::Uuid::new_v4(),
                        ems_events::DEVICE_LOST,
                        Some(id.to_owned()),
                        json(&DeviceLost {
                            last_seen: device["last_seen"].as_str().map(str::to_owned),
                        }),
                    ));
                }
            }
        }
        self.silent = silent;
    }
}

impl Webhooks {
    /// For the site `site`, kept in `store` where there is one.
    #[must_use]
    pub fn new(site: &str, store: Option<Arc<Mutex<Store>>>) -> Self {
        Self {
            store,
            writing: Arc::new(Mutex::new(())),
            loopback: false,
            memory: Arc::new(Mutex::new(Vec::new())),
            source: format!("ems://sites/{site}"),
            site: site.to_owned(),
            state: Arc::new(Mutex::new(Watch::default())),
        }
    }

    /// Deliver to this machine's loopback too. For a test receiver; a box
    /// never delivers to itself.
    #[must_use]
    pub fn allowing_loopback_for_testing(mut self) -> Self {
        self.loopback = true;
        self
    }

    async fn all(&self) -> Result<Vec<Kept>, Refused> {
        match &self.store {
            Some(store) => store
                .lock()
                .await
                .webhooks::<Kept>()
                .map_err(|e| Refused::Store(e.to_string())),
            None => Ok(self.memory.lock().await.clone()),
        }
    }

    async fn put(&self, kept: &Kept) -> Result<bool, Refused> {
        if let Some(store) = &self.store {
            return store
                .lock()
                .await
                .put_webhook(&kept.id, kept, AT_MOST)
                .map_err(|e| Refused::Store(e.to_string()));
        }
        let mut memory = self.memory.lock().await;
        if let Some(old) = memory.iter_mut().find(|k| k.id == kept.id) {
            *old = kept.clone();
            return Ok(true);
        }
        if memory.len() as u64 >= AT_MOST {
            return Ok(false);
        }
        memory.push(kept.clone());
        Ok(true)
    }

    /// Every subscription, as the household sees it.
    ///
    /// # Errors
    /// [`Refused::Store`].
    pub async fn list(&self) -> Result<Vec<View>, Refused> {
        Ok(self.all().await?.iter().map(view).collect())
    }

    /// Make one, and hand back its secret once.
    ///
    /// # Errors
    /// [`Refused`], each with the sentence the page shows.
    pub async fn subscribe(&self, asked: Asked, now: OffsetDateTime) -> Result<Created, Refused> {
        filters(&asked.filters)?;
        let probe = reqwest::Url::parse(&asked.url)
            .map_err(|_| Refused::Destination(format!("{} is not a URL", asked.url)))?;
        let addresses: Vec<IpAddr> = resolve(&probe).await.iter().map(SocketAddr::ip).collect();
        checked(&asked.url, &addresses, asked.public, self.loopback)?;

        let mut key = vec![0_u8; 32];
        aws_lc_rs::rand::fill(&mut key).map_err(|_| Refused::Store("no randomness".into()))?;
        let secret = format!(
            "whsec_{}",
            base64::engine::general_purpose::STANDARD.encode(&key)
        );
        let kept = Kept {
            id: uuid::Uuid::new_v4().to_string(),
            name: asked.name.chars().take(64).collect(),
            url: asked.url,
            filters: match asked.filters {
                serde_json::Value::Null => serde_json::json!([]),
                filters => filters,
            },
            public: asked.public,
            key,
            created_at: now.unix_timestamp(),
            owed: VecDeque::new(),
            log: VecDeque::new(),
        };
        let kept_it = {
            let _writing = self.writing.lock().await;
            self.put(&kept).await?
        };
        if !kept_it {
            return Err(Refused::Full);
        }
        Ok(Created {
            view: view(&kept),
            secret,
        })
    }

    /// Stop delivering to one, and forget what it was owed.
    ///
    /// # Errors
    /// [`Refused::Store`]. `Ok(false)` where there was no such subscription.
    pub async fn revoke(&self, id: &str) -> Result<bool, Refused> {
        let _writing = self.writing.lock().await;
        if let Some(store) = &self.store {
            return store
                .lock()
                .await
                .forget_webhook(id)
                .map_err(|e| Refused::Store(e.to_string()));
        }
        let mut memory = self.memory.lock().await;
        let before = memory.len();
        memory.retain(|k| k.id != id);
        Ok(memory.len() < before)
    }

    /// Change the subscription `id` as it is now, under the write lock.
    /// `false` where it is gone — revoked while a delivery was out.
    async fn change(&self, id: &str, apply: impl FnOnce(&mut Kept)) -> Result<bool, Refused> {
        let _writing = self.writing.lock().await;
        let Some(mut kept) = self.all().await?.into_iter().find(|k| k.id == id) else {
            return Ok(false);
        };
        apply(&mut kept);
        self.put(&kept).await
    }

    /// The last seven days of attempts, newest first.
    ///
    /// # Errors
    /// [`Refused::Store`].
    pub async fn deliveries(&self, now: OffsetDateTime) -> Result<Vec<Delivery>, Refused> {
        let mut out: Vec<Delivery> = self
            .all()
            .await?
            .into_iter()
            .flat_map(|k| k.log.into_iter())
            .filter(|d| now - d.at <= LOG_KEEPS)
            .collect();
        out.sort_by_key(|d| std::cmp::Reverse(d.at));
        Ok(out)
    }

    /// Send a `de.ems.test.ping` now and say what the receiver answered.
    ///
    /// # Errors
    /// [`Refused::Store`]. `Ok(None)` where there is no such subscription.
    pub async fn test(
        &self,
        id: &str,
        now: OffsetDateTime,
    ) -> Result<Option<TestDelivery>, Refused> {
        let Some(kept) = self.all().await?.into_iter().find(|k| k.id == id) else {
            return Ok(None);
        };
        let event = ems_events::envelope::Event::new(
            ems_events::TEST_PING,
            self.source.clone(),
            uuid::Uuid::new_v4().to_string(),
            now,
            self.site.clone(),
            TestPing { test: true },
        );
        let body = event
            .to_bytes()
            .map_err(|e| Refused::Store(e.to_string()))?;
        let started = std::time::Instant::now();
        let (status, error) = attempt(&kept, &event.id, &body, now, self.loopback).await;
        let millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let delivered = status.is_some_and(|s| (200..300).contains(&s));
        let entry = Delivery {
            subscription: kept.id.clone(),
            event: event.id.clone(),
            r#type: ems_events::TEST_PING.as_str().into(),
            at: now,
            attempt: 1,
            status,
            error: error.clone(),
            outcome: if delivered { "delivered" } else { "dropped" }.into(),
        };
        self.change(&kept.id, |k| log(k, entry, now)).await?;
        Ok(Some(TestDelivery {
            delivered,
            status,
            error,
            millis,
        }))
    }

    /// Turn what the push detector found into events, and owe them to every
    /// subscription that asked for their type and subject.
    ///
    /// One detector, two doors: a reduction is detected once and leaves both
    /// as a notification and as a CloudEvent.
    pub async fn emit(
        &self,
        detected: &[(Occurrence, Option<String>)],
        home: &serde_json::Value,
        now: Now,
    ) {
        let signals = Signals::of(home);
        let mut out: Vec<(
            uuid::Uuid,
            ems_events::EventType,
            Option<String>,
            serde_json::Value,
        )> = Vec::new();
        {
            let mut watch = self.state.lock().await;
            watch.observe(home, signals.grid, &mut out);
            for (occurrence, subject) in detected {
                let event = occurrence.event;
                match event {
                    Detected::ReductionBegan => {
                        watch.reduced_since = Some(now.steady);
                        let r = &home["reduction"];
                        out.push((
                            occurrence.id,
                            ems_events::GRID_LPC_LIMIT_RECEIVED,
                            None,
                            json(&LimitReceived {
                                limit_w: r["ceiling_kw"].as_f64().unwrap_or(0.0) * 1000.0,
                                minimum_w: r["minimum_kw"].as_f64().map(|kw| kw * 1000.0),
                            }),
                        ));
                    }
                    Detected::ReductionEnded => {
                        let lasted_s = watch
                            .reduced_since
                            .take()
                            .map(|t| (now.steady - t).whole_seconds());
                        out.push((
                            occurrence.id,
                            ems_events::GRID_LPC_LIMIT_RELEASED,
                            None,
                            json(&LimitReleased { lasted_s }),
                        ));
                    }
                    Detected::Failsafe => out.push((
                        occurrence.id,
                        ems_events::GRID_LPC_FAILSAFE_ENTERED,
                        None,
                        json(&FailsafeEntered {
                            failsafe_w: home["reduction"]["ceiling_kw"]
                                .as_f64()
                                .map(|kw| kw * 1000.0),
                        }),
                    )),
                    Detected::GoalTight | Detected::GoalImpossible => {
                        if let Some((asset, data)) = goal_at_risk(home, subject.as_deref(), event) {
                            out.push((
                                occurrence.id,
                                ems_events::SITE_GOAL_AT_RISK,
                                Some(asset),
                                data,
                            ));
                        }
                    }
                    Detected::DeviceNotFollowing => {
                        let Some(id) = subject else { continue };
                        let Some(device) = home["devices"].as_array().and_then(|devices| {
                            devices.iter().find(|d| d["id"].as_str() == Some(id))
                        }) else {
                            continue;
                        };
                        out.push((
                            occurrence.id,
                            ems_events::DEVICE_DEVIATION_DETECTED,
                            Some(id.clone()),
                            json(&DeviationDetected {
                                commanded_w: device["commanded_w"].as_f64(),
                                measured_w: device["measured_w"].as_f64(),
                            }),
                        ));
                    }
                    Detected::Test => {}
                }
            }
        }
        for (id, r#type, subject, data) in out {
            self.owe(id, r#type, subject, data, now.wall).await;
        }
    }

    /// Owe the day that just closed, once, to whoever asked for it.
    pub async fn day_closed(&self, day: &crate::month::ClosedDay, now: OffsetDateTime) {
        {
            let mut watch = self.state.lock().await;
            match &watch.last_day {
                // The first look is where the box is, not news: a restart does
                // not report yesterday a second time.
                None => {
                    watch.last_day = Some(day.day.clone());
                    return;
                }
                Some(seen) if *seen >= day.day => return,
                Some(_) => watch.last_day = Some(day.day.clone()),
            }
        }
        self.owe(
            uuid::Uuid::new_v4(),
            ems_events::SITE_DAY_CLOSED,
            Some(day.day.clone()),
            json(day),
            now,
        )
        .await;
    }

    async fn owe(
        &self,
        id: uuid::Uuid,
        r#type: ems_events::EventType,
        subject: Option<String>,
        data: serde_json::Value,
        now: OffsetDateTime,
    ) {
        let _writing = self.writing.lock().await;
        let all = match self.all().await {
            Ok(all) => all,
            Err(error) => {
                tracing::error!(%error, r#type = %r#type, "an event reached no subscriber");
                return;
            }
        };
        let mut event = ems_events::envelope::Event::new(
            r#type,
            self.source.clone(),
            id.to_string(),
            now,
            self.site.clone(),
            data,
        );
        if let Some(subject) = &subject {
            event = event.about(subject.clone());
        }
        let event = match event.cloudevent() {
            Ok(event) => event,
            Err(error) => {
                tracing::error!(%error, r#type = %r#type, "an event could not be built");
                return;
            }
        };
        let body = String::from_utf8_lossy(&cloudevents_kit::json::to_vec(&event)).into_owned();
        for mut kept in all {
            if !filters(&kept.filters).is_ok_and(|wanted| wanted.matches(&event)) {
                continue;
            }
            if kept.owed.len() >= MOST_OWED {
                kept.owed.pop_front();
            }
            kept.owed.push_back(Owed {
                id: event.id().to_owned(),
                r#type: r#type.as_str().into(),
                body: body.clone(),
                first: now.unix_timestamp(),
                next: now.unix_timestamp(),
                attempts: 0,
            });
            if let Err(error) = self.put(&kept).await {
                tracing::warn!(%error, "a webhook delivery could not be queued");
            }
        }
    }

    /// The calendar clock was set by `jump` since `last`: move what was owed
    /// before, so that it is neither given up early nor held back for hours.
    async fn follow_the_clock(&self, last: OffsetDateTime, jump: Duration) {
        let by = jump.whole_seconds();
        // An event queued after a jump forward already has the new time.
        let before = last.unix_timestamp() + by / 2;
        for kept in self.all().await.unwrap_or_default() {
            let moved = self
                .change(&kept.id, |k| {
                    for owed in &mut k.owed {
                        if by < 0 || owed.first <= before {
                            owed.first += by;
                            owed.next += by;
                        }
                    }
                })
                .await;
            if let Err(error) = moved {
                tracing::warn!(%error, "queued webhook deliveries kept their old times");
            }
        }
    }

    /// Deliver whatever is due. Called by [`run`].
    pub async fn deliver_due(&self, now: OffsetDateTime) {
        let Ok(all) = self.all().await else {
            return;
        };
        // One task per subscription: a receiver that is gone costs its own events
        // the wait and nobody else's.
        let mut passes = tokio::task::JoinSet::new();
        for kept in all {
            let hooks = self.clone();
            passes.spawn(async move { hooks.deliver_to(kept, now).await });
        }
        while passes.join_next().await.is_some() {}
    }

    /// One pass over what one subscription is owed.
    async fn deliver_to(&self, kept: Kept, began: OffsetDateTime) {
        let clock = std::time::Instant::now();
        {
            let now = began;
            let due: Vec<Owed> = kept
                .owed
                .iter()
                .filter(|o| o.next <= now.unix_timestamp())
                .cloned()
                .collect();
            for owed in due {
                // Read again for each one: a signature carries its instant, and
                // a receiver refuses one that is minutes old.
                let now = began + clock.elapsed();
                // The attempt runs with no lock held: a receiver that takes ten
                // seconds must not hold up a household revoking it.
                let first = OffsetDateTime::from_unix_timestamp(owed.first).unwrap_or(now);
                let expired = now - first >= GIVE_UP_AFTER;
                let (status, error) = if expired {
                    (None, Some("delivery expired".into()))
                } else {
                    attempt(&kept, &owed.id, owed.body.as_bytes(), now, self.loopback).await
                };
                let delivered = status.is_some_and(|s| (200..300).contains(&s));
                let unreachable = status.is_none() && !expired;
                let gap = BACKOFF_S[usize::try_from(owed.attempts)
                    .unwrap_or(usize::MAX)
                    .min(BACKOFF_S.len() - 1)];
                let give_up = !delivered && now + Duration::seconds(gap) - first > GIVE_UP_AFTER;
                let outcome = if delivered {
                    "delivered"
                } else if give_up {
                    tracing::warn!(subscription = %kept.name, event = %owed.id, "a webhook delivery was dropped after 24 hours");
                    "dropped"
                } else {
                    "retrying"
                };
                let entry = Delivery {
                    subscription: kept.id.clone(),
                    event: owed.id.clone(),
                    r#type: owed.r#type.clone(),
                    at: now,
                    attempt: owed.attempts + u32::from(!expired),
                    status,
                    error,
                    outcome: outcome.into(),
                };
                // Recorded on the subscription as it is now, not as it was read:
                // one revoked meanwhile stays revoked, and what was queued
                // meanwhile stays queued.
                let recorded = self
                    .change(&kept.id, |k| {
                        if let Some(slot) = k.owed.iter_mut().find(|o| o.id == owed.id) {
                            slot.attempts = owed.attempts + 1;
                            slot.next = now.unix_timestamp() + gap;
                        }
                        if delivered || give_up {
                            k.owed.retain(|o| o.id != owed.id);
                        }
                        log(k, entry, now);
                    })
                    .await;
                match recorded {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        tracing::warn!(%error, "a webhook delivery could not be recorded");
                    }
                }
                // Nobody answered, so nobody will answer the next one either;
                // the rest waits for the next pass instead of for its timeout.
                if unreachable {
                    break;
                }
            }
        }
    }
}

fn goal_at_risk(
    home: &serde_json::Value,
    subject: Option<&str>,
    event: Detected,
) -> Option<(String, serde_json::Value)> {
    let (field, kind, reach) = match subject? {
        "goal" => ("goal", "car", "reachable_soc"),
        "tank_goal" => ("tank_goal", "hot_water", "reachable_c"),
        _ => return None,
    };
    let device = home["devices"]
        .as_array()?
        .iter()
        .find(|d| d["kind"] == kind)?;
    let goal = &home[field];
    let data = GoalAtRisk {
        verdict: if event == Detected::GoalTight {
            "tight"
        } else {
            "impossible"
        }
        .into(),
        goal: serde_json::from_value(goal[0].clone()).ok()?,
        reachable: goal[1][reach].as_f64(),
    };
    Some((device["id"].as_str()?.to_owned(), json(&data)))
}

fn json<T: Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

fn view(kept: &Kept) -> View {
    let secret = base64::engine::general_purpose::STANDARD.encode(&kept.key);
    View {
        id: kept.id.clone(),
        name: kept.name.clone(),
        url: kept.url.clone(),
        filters: kept.filters.clone(),
        secret_hint: secret
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect(),
        created_at: OffsetDateTime::from_unix_timestamp(kept.created_at)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
        owed: kept.owed.len(),
    }
}

fn log(kept: &mut Kept, entry: Delivery, now: OffsetDateTime) {
    kept.log.retain(|d| now - d.at <= LOG_KEEPS);
    if kept.log.len() >= MOST_LOGGED {
        kept.log.pop_front();
    }
    kept.log.push_back(entry);
}

/// One POST: resolved, checked again, signed, bounded. The status where the
/// receiver answered, and why not where it did not.
async fn attempt(
    kept: &Kept,
    id: &str,
    body: &[u8],
    now: OffsetDateTime,
    loopback: bool,
) -> (Option<u16>, Option<String>) {
    tokio::time::timeout(ATTEMPT, post_checked(kept, id, body, now, loopback))
        .await
        .unwrap_or_else(|_| (None, Some("delivery timed out".into())))
}

async fn post_checked(
    kept: &Kept,
    id: &str,
    body: &[u8],
    now: OffsetDateTime,
    loopback: bool,
) -> (Option<u16>, Option<String>) {
    let Ok(url) = reqwest::Url::parse(&kept.url) else {
        return (None, Some("the subscription's URL no longer parses".into()));
    };
    // Resolved and checked on every attempt, and the request pinned to what was
    // checked: a name that has since moved to this box or to link-local is
    // refused now, not merely when it was added.
    let addresses = resolve(&url).await;
    let target = match delivery_target(&kept.url, &addresses, kept.public, loopback) {
        Ok(target) => target,
        Err(refused) => return (None, Some(refused.to_string())),
    };
    let signed = match ems_service::webhook::Webhook::from_bytes(kept.key.clone())
        .and_then(|key| ems_service::webhook::sign(&key, id, now, body))
    {
        Ok(signed) => signed,
        Err(e) => return (None, Some(e.to_string())),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(ATTEMPT)
        .resolve(url.host_str().expect("validated host"), target);
    let Ok(client) = client.build() else {
        return (None, Some("no HTTP client".into()));
    };
    let mut request = client
        .post(url)
        .header("content-type", "application/cloudevents+json")
        .body(body.to_vec());
    for (name, value) in signed.headers() {
        request = request.header(name, value);
    }
    match request.send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let error =
                (!(200..300).contains(&status)).then(|| format!("the receiver answered {status}"));
            (Some(status), error)
        }
        Err(error) => (
            None,
            Some(if error.is_timeout() {
                "the receiver did not answer in time".into()
            } else {
                "the receiver could not be reached".into()
            }),
        ),
    }
}

/// Deliver what is owed, every few seconds, until the box stops.
pub async fn run(hooks: Webhooks, shutdown: ems_service::Shutdown) {
    let mut last = crate::clock::now();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let stop = shutdown.wait();
    tokio::pin!(stop);
    if let Some(store) = &hooks.store {
        match store.lock().await.forget_unreadable_webhooks::<Kept>() {
            Ok(0) => {}
            Ok(gone) => tracing::warn!(
                gone,
                "subscriptions this version cannot read were removed: add them again"
            ),
            Err(error) => tracing::error!(%error, "the subscriptions could not be read"),
        }
    }
    loop {
        tokio::select! {
            () = &mut stop => return,
            _ = tick.tick() => {}
        }
        let moment = crate::clock::now();
        let now = moment.wall;
        let last = std::mem::replace(&mut last, moment);
        let jump = moment.jump_since(last);
        if !jump.is_zero() {
            hooks.follow_the_clock(last.wall, jump).await;
        }
        if let Some(store) = &hooks.store {
            let latest = store
                .lock()
                .await
                .closed_days()
                .ok()
                .and_then(|d| d.into_iter().max_by(|a, b| a.day.cmp(&b.day)));
            if let Some(day) = latest {
                hooks.day_closed(&day, now).await;
            }
        }
        hooks.deliver_due(now).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn a_clock_that_was_set_neither_drops_nor_delays_what_is_owed() {
        let start = time::macros::datetime!(2026-01-15 12:00 UTC);
        for jump in [Duration::days(2), Duration::hours(-3)] {
            let hooks = Webhooks::new("home", None).allowing_loopback_for_testing();
            let asked = Asked {
                name: "Recorder".into(),
                url: "http://127.0.0.1:9/".into(),
                filters: serde_json::json!([{"prefix": {"type": "de.ems."}}]),
                public: false,
            };
            hooks.subscribe(asked, start).await.unwrap();
            let owe = async |at| {
                let data = serde_json::json!({"lasted_s": 60});
                let id = uuid::Uuid::new_v4();
                hooks
                    .owe(id, ems_events::GRID_LPC_LIMIT_RELEASED, None, data, at)
                    .await;
            };
            owe(start).await;
            let now = start + Duration::seconds(5) + jump;
            owe(now).await;
            hooks.follow_the_clock(start, jump).await;

            let owed = &hooks.all().await.unwrap()[0].owed;
            assert_eq!(owed[0].next, (start + jump).unix_timestamp());
            for waiting in owed {
                assert!(waiting.next <= now.unix_timestamp(), "due at once");
                assert!(now.unix_timestamp() - waiting.first < GIVE_UP_AFTER.whole_seconds());
            }
        }
    }

    #[test]
    fn the_household_network_is_reachable_and_the_box_itself_is_not() {
        assert_eq!(reachable(ip("192.168.1.20")), Ok(true));
        assert_eq!(reachable(ip("10.0.0.5")), Ok(true));
        assert_eq!(reachable(ip("fd00::5")), Ok(true));
        assert_eq!(reachable(ip("93.184.216.34")), Ok(false));
        for refused in [
            "127.0.0.1",
            "::1",
            "169.254.1.1",
            "fe80::1",
            "0.0.0.0",
            "224.0.0.1",
            "::ffff:127.0.0.1",
        ] {
            assert!(reachable(ip(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn the_internet_takes_https_and_the_households_word() {
        let lan = [ip("192.168.1.20")];
        let net = [ip("93.184.216.34")];
        assert!(destination("http://ha.local:8123/api/webhook/x", &lan, false).is_ok());
        assert!(
            destination("http://example.org/hook", &net, true).is_err(),
            "plain http to the internet"
        );
        let unsaid = destination("https://example.org/hook", &net, false).unwrap_err();
        assert!(
            unsaid.to_string().contains("leave your network"),
            "{unsaid}"
        );
        assert!(destination("https://example.org/hook", &net, true).is_ok());
        assert!(destination("ftp://x/hook", &lan, false).is_err());
        assert!(destination("http://localhost/hook", &[ip("127.0.0.1")], true).is_err());
    }

    #[test]
    fn delivery_validates_every_address_in_the_new_dns_answer() {
        let url = "https://receiver.example/hook";
        let lan: SocketAddr = "192.0.2.20:443".parse().unwrap();
        let local: SocketAddr = "127.0.0.1:443".parse().unwrap();
        assert_eq!(delivery_target(url, &[lan], true, false).unwrap(), lan);
        assert!(delivery_target(url, &[lan, local], true, false).is_err());
        assert!(delivery_target(url, &[], true, false).is_err());
        for interface in if_addrs::get_if_addrs().unwrap() {
            assert!(destination(url, &[interface.ip()], true).is_err());
        }
    }

    #[test]
    fn a_filter_is_refused_with_its_place_and_a_typo_is_not_silence() {
        use serde_json::json;
        let refused = |asked| filters(&asked).unwrap_err().to_string();
        for (asked, place) in [
            (json!([{"prefix": {"type": ""}}]), "/0/prefix/type"),
            (
                json!([{"exact": {"type": "de.ems.device.lost"}}, {"like": {}}]),
                "/1",
            ),
            (json!([{"sql": "type LIKE"}]), "/0/sql"),
            // Valid filters, and no event would ever match them.
            (
                json!([{"exact": {"type": format!("{}grid.lpc.limit.recieved", ems_events::PREFIX)}}]),
                "/0/exact/type",
            ),
            (
                json!([{"any": [{"prefix": {"type": "com.example."}}]}]),
                "/0/any/0/prefix/type",
            ),
            // A type that goes to the fleet and never to a subscriber.
            (
                json!([{"suffix": {"type": ".day.reported"}}]),
                "/0/suffix/type",
            ),
        ] {
            let refused = refused(asked);
            assert!(
                refused.contains(&format!("`{place}`")),
                "{place}: {refused}"
            );
        }
        assert!(
            serde_json::from_value::<Asked>(json!({
                "name": "x", "url": "http://192.168.1.9/", "filter": []
            }))
            .is_err(),
            "a misspelt field is not a subscription to everything"
        );
        let deep = (0..9).fold(
            json!({"exact": {"subject": "wallbox"}}),
            |f, _| json!({"not": f}),
        );
        assert!(filters(&json!([deep])).is_err(), "bounded");
        for accepted in [
            json!(null),
            json!([]),
            json!([{"not": {"exact": {"type": "com.example.never"}}}]),
            json!([{"prefix": {"type": "de.ems.grid."}}, {"exact": {"subject": "wallbox"}}]),
        ] {
            assert!(filters(&accepted).is_ok(), "{accepted}");
        }
    }

    /// The automation in the docs names a type the box sends, and the fields it
    /// reads are the ones that type carries.
    #[test]
    fn the_home_assistant_automation_in_the_docs_matches_what_is_sent() {
        let page = include_str!("../../../../site/content/docs/api.md");
        let at = page.find("trigger.json.type == '").expect("the automation") + 22;
        let named = &page[at..at + page[at..].find('\'').expect("its end")];
        assert!(EMITTED.iter().any(|t| t.as_str() == named), "{named}");
        let fields = schemars::schema_for!(LimitReceived);
        let properties = fields.get("properties").expect("properties");
        for read in ["limit_w", "minimum_w"] {
            assert!(
                page.contains(&format!("trigger.json.data.{read}")),
                "{read}"
            );
            assert!(properties.get(read).is_some(), "{read} is not in the event");
        }
    }

    #[test]
    fn every_subscriber_type_is_in_the_catalogue_and_fleet_types_are_not_offered() {
        for t in EMITTED {
            assert_eq!(t.as_str().parse(), Ok(t));
        }
        for fleet in [
            ems_events::SITE_DAY_REPORTED,
            ems_events::SITE_DEPARTURE_REHEARSED,
        ] {
            assert!(
                !EMITTED.contains(&fleet),
                "{fleet} goes to the fleet, not to subscribers"
            );
        }
    }
}
