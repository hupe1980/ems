//! `obsd` — what the fleet is actually doing.
//!
//! Every box reports its day as a [`ems_core::report::DayKpis`]; this service
//! keeps them and answers three questions:
//!
//! * **"How are we doing?"** The saving, the self-sufficiency and the forecast
//!   scores are averages over many days.
//! * **"Who is broken?"** [`fleet::Summary`] carries failures as a list of sites
//!   and never as a rate. One household that failed to respect a § 14a reduction
//!   is a compliance incident with a name and a date.
//! * **"Is the forecast honest?"** Forecast error is correlated across a day, so
//!   a day counts as one draw. Only the merge of many days can be compared with
//!   the 80 % the band promises.
//!
//! It holds a bounded window, not the record. The § 14a evidence `[A1 7.3]` keeps
//! for two years and the quarter-hour registers a settlement is computed from are
//! `histd`'s.

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::doc_markdown,
    clippy::similar_names,
    // Every ratio here is a count of days over a count of days.
    clippy::cast_precision_loss
)]

pub mod api;
pub mod config;
pub mod fleet;
pub mod mcp_server;
pub mod store;

pub use config::Settings;
pub use fleet::{Fleet, Summary};
