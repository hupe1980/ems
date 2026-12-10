//! Identifiers.
//!
//! A site and everything inside it — assets, circuits, driver templates — is
//! identified by a short human-written string, because those names appear in a
//! TOML file an installer edits, in MQTT topics, in the local UI and in support
//! tickets. A plan is made by software and identified by a UUID.

use core::fmt;
use core::str::FromStr;

use uuid::Uuid;

use crate::error::IdError;

/// The German market and metering locations, from `metering`.
///
/// Re-exported rather than redefined: a MaLo-ID carries a check digit and a
/// MeLo-ID a Vergabestelle prefix, and a second implementation of either would
/// be a second thing that can disagree with the market communication about
/// whether an identifier is valid.
pub use metering::{MaloId, MeloId};

/// The name of one installation, as its owner and its fleet know it.
///
/// Written by a person and never generated: it keys the household's credentials
/// in every fleet service and is the `source` of every event the box sends, so
/// an identity a program makes up at start-up is a different household after
/// each restart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "String", into = "String"))]
pub struct SiteId(String);

impl SiteId {
    /// The name of a site nobody named: `home`.
    #[must_use]
    pub fn new() -> Self {
        Self("home".into())
    }

    /// Validate and wrap a name: 1–64 characters from `a-z`, `0-9`, `.`, `_`
    /// and `-`.
    ///
    /// Upper case is refused and not folded. The same name is configured in the
    /// fleet's services, which compare it exactly.
    ///
    /// # Errors
    /// [`IdError`] when the name is empty, too long, or contains an unsupported
    /// character.
    pub fn named(name: impl AsRef<str>) -> Result<Self, IdError> {
        let name = name.as_ref();
        if let Some(upper) = name.chars().find(char::is_ascii_uppercase) {
            return Err(IdError::BadCharacter(upper));
        }
        if let Some(space) = name.chars().find(|c| c.is_whitespace()) {
            return Err(IdError::BadCharacter(space));
        }
        AssetId::new(name).map(|valid| Self(valid.into()))
    }

    /// The name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for SiteId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SiteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for SiteId {
    type Err = IdError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::named(s)
    }
}

impl TryFrom<String> for SiteId {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::named(value)
    }
}

impl From<SiteId> for String {
    fn from(value: SiteId) -> Self {
        value.0
    }
}

/// The identity of a plan produced by the optimiser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct PlanId(Uuid);

impl PlanId {
    /// A fresh, time-ordered identity.
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    /// The underlying UUID.
    #[must_use]
    pub const fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

impl Default for PlanId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for PlanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

macro_rules! slug_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[cfg_attr(feature = "serde", serde(try_from = "String", into = "String"))]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap a name.
            ///
            /// Accepts 1–64 characters from `a-z`, `0-9`, `.`, `_` and `-`.
            /// Upper case is folded to lower case, so `Wallbox` and `wallbox`
            /// are the same identifier and cannot both appear in one site.
            ///
            /// # Errors
            /// [`IdError`] when the name is empty, too long, or contains an
            /// unsupported character.
            pub fn new(name: impl AsRef<str>) -> Result<Self, IdError> {
                let name = name.as_ref().trim().to_ascii_lowercase();
                if name.is_empty() {
                    return Err(IdError::Empty);
                }
                if name.chars().count() > 64 {
                    return Err(IdError::TooLong(name.chars().count()));
                }
                if let Some(bad) = name
                    .chars()
                    .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
                {
                    return Err(IdError::BadCharacter(bad));
                }
                Ok(Self(name))
            }

            /// The identifier as a string slice.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::new(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

slug_id!(
    /// The name of one asset within a site — `wallbox-garage`, `battery`, `wp`.
    AssetId
);
slug_id!(
    /// The name of one circuit within a site — `main`, `sub-garage`.
    CircuitId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_ids_are_case_folded_and_validated() {
        assert_eq!(
            AssetId::new("Wallbox-Garage").unwrap().as_str(),
            "wallbox-garage"
        );
        assert_eq!(AssetId::new("  battery  ").unwrap().as_str(), "battery");
        assert_eq!(AssetId::new(""), Err(IdError::Empty));
        assert_eq!(AssetId::new("wall box"), Err(IdError::BadCharacter(' ')));
        assert_eq!(AssetId::new("a".repeat(65)), Err(IdError::TooLong(65)));
    }

    #[test]
    fn a_site_keeps_its_name_and_refuses_one_its_fleet_would_not_recognise() {
        assert_eq!(SiteId::new(), SiteId::new(), "a restart is the same site");
        assert_eq!(SiteId::named("haus-1").unwrap().as_str(), "haus-1");
        assert_eq!(SiteId::named("Haus-1"), Err(IdError::BadCharacter('H')));
        assert_eq!(SiteId::named("haus 1"), Err(IdError::BadCharacter(' ')));
        assert_eq!(SiteId::named(" haus"), Err(IdError::BadCharacter(' ')));
        assert_eq!(SiteId::named(""), Err(IdError::Empty));
    }
}
