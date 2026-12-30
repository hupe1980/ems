//! `agentd` — the advisory plane for hems.
//!
//! It looks for patterns across a fleet's exact answers: whether one cause
//! accounts for most of a week's § 14a breaches, or how many days stand behind
//! the saving on the dashboard.
//!
//! An agent **proposes**; the control planes decide. Nothing in this workspace
//! consumes an [`advice::Advice`], and [`advice::advisory`] is the only
//! constructor of a specialist's authority: it cannot write a household's record
//! or read the Data Act export. Tests assert both.
//!
//! The specialists are pure functions. `agentplane` runs them so that each run,
//! its input, its answer and every effect go into an append-only hash-chained
//! log that can be replayed exactly.
//!
//! | Module | Purpose |
//! |---|---|
//! | [`advice`] | what a specialist may say |
//! | [`api`] | the route an operator reads |
//! | [`config`] | the journal, the fleet it reads, and how often |
//! | [`mcp_server`] | the same queue, for an agent |
//! | [`review`] | the cadence, and what each specialist is run to answer |
//! | [`skills`] | the specialists |
//! | [`upstream`] | where the days come from: `obsd`'s API |

#![forbid(unsafe_code)]
#![warn(missing_docs, clippy::pedantic)]

use std::sync::Arc;

use agentplane::prelude::*;

pub mod advice;
pub mod api;
pub mod config;
pub mod mcp_server;
pub mod review;
pub mod skills;
pub mod upstream;

pub use advice::{Advice, AtRisk, Proposal, advisory};
pub use api::{Advisory, router};
pub use config::Settings;
pub use review::{Queue, Reviewed, SPECIALISTS, Specialist, review_loop, review_once};
pub use upstream::{Obsd, Upstream, UpstreamError, Window};

/// Every specialist this daemon registers, by name.
///
/// One list, read by the runtime builder and by the subscription table's own
/// test — so a specialist that is subscribed and not wired is a build failure
/// rather than a row that dispatches into nothing.
#[must_use]
pub fn registered_specialists() -> Vec<&'static str> {
    vec![skills::compliance::NAME, skills::provenance::NAME]
}

/// Build the runtime with every specialist wired.
///
/// The store is the caller's: an embedded file for a single instance, or a
/// database several instances share. What the daemon owns is which specialists
/// exist, and that is [`registered_specialists`].
#[must_use]
pub fn runtime(store: Arc<dyn JournalStore>) -> Arc<Runtime> {
    Runtime::builder(store)
        .skill(skills::compliance::ComplianceTriage)
        .skill(skills::provenance::SavingProvenance)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn an_unreadable_input_fails_the_run_rather_than_the_daemon() {
        // A specialist reads whatever the review handed it, and a document this
        // build cannot parse is a bad day rather than a crash: the queue keeps
        // whatever it said last, and the households it is about are unaffected
        // either way.
        let store: Arc<dyn JournalStore> =
            Arc::new(RedbStore::open_in_memory().expect("an in-memory journal"));
        let outcome = runtime(store)
            .start(
                skills::provenance::NAME,
                Tainted::trusted(json!({ "days": "not a list of days" })),
            )
            .run()
            .await
            .expect("the run completed");
        assert!(outcome.success().is_err(), "it failed, and it said why");
    }

    #[test]
    fn the_daemons_own_configuration_parses() {
        // The defaults describe a single-tenant deployment, which is the one a
        // `"*"` tenant is right for.
        let settings = Settings::default();
        assert_eq!(settings.tenant, ems_service::auth::EVERY_TENANT);
        // The shipped example, so one that has drifted from the struct it
        // documents fails the build rather than misleading an operator.
        let example: Settings =
            toml::from_str(include_str!("../agentd.example.toml")).expect("the example parses");
        assert_eq!(example.tenant, ems_service::auth::EVERY_TENANT);
        assert_eq!(example.service.listen.port(), 7880);

        // …and the shape a shared deployment writes.
        let shared: Settings = toml::from_str(
            r#"
            tenant = "stadtwerke-nord"

            [tenants]
            stadtwerke-nord = ["haus-1", "haus-2"]
            "#,
        )
        .expect("a tenant and its households");
        assert_eq!(shared.tenants["stadtwerke-nord"].len(), 2);
    }
}
