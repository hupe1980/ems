//! The hems edge daemon.
//!
//! One process per household. It holds the three control planes — guard,
//! arbiter, planner — and the drivers that talk to the hardware, and it is
//! designed so that the house stays safe and lawful when everything above it
//! is unreachable. The local page can also replay a reference day.

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::cast_precision_loss,
    // Domain nouns — MiSpeL, Nachweis, ENTSO-E, CloudEvents — are capitalised because
    // that is how they are spelled, not because they are identifiers. The same
    // allowance the domain crates carry.
    clippy::doc_markdown
)]

pub mod backtest;
pub mod benchmark;
pub mod clock;
pub mod config;
pub mod demo;
pub mod device;
pub mod doctor;
pub mod drivers;
pub mod erase;
pub mod forecasting;
pub mod home;
#[cfg(feature = "house")]
pub mod house;
pub mod month;
pub mod openapi;
pub mod price_sheet;
pub mod render;
pub mod report;
pub mod runtime;
pub mod scenario;
pub mod series;
pub mod site;
pub mod store;
pub mod ui;

pub use backtest::{Spread, spread_over_days};
pub use config::{ControlSettings, DriverSettings, Settings, SiteSettings};
pub use forecasting::{Learned, Weather, WeatherSpec};
pub use runtime::{Running, Status};
pub use scenario::{CommunityMembership, DayResult, EvPlan, Scenario, run};
pub use site::{
    BatteryConfig, DhwConfig, EvseConfig, HeatPumpConfig, Household, HouseholdConfig, PvConfig,
};
