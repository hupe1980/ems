//! `fleetd` — adopting a box, telling it what to run, and offering it updates.
//!
//! **Enrolment.** A box arrives with an enrolment secret an installer put on it
//! and exchanges it for a long-lived credential of its own. The secret is
//! single-use, so an installer's notes do not hold a working credential.
//!
//! **Configuration.** Signed and versioned, and the box reports which version it
//! is running, so an operator can see which boxes took a change.
//!
//! **Updates.** `fleetd` publishes a [`ems_service::Release`]: a manifest and an
//! Ed25519 signature over it. The box verifies the signature against a key **it
//! was built with**, then the artefact's digest against the manifest, and only
//! then installs. `fleetd` never holds the signing key, so a compromised
//! `fleetd` can only serve a manifest no box will accept. This implements the
//! integrity requirement of the Cyber Resilience Act (Regulation (EU) 2024/2847,
//! Annex I Part I § 2(c)).

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::doc_markdown,
    clippy::similar_names
)]

pub mod api;
pub mod config;
pub mod mcp_server;
pub mod registry;
pub mod store;

pub use config::Settings;
pub use registry::{Enrolled, EnrolmentError, Registry};
