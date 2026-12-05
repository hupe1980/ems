//! The CloudEvents types EMS sends, and nothing else.
//!
//! Every [`EventType`] is one that some EMS component actually puts on the wire.
//! Each one carries:
//!
//! - its wire name (`de.ems.<aggregate>.<event>`, past tense),
//! - the versioned JSON Schema its `data` follows ([`EventType::dataschema`]),
//! - its data classification ([`EventType::classification`]),
//! - whether it is personal data under the GDPR, and of which category
//!   ([`EventType::personal_data`]).
//!
//! The sending path takes the last three from here, so no handler decides them.
//!
//! With default features the crate has no dependencies and no `std`. Enable
//! `envelope` to build and read the events themselves (`envelope::Event`),
//! `serde` for typed payloads ([`departure`]) and `schemars` for their schemas.
//!
//! # Filtering what arrives
//!
//! ```
//! use ems_events::{EventType, Classification, matches};
//!
//! let received = "de.ems.grid.lpc.limit.received";
//! let kind: EventType = received.parse().expect("an EMS type");
//! assert!(matches("de.ems.grid.*", kind.as_str()));
//! assert_eq!(kind.classification(), Classification::Confidential);
//! assert!("de.ems.grid.lpc.limit.invented".parse::<EventType>().is_err());
//! ```

#![cfg_attr(not(feature = "serde"), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use core::fmt;
use core::str::FromStr;

#[cfg(feature = "serde")]
pub mod departure;
#[cfg(feature = "envelope")]
pub mod envelope;

/// The prefix every EMS event type starts with.
pub const PREFIX: &str = "de.ems.";

/// The `dataregulation` value of every event that carries personal data.
pub const GDPR: &str = "GDPR";

/// A catalogued event type.
///
/// Only this crate can make one, so an envelope built from an `EventType` names
/// a type that exists. Look one up from the wire with [`str::parse`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EventType {
    name: &'static str,
    dataschema: &'static str,
    classification: Classification,
    personal: Option<PersonalData>,
}

impl EventType {
    /// The wire name, the CloudEvents `type`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.name
    }

    /// The versioned URI of the schema `data` follows, the CloudEvents
    /// `dataschema`. Receivers match it exactly.
    #[must_use]
    pub const fn dataschema(self) -> &'static str {
        self.dataschema
    }

    /// How sensitive the event is, the `dataclassification` extension.
    #[must_use]
    pub const fn classification(self) -> Classification {
        self.classification
    }

    /// The GDPR category when the event is about a household, its devices or
    /// its meter: `datacategory`, with `dataregulation` set to [`GDPR`].
    #[must_use]
    pub const fn personal_data(self) -> Option<PersonalData> {
        self.personal
    }
}

impl fmt::Display for EventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

impl AsRef<str> for EventType {
    fn as_ref(&self) -> &str {
        self.name
    }
}

/// A string that names no catalogued event type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UnknownEventType;

impl fmt::Display for UnknownEventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not an event type EMS sends")
    }
}

impl core::error::Error for UnknownEventType {}

impl FromStr for EventType {
    type Err = UnknownEventType;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ALL.iter()
            .copied()
            .find(|t| t.name == s)
            .ok_or(UnknownEventType)
    }
}

/// A value an extension attribute does not define.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UnknownValue;

impl fmt::Display for UnknownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a value the extension defines")
    }
}

impl core::error::Error for UnknownValue {}

/// The CloudEvents `dataclassification` extension's four levels.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Classification {
    /// Anyone may read it.
    Public,
    /// The operator's own business, no household in it.
    Internal,
    /// About one household, its devices or its meter.
    Confidential,
    /// Would cause serious harm if disclosed.
    Restricted,
}

impl Classification {
    /// The wire value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }
}

impl FromStr for Classification {
    type Err = UnknownValue;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "public" => Ok(Self::Public),
            "internal" => Ok(Self::Internal),
            "confidential" => Ok(Self::Confidential),
            "restricted" => Ok(Self::Restricted),
            _ => Err(UnknownValue),
        }
    }
}

/// The `datacategory` of personal data under the GDPR.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PersonalData {
    /// Ordinary personal data: what a household consumed and when.
    Standard,
    /// Data whose disclosure needs extra care.
    Sensitive,
    /// Art. 9 GDPR special categories.
    SpecialCategory,
}

impl PersonalData {
    /// The wire value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Sensitive => "sensitive",
            Self::SpecialCategory => "special-category",
        }
    }
}

impl FromStr for PersonalData {
    type Err = UnknownValue;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "standard" => Ok(Self::Standard),
            "sensitive" => Ok(Self::Sensitive),
            "special-category" => Ok(Self::SpecialCategory),
            _ => Err(UnknownValue),
        }
    }
}

/// Declares each type once: the constant, its schema URI and its place in [`ALL`].
macro_rules! catalogue {
    ($( $(#[$doc:meta])* $id:ident = $name:literal, $class:ident $(, $personal:ident)?; )*) => {
        $(
            $(#[$doc])*
            pub const $id: EventType = EventType {
                name: $name,
                dataschema: concat!(
                    "https://hupe1980.github.io/ems/contracts/events/v1/", $name, ".json#/properties/data"
                ),
                classification: Classification::$class,
                personal: catalogue!(@personal $($personal)?),
            };
        )*

        /// Every type EMS sends, subscriber events first, then the fleet's.
        pub const ALL: &[EventType] = &[$($id),*];
    };
    (@personal) => { None };
    (@personal $p:ident) => { Some(PersonalData::$p) };
}

catalogue! {
    // ── Sent to subscribers by hemsd ────────────────────────────────────────
    /// hemsd: the network operator reduced the connection (§ 14a EnWG).
    GRID_LPC_LIMIT_RECEIVED = "de.ems.grid.lpc.limit.received", Confidential, Standard;
    /// hemsd: the § 14a reduction ended.
    GRID_LPC_LIMIT_RELEASED = "de.ems.grid.lpc.limit.released", Confidential, Standard;
    /// hemsd: the control box fell silent and the failsafe value applies.
    GRID_LPC_FAILSAFE_ENTERED = "de.ems.grid.lpc.failsafe.entered", Confidential, Standard;
    /// hemsd: the failsafe ended, by contact returning or by its own timer.
    GRID_LPC_FAILSAFE_LEFT = "de.ems.grid.lpc.failsafe.left", Confidential, Standard;
    /// hemsd: the § 9 EEG feed-in ceiling changed.
    GRID_LPP_LIMIT_RECEIVED = "de.ems.grid.lpp.limit.received", Confidential, Standard;
    /// hemsd: a configured device stopped reporting.
    DEVICE_LOST = "de.ems.device.lost", Confidential, Standard;
    /// hemsd: a device has not done what it was asked for ten minutes.
    DEVICE_DEVIATION_DETECTED = "de.ems.device.deviation.detected", Confidential, Standard;
    /// hemsd: a goal the household set turned *tight* or *impossible*.
    SITE_GOAL_AT_RISK = "de.ems.site.goal.at-risk", Confidential, Standard;
    /// hemsd: a local day closed — the household's receipt in whole cents and Wh.
    SITE_DAY_CLOSED = "de.ems.site.day.closed", Confidential, Standard;
    /// hemsd: sent on request to check that a receiver hears and verifies the box.
    /// Its data is `{"test": true}`, so it carries no household data.
    TEST_PING = "de.ems.test.ping", Internal;

    // ── Sent to the fleet ───────────────────────────────────────────────────
    /// hemsd → obsd: what one local day came to (`ems_core::report::DayKpis`),
    /// keyed by site and day so a retransmission updates the original.
    SITE_DAY_REPORTED = "de.ems.site.day.reported", Confidential, Standard;
    /// hemsd (simulated household) → obsd: outlet evidence at departure
    /// ([`departure::SimulatedDeparture`] with the `serde` feature).
    SITE_DEPARTURE_REHEARSED = "de.ems.site.departure.rehearsed", Confidential, Standard;
}

/// Whether `event_type` matches a subscription `pattern`.
///
/// A glob: `*` stands for any run of characters and `?` for one, so
/// `de.ems.grid.*` wakes on every grid event and `*` on all of them.
///
/// Iterative with one backtrack point, no recursion and no allocation: time is
/// bounded by the pattern's length times the type's, whatever the pattern.
#[must_use]
pub fn matches(pattern: &str, event_type: &str) -> bool {
    let (p, v) = (pattern.as_bytes(), event_type.as_bytes());
    let (mut pi, mut vi) = (0usize, 0usize);
    // After a `*`: where the pattern resumes, and where in the value it last tried.
    let mut star: Option<(usize, usize)> = None;
    while vi < v.len() {
        let here = char_len(event_type, vi);
        if pi < p.len() && p[pi] == b'?' {
            pi += 1;
            vi += here;
        } else if pi < p.len() && p[pi] == b'*' {
            pi += 1;
            star = Some((pi, vi));
        } else if pi < p.len() && pattern[pi..].starts_with(&event_type[vi..vi + here]) {
            pi += here;
            vi += here;
        } else if let Some((resume, tried)) = star {
            // Let the star swallow one more character of the value.
            let next = tried + char_len(event_type, tried);
            pi = resume;
            vi = next;
            star = Some((resume, next));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// The UTF-8 length of the character starting at byte `at`.
fn char_len(s: &str, at: usize) -> usize {
    s[at..].chars().next().map_or(1, char::len_utf8)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    #[test]
    fn every_type_is_namespaced_lower_case_and_unique() {
        for (i, t) in ALL.iter().enumerate() {
            let name = t.as_str();
            assert!(name.starts_with(PREFIX), "{name} is outside the namespace");
            assert_eq!(name, name.to_lowercase(), "{name} is not lower case");
            assert!(!name.contains('_'), "{name} uses '_'; the separator is '-'");
            assert!(!ALL[..i].contains(t), "{name} appears twice");
        }
    }

    #[test]
    fn the_schema_uri_is_derived_from_the_name() {
        assert_eq!(
            SITE_DAY_CLOSED.dataschema(),
            "https://hupe1980.github.io/ems/contracts/events/v1/de.ems.site.day.closed.json#/properties/data"
        );
    }

    #[test]
    fn every_household_type_is_confidential_gdpr_standard() {
        // CE-6: an event about one household is confidential personal data; one
        // with no household in it says so rather than inheriting the default.
        for t in ALL {
            match t.classification() {
                Classification::Confidential => {
                    assert_eq!(t.personal_data(), Some(PersonalData::Standard), "{t}");
                }
                Classification::Internal => assert_eq!(*t, TEST_PING),
                other => panic!("{t} is {other:?}"),
            }
        }
    }

    #[test]
    fn lookup_works_both_ways() {
        assert_eq!("de.ems.device.lost".parse(), Ok(DEVICE_LOST));
        assert_eq!(
            "de.ems.grid.lpc.limit.invented".parse::<EventType>(),
            Err(UnknownEventType)
        );
        assert_eq!(std::format!("{DEVICE_LOST}"), "de.ems.device.lost");
    }

    #[test]
    fn extension_values_round_trip_and_unknown_ones_are_refused() {
        for c in [
            Classification::Public,
            Classification::Internal,
            Classification::Confidential,
            Classification::Restricted,
        ] {
            assert_eq!(c.as_str().parse(), Ok(c));
        }
        for p in [
            PersonalData::Standard,
            PersonalData::Sensitive,
            PersonalData::SpecialCategory,
        ] {
            assert_eq!(p.as_str().parse(), Ok(p));
        }
        assert_eq!("secret".parse::<Classification>(), Err(UnknownValue));
        assert_eq!("Confidential".parse::<Classification>(), Err(UnknownValue));
    }

    #[test]
    fn a_family_wakes_on_everything_under_it() {
        let grid: std::vec::Vec<_> = ALL
            .iter()
            .filter(|t| matches("de.ems.grid.*", t.as_str()))
            .collect();
        assert_eq!(grid.len(), 5);
        assert!(!matches("de.ems.grid.*", SITE_DAY_REPORTED.as_str()));
        assert!(matches("*", SITE_DAY_REPORTED.as_str()));
    }

    #[test]
    fn an_exact_pattern_wakes_on_one_type() {
        assert!(matches(
            "de.ems.site.day.reported",
            "de.ems.site.day.reported"
        ));
        assert!(!matches(
            "de.ems.site.day.reported",
            "de.ems.site.day.closed"
        ));
    }

    #[test]
    fn a_pattern_that_matches_nothing_in_the_catalogue_is_findable() {
        assert!(
            !ALL.iter()
                .any(|t| matches("de.ems.grid.lpc.limit", t.as_str()))
        );
        assert!(ALL.iter().any(|t| matches("de.ems.grid.lpc.*", t.as_str())));
    }

    #[test]
    fn a_star_in_the_middle_backtracks_correctly() {
        let day = "de.ems.site.day.reported";
        assert!(matches("de.*.day.reported", day));
        assert!(matches("de.ems.*.reported", day));
        assert!(!matches("de.ems.*.refused", day));
        assert!(matches("de.ems.site.day.reporte?", day));
        assert!(matches("**", day));
        assert!(matches("", ""));
        assert!(!matches("", day));
        assert!(matches("de.ems.site.day.*d", day));
    }

    #[test]
    fn a_question_mark_is_one_character_not_one_byte() {
        assert!(matches("gr?n", "grün"));
        assert!(!matches("gr??n", "grün"));
        assert!(matches("*ü*", "grün"));
        assert!(matches("ü", "ü"));
        assert!(!matches("ü", "u"));
    }

    #[test]
    fn a_pathological_pattern_stays_bounded() {
        // SR-175: alternating stars cannot drive exponential backtracking. With
        // one backtrack point the work is at most |pattern| × |value| steps, so
        // this returns at once; a recursive matcher would not return at all.
        let pattern: String = "*a".repeat(32);
        let value: String = "a".repeat(4095) + "b";
        assert!(!matches(&pattern, &value));
        assert!(matches(&pattern, &"a".repeat(4096)));
    }
}
