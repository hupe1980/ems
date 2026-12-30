//! What `fleetd` is told.

use std::collections::BTreeMap;

/// One site the fleet expects to see.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteEntry {
    /// The single-use secret an installer put on the box.
    ///
    /// Not in the code and never logged: it is a credential, and it stops being
    /// one the moment the box has enrolled. A [`ems_service::Secret`], so a
    /// fleet can write `"env:SITE_HAUS1_SECRET"` or
    /// `"file:/run/secrets/haus-1"` and keep it out of the file entirely.
    pub enrolment_secret: ems_service::Secret,
    /// The configuration document this site should be running, as TOML.
    ///
    /// Opaque here on purpose. `fleetd` distributes configuration and does not
    /// interpret it: a fleet service that validated a `hemsd` site model would
    /// be a fleet service that has to be upgraded before a box can be.
    #[serde(default)]
    pub config: String,
    /// The version of that document. Any string; the box reports it back.
    #[serde(default)]
    pub config_version: String,
    /// The Ed25519 signature over `(site, version, config)`, hexadecimal.
    ///
    /// Produced **elsewhere**, like a release's: `fleetd` never holds a signing
    /// key, so a compromised one can serve no configuration a box will accept.
    ///
    /// Empty means **this site's configuration is unsigned**, and `/v1/config`
    /// refuses to serve it.
    #[serde(default)]
    pub config_signature: String,
}

/// Everything `fleetd` is configured with.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// The shared daemon settings — `[service]` in the file.
    ///
    /// A **table** rather than a flattened set of top-level keys, so every
    /// daemon in this workspace is configured the same way: an operator
    /// who has written `[service] listen = …` for one has written it for all of
    /// them. The environment override is unaffected either way — it goes through
    /// `AsMut<Settings>` rather than through the file's shape.
    #[serde(default)]
    pub service: ems_service::Settings,
    /// The sites, by identifier.
    pub sites: BTreeMap<String, SiteEntry>,
    /// The releases on offer, by component.
    ///
    /// Signed elsewhere. `fleetd` holds signatures and never a signing key —
    /// see the crate note.
    pub releases: BTreeMap<String, ems_service::Release>,
    /// The Model Context Protocol surface, off by default.
    ///
    /// It holds a household's data, so a token is **required** when it is
    /// switched on and the surface answers as whatever authority that token
    /// already carries here — an operator, or one site.
    #[serde(default)]
    pub mcp: ems_service::McpSettings,
    /// Which households each tenant covers.
    ///
    /// A shared deployment names each operator's households here, and an
    /// operator credential names its tenant. A single-tenant deployment leaves
    /// this empty and writes `tenant = "*"` on its credential.
    #[serde(default)]
    pub tenants: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    /// The operator credentials, each scoped to a tenant.
    ///
    /// `/v1/fleet` needs one: it lists every enrolled household, its version and
    /// when it was last heard from, which is not any one box's data. Empty means
    /// the roster is not served.
    #[serde(default)]
    pub operators: Vec<ems_service::OperatorCredential>,
    /// Where the enrolments and the running reports are kept.
    ///
    /// Not optional, and there is no in-memory mode. A box's credential exists
    /// only on the box and here, and the enrolment secret that could mint a
    /// replacement is single-use.
    ///
    /// PostgreSQL lets replicas share it, which also makes the enrolment
    /// single-use across the whole service.
    #[serde(default)]
    pub database: ems_service::DbSettings,
    /// How long a box may be quiet before the roster calls it silent, seconds.
    ///
    /// A silent box may be perfectly compliant and unreachable — a household
    /// router, a power cut — because the § 14a guard runs on the box and needs
    /// nothing from here.
    pub silent_after_s: u64,
}

impl AsMut<ems_service::Settings> for Settings {
    fn as_mut(&mut self) -> &mut ems_service::Settings {
        &mut self.service
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            service: ems_service::Settings::default(),
            sites: BTreeMap::new(),
            releases: BTreeMap::new(),
            tenants: std::collections::BTreeMap::new(),
            operators: Vec::new(),
            database: ems_service::DbSettings::default(),
            // Two days. A household that has not reported for two days is worth
            // looking at; one that missed an hour is a router rebooting.
            silent_after_s: 2 * 24 * 3600,
            mcp: ems_service::McpSettings::default(),
        }
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;

    /// The example file that ships with the daemon.
    ///
    /// Parsed by a test rather than trusted: a commented example that has
    /// drifted from the struct it documents is worse than none, because it is
    /// read by whoever is deploying this and every line of it looks
    /// authoritative. `include_str!` makes it a build input.
    const EXAMPLE: &str = include_str!("../fleetd.example.toml");

    #[test]
    fn the_example_configuration_parses_and_describes_a_service() {
        let settings: Settings = toml::from_str(EXAMPLE).expect("the shipped example parses");
        assert!(
            !settings.operators.is_empty(),
            "an example with no operator would document a service nobody can read"
        );
        assert!(
            settings.database.tls,
            "what crosses this socket is a fleet's household data"
        );
        assert!(
            settings.database.statement_timeout_s > 0,
            "a serving replica needs a bound on a query whose reader has gone"
        );

        for (site, entry) in &settings.sites {
            // The one field on this struct that is **not** a credential: a
            // signature is public, and an example that wrote it as an `env:`
            // reference would be copied, taken literally, and produce a
            // `/v1/config` that quietly refuses to serve — which reads exactly
            // like a fleet nobody has configured. It parses either way, which is
            // why this is an assertion and not a parse test.
            assert!(
                !entry.config_signature.starts_with("env:")
                    && !entry.config_signature.starts_with("file:"),
                "{site}: a configuration signature is a hex value, not a secret reference"
            );
            assert!(
                !entry.config_signature.is_empty(),
                "{site}: an example with no signature documents a site whose \
                 configuration is never served"
            );
        }
    }
}
