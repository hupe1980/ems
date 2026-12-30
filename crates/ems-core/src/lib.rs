//! The domain model of a home energy system.
//!
//! `ems-core` is the vocabulary every other crate in the workspace speaks. It
//! holds facts and no rules: what a site is made of, what a quarter hour is,
//! what a measurement and a command are. The regulation lives in `ems-grid`,
//! the economics in `ems-tariff`, the decisions in `ems-optimizer` and
//! `ems-realtime`.
//!
//! # Guarantees
//!
//! * **No I/O, no clock, no async.** Every function is a pure function of its
//!   arguments; time enters as a parameter. A whole winter day, DST transition
//!   included, is a unit test.
//! * **One sign convention.** See [`units`] — positive is power flowing *into*
//!   the thing being measured, so `grid == Σ assets` holds site-wide and can be
//!   tested ([`site::Site::balance_residual`]). At the grid connection that is
//!   consumption positive and feed-in negative: the sign of
//!   `flexibility::Power`, UFTP 3.1 and S2 (feature `flexibility`).
//! * **Commands explain themselves.** [`setpoint::Setpoint`] cannot be built
//!   without a [`setpoint::Reason`], and reasons carry an
//!   [`setpoint::Authority`] that makes "the grid limit wins" checkable rather
//!   than a convention.
//!
//! # Example
//!
//! ```
//! use ems_core::prelude::*;
//!
//! let wallbox = AssetId::new("wallbox-garage")?;
//! let limit = Setpoint::new(
//!     wallbox,
//!     Command::ConsumptionCeiling(Power::from_kw(4.2)),
//!     Reason::guard(GuardRule::Lpc),
//!     time::macros::datetime!(2026-01-15 17:04:00 UTC),
//! )?;
//!
//! assert_eq!(limit.authority(), Authority::Guard);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::doc_markdown
)]

pub mod asset;
pub mod calendar;
pub mod circuit;
pub mod clock;
pub mod envelope;
pub mod error;
#[cfg(feature = "flexibility")]
pub mod flex;
pub mod ids;
pub mod measurement;
pub mod plan;
pub mod report;
pub mod setpoint;
pub mod site;
pub mod slot;
pub mod thermal;
pub mod units;
pub mod wire;

/// Everything a consumer normally wants, in one `use`.
pub mod prelude {
    pub use crate::asset::{
        Asset, AssetMeta, Battery, CapRelief, Capabilities, DhwTank, Evse, Fallgruppe,
        FlexibleLoad, HeatPump, HeatPumpControl, LegacyStatus, LoadKind, Meter, MeterRole,
        Para9Status, Programme, PvArray, Relay, SteuVeExemption,
    };
    pub use crate::circuit::{Circuit, Circuits};
    pub use crate::clock::{Now, Steady};
    pub use crate::envelope::Envelope;
    pub use crate::error::{IdError, SetpointError, SiteError, UnitError};
    pub use crate::ids::{AssetId, CircuitId, MaloId, MeloId, PlanId, SiteId};
    pub use crate::measurement::{Freshness, Measurement};
    pub use crate::plan::{AssetTarget, CostBreakdown, Inventory, Plan, SlotPlan, ThermalMode};
    pub use crate::report::DayKpis;
    pub use crate::setpoint::{
        Authority, Command, FallbackCause, GuardRule, RealtimeCause, Reason, Setpoint, UserOverride,
    };
    pub use crate::site::{GeoPoint, GridConnection, Site};
    pub use crate::slot::{DayType, Horizon, SLOT, SLOT_HOURS, SLOTS_PER_DAY, Slot};
    pub use crate::thermal::{
        BuildingClass, CompressorState, CopCurve, Rc2, Rc2Discrete, ThermalState,
    };
    pub use crate::units::{
        ApparentPower, Current, Energy, NOMINAL_VOLTAGE, PerPhase, Phase, PhaseConnection,
        PhaseMode, Power, Soc, Voltage,
    };
}
