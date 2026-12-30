//! Forecasts, and how much to trust them.
//!
//! | Module | Predicts | From |
//! |---|---|---|
//! | [`solar`] | what the roof would produce under a clear sky | geometry, tilt, azimuth, the inverter's limit |
//! | [`residual`] | what it *will* produce | the same roof's own history against that model |
//! | [`nowcast`] | the next few hours of it | what the roof made in the last hour |
//! | [`load`] | the household's uncontrolled draw | its own quarter hours, by day type |
//! | [`session`] | when the car comes home and how empty | its own charging sessions, by weekday |
//! | [`building`] | which house this is | indoor and outdoor temperature against the heat put in |
//! | [`naive`] | any of them, as a fallback | the last day, or the last hour |
//! | [`metrics`] | nothing — it scores the rest | pinball, coverage, bias, CRPS |
//!
//! Nothing here reads a clock, opens a socket or holds a model file: weather and
//! history are arguments.
//!
//! A forecast is a [`quantile::Band`], not a single number. A model with little
//! evidence returns a wide band ([`residual::ResidualModel::floor_spread`]).
#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    // Comparing forecast values exactly is right in the tests: an empirical
    // quantile *is* one of the observed samples, bit for bit.
    clippy::float_cmp,
    clippy::doc_markdown
)]

pub mod building;
pub mod health;
pub mod hotwater;
pub mod load;
pub mod metrics;
pub mod naive;
pub mod nowcast;
pub mod prior;
pub mod quantile;
pub mod residual;
pub mod session;
pub mod solar;
pub mod weather;

pub use building::{Identified, ThermalSample, identify};
pub use health::{Health, PlantHealth};
pub use load::{Basis, LoadProfile};
pub use metrics::{CALIBRATION_DAYS, Calibration, is_informative, weighted_interval};
pub use naive::persistence;
pub use nowcast::Nowcast;
pub use prior::{HouseholdProfile, Prior, PriorBasis};
pub use quantile::{Band, Forecast};
pub use residual::{ResidualModel, SETTLED_SAMPLES};
pub use session::{Session, SessionForecast, SessionHistory};
pub use solar::{Plane, PlantError, PvPlant, SunPosition, Sunlight, clear_sky_ghi, sun_position};
pub use weather::{WeatherError, WeatherPoint, WeatherSeries, open_meteo};
