//! The shell every hems daemon shares.
//!
//! It owns configuration, logging, credentials, the HTTP, health, metrics and
//! MCP surfaces, webhooks, signed updates, the shutdown and, behind the
//! `postgres` feature, the fleet's database pool ([`db`]). It knows nothing about
//! energy, and a database schema belongs to the daemon whose tables it describes.
//!
//! The domain crates take time as a parameter and open no socket. This crate is
//! the shared place where the clock and the socket live instead.

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    // Domain and product nouns — PostgreSQL, SQLite, CloudEvents, Ed25519 — are
    // capitalised because that is how they are spelled, not because they are
    // identifiers. The same allowance the daemons carry.
    clippy::doc_markdown
)]

pub mod auth;
pub mod config;
#[cfg(feature = "postgres")]
pub mod db;
pub mod edge;
pub mod health;
pub mod http;
pub mod mcp;
pub mod metrics;
pub mod serve;
pub mod shutdown;
pub mod telemetry;
#[cfg(feature = "testkit")]
pub mod testdb;
pub mod update;
pub mod webhook;

pub use auth::{Authority, Capabilities, Credentials, OperatorCredential, SiteScope};
pub use config::{ConfigError, Secret, Settings, load, load_from};
#[cfg(feature = "postgres")]
pub use db::{Db, DbError, DbSettings, Migration};
pub use health::{Health, Probe, Readiness};
pub use http::{HttpError, HttpSettings, TlsRoots};
pub use mcp::{McpAuth, McpSettings};
pub use serve::{Server, ServerError};
pub use shutdown::Shutdown;
pub use telemetry::init_tracing;
pub use update::{Manifest, Release, SignedConfig, UpdateError};

/// The name and version of a daemon, as it appears in its logs and on its own
/// health endpoint.
///
/// Taken from the calling crate's `Cargo.toml` rather than typed out, because a
/// version string that has to be remembered is a version string that is wrong
/// after the first release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// The daemon's name, `env!("CARGO_PKG_NAME")`.
    pub name: &'static str,
    /// Its version, `env!("CARGO_PKG_VERSION")`.
    pub version: &'static str,
}

impl Identity {
    /// The identity of the crate this is called from.
    ///
    /// ```
    /// let me = ems_service::identity!();
    /// assert_eq!(me.name, "ems-service");
    /// ```
    #[must_use]
    pub const fn new(name: &'static str, version: &'static str) -> Self {
        Self { name, version }
    }
}

/// The [`Identity`] of the crate this macro is expanded in.
#[macro_export]
macro_rules! identity {
    () => {
        $crate::Identity::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
    };
}
