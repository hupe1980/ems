//! `tariffd` — the fleet's price service.
//!
//! **Fetch.** Ask each configured source on a schedule, and back off after a
//! failure.
//!
//! **Reconcile.** Merge what arrives into the cache, under the trust order of
//! `ems-tariff::cache`, so an aWATTar curve arriving after an ENTSO-E one does
//! not overwrite it.
//!
//! **Serve.** Answer what is known for a horizon and how much of it is covered,
//! so a household with no prices knows that it plans against a flat default.
//!
//! `ems-tariff::source` holds the parsers. [`Upstream`] is the seam to the
//! network: [`Http`] in production, a table of captured responses in tests, so
//! the whole daemon is tested offline.

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    // Domain nouns — MiSpeL, SQLite, PostgreSQL, ENTSO-E, ICON-D2 — are
    // capitalised because that is how they are spelled, not because they are
    // identifiers. The same allowance the domain crates carry.
    clippy::doc_markdown,
    clippy::similar_names
)]

pub mod api;
pub mod check;
pub mod config;
pub mod mcp_server;
pub mod modul3;
pub mod poller;
pub mod upstream;

pub use config::{Endpoint, Modul3Entry, Settings};
pub use modul3::Catalogue;
pub use poller::{PollOutcome, Poller};
pub use upstream::{Fetched, Http, Upstream, UpstreamError};
