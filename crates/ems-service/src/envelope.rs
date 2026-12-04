//! The envelope every EMS event travels in: CloudEvents 1.0, structured mode,
//! with the stack's required attributes.
//!
//! # Why an envelope at all, when the body would do
//!
//! A body works while there is one message on one link. With two, a receiver has
//! to answer three questions the body cannot: *what is this*, *who sent it*, and
//! *have I already seen it*. CloudEvents answers them once for every link.
//!
//! **Structured** mode rather than binary: the whole event is one JSON document,
//! so the thing that is signed is the thing that is stored, and a body that has
//! been through a proxy that rewrote a header is still verifiable.
//!
//! # What the sender cannot forget
//!
//! [`Event::new`] takes an [`EventType`], which only the catalogue can make, so
//! an uncatalogued type does not compile. From that type it sets `dataschema`
//! (CE-3), `dataclassification`, and for personal data `dataregulation` and
//! `datacategory` (CE-6); the caller adds the `partitionkey` (CE-5), and `time`
//! is written in UTC (CE-12). No handler sets any of them by hand.
//!
//! # What a receiver refuses
//!
//! [`Event::parse`] refuses, each with its own error: bytes that are not JSON, a
//! CloudEvents version it does not speak, an uncatalogued type, the wrong type,
//! a missing required attribute, an extension value the extension does not
//! define (CE-6 requires the refusal), a schema other than the catalogue's, and
//! data of the wrong shape.
//!
//! # Sans-I/O
//!
//! Nothing here reads a clock or mints an identifier: an emitter passes both in.

use ems_events::{Classification, EventType, GDPR, PersonalData};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// The CloudEvents specification version every EMS event carries.
pub const SPEC_VERSION: &str = "1.0";

/// The media type of an EMS event's `data`.
pub const DATA_CONTENT_TYPE: &str = "application/json";

/// Why an event could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    /// The bytes are not a JSON document at all.
    #[error("the event is not JSON: {0}")]
    NotJson(String),
    /// `specversion` is not one this build speaks.
    #[error("the event declares CloudEvents {found}, and this build speaks {SPEC_VERSION}")]
    WrongSpecVersion {
        /// What the event declared.
        found: String,
    },
    /// `type` is not in the catalogue: a newer emitter or a typo, which a
    /// receiver cannot tell apart.
    #[error("{found:?} is not an event type EMS sends")]
    UnknownType {
        /// What the event declared.
        found: String,
    },
    /// `type` is catalogued, but not the one the reader asked for.
    #[error("the event is a {found:?} and this endpoint takes {expected}")]
    WrongType {
        /// What arrived.
        found: String,
        /// What the endpoint reads.
        expected: EventType,
    },
    /// A required attribute is absent.
    #[error("the event has no {0}")]
    MissingAttribute(&'static str),
    /// An extension attribute holds a value its extension does not define.
    #[error("{attribute} {found:?} is not a value this receiver recognises")]
    UnknownValue {
        /// Which attribute.
        attribute: &'static str,
        /// What it held.
        found: String,
    },
    /// `dataschema` is not the catalogue's URI for the type.
    #[error("the event follows {found:?}, and {expected} is read against {}", expected.dataschema())]
    WrongSchema {
        /// What the event declared.
        found: String,
        /// The type whose schema was expected.
        expected: EventType,
    },
    /// `data` is not the shape the reader expects.
    #[error("the event's data is not what {expected} carries: {detail}")]
    WrongData {
        /// Which type was being read.
        expected: EventType,
        /// What `serde` said.
        detail: String,
    },
}

/// One event, and what it carries.
///
/// The field names are the specification's own, which is why `r#type` is spelled
/// the way it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event<T> {
    /// Always [`SPEC_VERSION`].
    pub specversion: String,
    /// Unique for this event from this source. Also the Standard Webhooks
    /// message id, so a receiver that de-duplicates and one that verifies look
    /// at the same identifier.
    pub id: String,
    /// Who sent it, a URI reference: `ems://sites/<site>` for a box.
    pub source: String,
    /// A catalogued type's wire name.
    #[serde(rename = "type")]
    pub r#type: String,
    /// When it happened, RFC 3339 in UTC.
    #[serde(with = "time::serde::rfc3339")]
    pub time: OffsetDateTime,
    /// Always [`DATA_CONTENT_TYPE`].
    pub datacontenttype: String,
    /// The catalogue's versioned schema URI for the type (CE-3).
    pub dataschema: String,
    /// The aggregate the event is about, the site (CE-5). Events with the same
    /// key are ordered.
    pub partitionkey: String,
    /// The catalogue's classification for the type (CE-6).
    pub dataclassification: String,
    /// `GDPR` when the event carries personal data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataregulation: Option<String>,
    /// The personal-data category when `dataregulation` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datacategory: Option<String>,
    /// What the event is about within its source: a site's day by its date, a
    /// device by its asset id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The payload.
    pub data: T,
}

/// What an envelope takes its attributes from: a type of the published
/// catalogue, or a [`RoleEvent`] this service emits.
pub trait Catalogued: Copy {
    /// The wire name, the CloudEvents `type`.
    fn as_str(self) -> &'static str;
    /// The CloudEvents `dataschema`.
    fn dataschema(self) -> &'static str;
    /// The `dataclassification`.
    fn classification(self) -> Classification;
    /// The `datacategory`, when the event carries personal data.
    fn personal_data(self) -> Option<PersonalData>;
}

impl Catalogued for EventType {
    fn as_str(self) -> &'static str {
        EventType::as_str(self)
    }
    fn dataschema(self) -> &'static str {
        EventType::dataschema(self)
    }
    fn classification(self) -> Classification {
        EventType::classification(self)
    }
    fn personal_data(self) -> Option<PersonalData> {
        EventType::personal_data(self)
    }
}

/// A stack role contract emitted under an EMS type, with the profile's URN as
/// `dataschema`. It is declared here, in the service shell, because a published
/// crate names no stack contract (D-018).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleEvent {
    name: &'static str,
    dataschema: &'static str,
    classification: Classification,
    personal: Option<PersonalData>,
}

impl Catalogued for RoleEvent {
    fn as_str(self) -> &'static str {
        self.name
    }
    fn dataschema(self) -> &'static str {
        self.dataschema
    }
    fn classification(self) -> Classification {
        self.classification
    }
    fn personal_data(self) -> Option<PersonalData> {
        self.personal
    }
}

/// `erasure@1`: a household's record was erased. It names the household only
/// by references, which are personal data.
pub const SITE_ERASED: RoleEvent = RoleEvent {
    name: "de.ems.site.erased",
    dataschema: "urn:open-utility-stack:erasure:1",
    classification: Classification::Confidential,
    personal: Some(PersonalData::Standard),
};

/// Every role contract an EMS service emits.
pub const ROLE_EVENTS: &[RoleEvent] = &[SITE_ERASED];

impl<T> Event<T> {
    /// An event of a catalogued type about `partitionkey`, normally the site id.
    pub fn new(
        event_type: impl Catalogued,
        source: impl Into<String>,
        id: impl Into<String>,
        at: OffsetDateTime,
        partitionkey: impl Into<String>,
        data: T,
    ) -> Self {
        let personal = event_type.personal_data();
        Self {
            specversion: SPEC_VERSION.to_owned(),
            id: id.into(),
            source: source.into(),
            r#type: event_type.as_str().to_owned(),
            time: at.to_offset(time::UtcOffset::UTC),
            datacontenttype: DATA_CONTENT_TYPE.to_owned(),
            dataschema: event_type.dataschema().to_owned(),
            partitionkey: partitionkey.into(),
            dataclassification: event_type.classification().as_str().to_owned(),
            dataregulation: personal.map(|_| GDPR.to_owned()),
            datacategory: personal.map(|p| p.as_str().to_owned()),
            subject: None,
            data,
        }
    }

    /// What the event is about within its source.
    #[must_use]
    pub fn about(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }
}

impl<T: Serialize> Event<T> {
    /// The bytes that travel, and that a signature is computed over.
    ///
    /// # Errors
    /// [`EnvelopeError::NotJson`] if `T` cannot be serialised, which for the
    /// payloads in this workspace it always can.
    pub fn to_bytes(&self) -> Result<Vec<u8>, EnvelopeError> {
        serde_json::to_vec(self).map_err(|e| EnvelopeError::NotJson(e.to_string()))
    }
}

impl<T: serde::de::DeserializeOwned> Event<T> {
    /// Read an event that must be of `expected` type.
    ///
    /// Metadata is checked before the payload, so a body that is the wrong
    /// *kind* of event says so rather than failing on a field it never had.
    ///
    /// # Errors
    /// [`EnvelopeError`], one variant per check.
    pub fn parse(bytes: &[u8], expected: EventType) -> Result<Self, EnvelopeError> {
        let head: Head =
            serde_json::from_slice(bytes).map_err(|e| EnvelopeError::NotJson(e.to_string()))?;
        let required =
            |value: Option<String>, name| value.ok_or(EnvelopeError::MissingAttribute(name));
        let version = required(head.specversion, "specversion")?;
        if version != SPEC_VERSION {
            return Err(EnvelopeError::WrongSpecVersion { found: version });
        }
        let found = required(head.r#type, "type")?;
        let Ok(kind) = found.parse::<EventType>() else {
            return Err(EnvelopeError::UnknownType { found });
        };
        if kind != expected {
            return Err(EnvelopeError::WrongType { found, expected });
        }
        required(head.partitionkey, "partitionkey")?;
        let class = required(head.dataclassification, "dataclassification")?;
        recognise::<Classification>("dataclassification", class)?;
        if let Some(regulation) = head.dataregulation
            && regulation != GDPR
        {
            return Err(EnvelopeError::UnknownValue {
                attribute: "dataregulation",
                found: regulation,
            });
        }
        if let Some(category) = head.datacategory {
            recognise::<PersonalData>("datacategory", category)?;
        }
        let schema = required(head.dataschema, "dataschema")?;
        if schema != expected.dataschema() {
            return Err(EnvelopeError::WrongSchema {
                found: schema,
                expected,
            });
        }
        serde_json::from_slice(bytes).map_err(|e| EnvelopeError::WrongData {
            expected,
            detail: e.to_string(),
        })
    }
}

fn recognise<V: std::str::FromStr>(
    attribute: &'static str,
    found: String,
) -> Result<(), EnvelopeError> {
    match found.parse::<V>() {
        Ok(_) => Ok(()),
        Err(_) => Err(EnvelopeError::UnknownValue { attribute, found }),
    }
}

/// Just enough of an event to decide whether to read the rest of it.
#[derive(Deserialize)]
struct Head {
    specversion: Option<String>,
    #[serde(rename = "type")]
    r#type: Option<String>,
    dataschema: Option<String>,
    partitionkey: Option<String>,
    dataclassification: Option<String>,
    dataregulation: Option<String>,
    datacategory: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ems_events::{SITE_DAY_CLOSED, SITE_DAY_REPORTED, TEST_PING};
    use time::macros::datetime;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Day {
        saved_eur: f64,
    }

    fn event() -> Event<Day> {
        Event::new(
            SITE_DAY_REPORTED,
            "ems://sites/haus-1",
            "01924f1e-0000-7000-8000-000000000001",
            datetime!(2026-01-16 01:05:00 +01:00),
            "haus-1",
            Day { saved_eur: 2.09 },
        )
        .about("2026-01-15")
    }

    fn wire(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut json: serde_json::Value =
            serde_json::from_slice(&event().to_bytes().unwrap()).unwrap();
        edit(&mut json);
        serde_json::to_vec(&json).unwrap()
    }

    #[test]
    fn an_event_round_trips_through_the_bytes_that_are_signed() {
        let sent = event();
        let read = Event::<Day>::parse(&sent.to_bytes().unwrap(), SITE_DAY_REPORTED).unwrap();
        assert_eq!(read, sent);
    }

    #[test]
    fn the_sender_sets_every_stack_attribute_from_the_catalogue() {
        // SR-177, CE-3/5/6/12.
        let json: serde_json::Value = serde_json::from_slice(&event().to_bytes().unwrap()).unwrap();
        assert_eq!(json["specversion"], "1.0");
        assert_eq!(json["type"], "de.ems.site.day.reported");
        assert_eq!(json["dataschema"], SITE_DAY_REPORTED.dataschema());
        assert_eq!(json["partitionkey"], "haus-1");
        assert_eq!(json["dataclassification"], "confidential");
        assert_eq!(json["dataregulation"], "GDPR");
        assert_eq!(json["datacategory"], "standard");
        assert_eq!(json["datacontenttype"], "application/json");
        assert_eq!(json["subject"], "2026-01-15");
        // A local offset is written as the same instant in UTC.
        assert_eq!(json["time"], "2026-01-16T00:05:00Z");
    }

    #[test]
    fn an_event_without_personal_data_says_so_by_omission() {
        let ping = Event::new(
            TEST_PING,
            "s",
            "i",
            datetime!(2026-01-16 00:05:00 UTC),
            "haus-1",
            (),
        );
        let json: serde_json::Value = serde_json::from_slice(&ping.to_bytes().unwrap()).unwrap();
        assert_eq!(json["dataclassification"], "internal");
        assert!(json.get("dataregulation").is_none());
        assert!(json.get("datacategory").is_none());
        assert!(json.get("subject").is_none());
    }

    #[test]
    fn an_event_type_outside_the_catalogue_is_refused() {
        // SR-173: the typo case. `reportd` must not read as a different endpoint.
        // Built from the prefix so `check-events` does not take the typo for a type.
        let raw = wire(|j| j["type"] = format!("{}site.day.reportd", ems_events::PREFIX).into());
        assert!(matches!(
            Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
            Err(EnvelopeError::UnknownType { .. })
        ));
    }

    #[test]
    fn a_catalogued_event_for_another_endpoint_says_so() {
        let raw = wire(|j| j["type"] = SITE_DAY_CLOSED.as_str().into());
        assert_eq!(
            Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
            Err(EnvelopeError::WrongType {
                found: SITE_DAY_CLOSED.as_str().into(),
                expected: SITE_DAY_REPORTED
            })
        );
    }

    #[test]
    fn each_missing_attribute_is_named() {
        for name in [
            "specversion",
            "type",
            "partitionkey",
            "dataclassification",
            "dataschema",
        ] {
            let raw = wire(|j| {
                j.as_object_mut().unwrap().remove(name);
            });
            assert_eq!(
                Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
                Err(EnvelopeError::MissingAttribute(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn an_unrecognised_classification_is_refused() {
        // SR-177: CE-6 requires refusal, not a default.
        for (attribute, value) in [
            ("dataclassification", "secret"),
            ("dataclassification", "Confidential"),
            ("dataregulation", "HIPAA"),
            ("datacategory", "special"),
        ] {
            let raw = wire(|j| j[attribute] = value.into());
            assert_eq!(
                Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
                Err(EnvelopeError::UnknownValue {
                    attribute,
                    found: value.into()
                })
            );
        }
    }

    #[test]
    fn a_schema_other_than_the_catalogue_s_is_refused() {
        let raw = wire(|j| j["dataschema"] = "https://example.org/day.json".into());
        assert!(matches!(
            Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
            Err(EnvelopeError::WrongSchema { .. })
        ));
    }

    #[test]
    fn the_right_event_with_the_wrong_body_is_a_different_fault() {
        let raw = wire(|j| j["data"]["saved_eur"] = "two euros".into());
        assert!(matches!(
            Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
            Err(EnvelopeError::WrongData { .. })
        ));
    }

    #[test]
    fn a_future_cloudevents_version_is_refused_rather_than_guessed_at() {
        let raw = wire(|j| j["specversion"] = "2.0".into());
        assert!(matches!(
            Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
            Err(EnvelopeError::WrongSpecVersion { .. })
        ));
    }
}
