//! `forecastd` — the weather a household's PV forecast is computed from.
//!
//! It fetches, caches and serves irradiance and temperature.
//! `ems-forecast::weather` parses ICON-D2 out of Open-Meteo, and
//! `ems-forecast::solar` turns irradiance into what an array would make.
//!
//! It serves weather, not a production forecast. The correction for shading,
//! soiling and the rest of one roof is `ems-forecast::residual`'s, learned and
//! applied **on the box** from that box's own metering.
//!
//! The cache lets a box plan through an outage. Readiness is computed from how
//! much of the horizon is *covered*, not from when the last request returned.

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    // Domain nouns — MiSpeL, SQLite, PostgreSQL, ENTSO-E, ICON-D2 — are
    // capitalised because that is how they are spelled, not because they are
    // identifiers. The same allowance the domain crates carry.
    clippy::doc_markdown,
    clippy::similar_names,
    // A coverage ratio is two counts of quarter hours.
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap
)]

pub mod api;
pub mod config;
pub mod mcp_server;
pub mod poller;
pub mod upstream;

pub use config::{Location, Settings};
pub use poller::{PollOutcome, Poller};
pub use upstream::{Http, Upstream, UpstreamError};
