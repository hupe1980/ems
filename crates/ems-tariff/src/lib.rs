//! What a kilowatt-hour costs, quarter hour by quarter hour.
//!
//! | Layer | Moves with | Where it comes from |
//! |---|---|---|
//! | Energy | the market, every 15 minutes since 01.10.2025 | § 41a EnWG dynamic tariffs, EPEX day-ahead |
//! | Network charge | the time of day, if Modul 3 is chosen | BK8-22/010-A, the operator's price sheet |
//! | Levies and taxes | the calendar year | StromStG, KWKG, § 19 StromNEV, offshore, Konzessionsabgabe |
//! | Feed-in | the support regime, and whether the price went negative | EEG §§ 19, 51 |
//!
//! The layers stay separate and are summed only at the edge: the optimiser needs
//! one number per direction and slot, the household and the [`advisor`] need the
//! stack. [`source`] parses the published day-ahead curves; the crate does no
//! I/O.
//!
//! Prices and costs are [`rust_decimal::Decimal`] in cents per kilowatt-hour.
//! Only the optimiser gets `f64`, through conversions such as
//! [`SlotPrice::import_f64`].

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::doc_markdown,
    clippy::similar_names,
    // A coverage ratio is two counts of quarter hours: the largest either can
    // reach is a few hundred, and the same allowance is on `ems-optimizer` and
    // `ems-forecast` for the same reason.
    clippy::cast_precision_loss
)]

pub mod advisor;
pub mod cache;
pub mod levies;
#[cfg(feature = "serde")]
pub mod sheet;
pub mod source;
pub mod stack;
pub mod tariff;
mod wire;

pub use advisor::{Comparison, ModulChoice, compare_moduls};
pub use levies::Levies;
pub use source::{PriceSeries, Request, Source, SourceError};
pub use stack::{PriceStack, SlotPrice};
pub use tariff::{EnergyPrice, FeedIn, NetworkCharge, Tariff};
