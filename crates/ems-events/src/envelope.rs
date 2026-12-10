//! The envelope every EMS event travels in: CloudEvents 1.0, structured mode,
//! with the stack's required attributes. Feature `envelope`.
//!
//! A receiver builds against the same code the senders use:
//!
//! ```
//! use ems_events::{SITE_DAY_REPORTED, envelope::Event};
//! use time::macros::datetime;
//!
//! let sent = Event::new(
//!     SITE_DAY_REPORTED,
//!     "ems://sites/haus-1",
//!     "01924f1e-0000-7000-8000-000000000001",
//!     datetime!(2026-01-16 00:05 UTC),
//!     "haus-1",
//!     serde_json::json!({ "saved_eur": 2.09 }),
//! );
//! let bytes = sent.to_bytes()?;
//! let read = Event::<serde_json::Value>::parse(&bytes, SITE_DAY_REPORTED)?;
//! assert_eq!(read.partitionkey, "haus-1");
//! # Ok::<(), ems_events::envelope::EnvelopeError>(())
//! ```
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
//! [`Event::new`] takes a [`Catalogued`] type: an [`EventType`], which only the
//! catalogue can make, or a [`RoleEvent`] a service declares for a stack role
//! contract. A type from neither does not compile. From that type it sets `dataschema`
//! (CE-3), `dataclassification`, and for personal data `dataregulation` and
//! `datacategory` (CE-6); the caller adds the `partitionkey` (CE-5), and `time`
//! is written in UTC (CE-12). No handler sets any of them by hand.
//!
//! # What a receiver refuses
//!
//! [`Event::parse`] refuses bytes that are not one valid CloudEvents 1.0 event,
//! an uncatalogued type, the wrong type, a missing stack attribute, an extension
//! value the extension does not define (CE-6 requires the refusal), a schema
//! other than the catalogue's, and data of the wrong shape. The CloudEvents
//! rules are [`cloudevents_kit`]'s.
//!
//! # Sans-I/O
//!
//! Nothing here reads a clock or mints an identifier: an emitter passes both in.

use crate::{Classification, EventType, GDPR, PersonalData};
use cloudevents_kit::{Classifications, Data, Event as CloudEvent, Profile, Refusal, json};
use serde::{Serialize, de::DeserializeOwned};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub use cloudevents_kit;

/// What every EMS event has beyond the CloudEvents specification.
const STACK: Profile = Profile::new()
    .require(&["time", "partitionkey", "dataschema"])
    .classification(Classifications {
        levels: &["public", "internal", "confidential", "restricted"],
        regulations: &[GDPR],
        categories: &["standard", "sensitive", "special-category"],
    });

/// Why an event could not be built or read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    /// It is not a valid CloudEvent, or lacks an attribute every EMS event has.
    /// [`Refusal::code`] is stable for a metric, [`Refusal::attribute`] names
    /// the attribute.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// `type` is neither the one expected nor in the catalogue: a newer
    /// emitter or a typo, which a receiver cannot tell apart.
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
        /// The wire name the endpoint reads.
        expected: &'static str,
    },
    /// `dataschema` is not the catalogue's URI for the type.
    #[error("the event follows {found:?}, and {expected} is read against {schema}")]
    WrongSchema {
        /// What the event declared.
        found: String,
        /// The wire name of the type being read.
        expected: &'static str,
        /// The schema URI that type is read against.
        schema: &'static str,
    },
    /// `data` is absent or not the shape the reader expects.
    #[error("the event's data is not what {expected} carries: {detail}")]
    WrongData {
        /// The wire name of the type being read.
        expected: &'static str,
        /// What was wrong with it.
        detail: String,
    },
}

/// One event, and what it carries.
///
/// The attributes the catalogue decides are not fields: they follow from the
/// type and are on the wire ([`Event::cloudevent`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Event<T> {
    /// Unique for this event from this source. Also the Standard Webhooks
    /// message id, so a receiver that de-duplicates and one that verifies look
    /// at the same identifier.
    pub id: String,
    /// Who sent it, a URI reference: `ems://sites/<site>` for a box.
    pub source: String,
    /// When it happened, in UTC.
    pub time: OffsetDateTime,
    /// The aggregate the event is about, the site (CE-5). Events with the same
    /// key are ordered.
    pub partitionkey: String,
    /// What the event is about within its source: a site's day by its date, a
    /// device by its asset id.
    pub subject: Option<String>,
    /// The payload.
    pub data: T,
    event_type: Attributes,
}

/// What a [`Catalogued`] type puts on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Attributes {
    name: &'static str,
    dataschema: &'static str,
    classification: Classification,
    personal: Option<PersonalData>,
}

impl<C: Catalogued> From<C> for Attributes {
    fn from(event_type: C) -> Self {
        Self {
            name: event_type.as_str(),
            dataschema: event_type.dataschema(),
            classification: event_type.classification(),
            personal: event_type.personal_data(),
        }
    }
}

/// What an envelope takes its attributes from: a type of the catalogue, or a
/// [`RoleEvent`] a service emits.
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

/// An EMS type that follows a contract the catalogue does not own, such as a
/// stack role contract: its `dataschema` is that contract's identifier, not an
/// EMS schema URI. The service that emits it declares it, so the catalogue
/// lists only what EMS defines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleEvent {
    name: &'static str,
    dataschema: &'static str,
    classification: Classification,
    personal: Option<PersonalData>,
}

impl RoleEvent {
    /// A type named `name` whose `data` follows `dataschema`.
    ///
    /// # Panics
    /// At compile time when used in a `const`, if `name` is outside the EMS
    /// namespace.
    #[must_use]
    pub const fn new(
        name: &'static str,
        dataschema: &'static str,
        classification: Classification,
        personal: Option<PersonalData>,
    ) -> Self {
        assert!(in_namespace(name), "an EMS type starts with `de.ems.`");
        Self {
            name,
            dataschema,
            classification,
            personal,
        }
    }
}

const fn in_namespace(name: &str) -> bool {
    let (name, prefix) = (name.as_bytes(), crate::PREFIX.as_bytes());
    if name.len() <= prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < prefix.len() {
        if name[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    true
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
        Self {
            id: id.into(),
            source: source.into(),
            time: at.to_offset(time::UtcOffset::UTC),
            partitionkey: partitionkey.into(),
            subject: None,
            data,
            event_type: event_type.into(),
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
    /// The CloudEvent with every attribute the catalogue decides, to match
    /// against a subscription's filters or write in another binding.
    ///
    /// # Errors
    /// [`EnvelopeError::Refused`] where an attribute the caller gave is not one
    /// CloudEvents allows, such as an empty id or a source that is no URI
    /// reference; [`EnvelopeError::WrongData`] where `T` cannot be serialised.
    pub fn cloudevent(&self) -> Result<CloudEvent, EnvelopeError> {
        let kind = self.event_type;
        let time = self.time.format(&Rfc3339).map_err(|_| Refusal::Missing {
            attribute: "time".into(),
        })?;
        let data = Data::json(&self.data).map_err(|refusal| EnvelopeError::WrongData {
            expected: kind.name,
            detail: refusal.to_string(),
        })?;
        let mut event = CloudEvent::builder(&*self.id, &*self.source, kind.name)
            .time(&*time)
            .datacontenttype("application/json")
            .dataschema(kind.dataschema)
            .partitionkey(&*self.partitionkey)
            .dataclassification(kind.classification.as_str())
            .data(data);
        if let Some(category) = kind.personal {
            event = event
                .dataregulation(&[GDPR])
                .datacategory(category.as_str());
        }
        if let Some(subject) = &self.subject {
            event = event.subject(&**subject);
        }
        Ok(event.build()?)
    }

    /// The bytes that travel, and that a signature is computed over.
    ///
    /// # Errors
    /// As [`Event::cloudevent`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, EnvelopeError> {
        Ok(json::to_vec(&self.cloudevent()?))
    }
}

impl<T: DeserializeOwned> Event<T> {
    /// Read an event that must be of `expected` type.
    ///
    /// Metadata is checked before the payload, so a body that is the wrong
    /// *kind* of event says so rather than failing on a field it never had.
    ///
    /// # Errors
    /// [`EnvelopeError`], one variant per check.
    pub fn parse(bytes: &[u8], expected: impl Catalogued) -> Result<Self, EnvelopeError> {
        let name = expected.as_str();
        let event = json::from_slice(bytes)?;
        let found = event.ty().to_owned();
        if found != name {
            return Err(if found.parse::<EventType>().is_ok() {
                EnvelopeError::WrongType {
                    found,
                    expected: name,
                }
            } else {
                EnvelopeError::UnknownType { found }
            });
        }
        STACK.check(&event)?;
        let missing = |attribute: &str| Refusal::Missing {
            attribute: attribute.into(),
        };
        let gdpr = |c: cloudevents_kit::ext::Classification<'_>| {
            c.regulations().any(|entry| entry == GDPR)
        };
        if expected.personal_data().is_some() && !event.classification()?.is_some_and(gdpr) {
            return Err(missing("dataregulation").into());
        }
        let schema = event.dataschema().ok_or_else(|| missing("dataschema"))?;
        if schema != expected.dataschema() {
            return Err(EnvelopeError::WrongSchema {
                found: schema.to_owned(),
                expected: name,
                schema: expected.dataschema(),
            });
        }
        // `Profile::check` has seen both; a leap second or a year `time` cannot
        // hold is a valid CloudEvent and not one EMS sent.
        let time = event.time().ok_or_else(|| missing("time"))?;
        let time =
            OffsetDateTime::parse(time.as_str(), &Rfc3339).map_err(|_| Refusal::Unknown {
                attribute: "time".into(),
                value: time.as_str().into(),
            })?;
        Ok(Self {
            id: event.id().to_owned(),
            source: event.source().to_owned(),
            time,
            partitionkey: event
                .partitionkey()
                .ok_or_else(|| missing("partitionkey"))?
                .to_owned(),
            subject: event.subject().map(str::to_owned),
            data: event
                .data_as()
                .map_err(|refusal| EnvelopeError::WrongData {
                    expected: name,
                    detail: refusal.to_string(),
                })?,
            event_type: expected.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SITE_DAY_CLOSED, SITE_DAY_REPORTED, TEST_PING};
    use serde::Deserialize;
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
        let raw = wire(|j| j["type"] = format!("{}site.day.reportd", crate::PREFIX).into());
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
                expected: SITE_DAY_REPORTED.as_str()
            })
        );
    }

    #[test]
    fn each_missing_attribute_is_named() {
        for name in [
            "id",
            "source",
            "type",
            "time",
            "partitionkey",
            "dataclassification",
            "dataschema",
        ] {
            let raw = wire(|j| {
                j.as_object_mut().unwrap().remove(name);
            });
            assert_eq!(
                Event::<Day>::parse(&raw, SITE_DAY_REPORTED),
                Err(Refusal::Missing {
                    attribute: name.into()
                }
                .into()),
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
                Err(Refusal::Unknown {
                    attribute: attribute.into(),
                    value: value.into()
                }
                .into())
            );
        }
    }

    #[test]
    fn the_regulations_are_a_list_and_personal_data_names_the_gdpr() {
        let read = |edit: fn(&mut serde_json::Value)| {
            Event::<Day>::parse(&wire(edit), SITE_DAY_REPORTED).map(drop)
        };
        assert_eq!(
            read(|j| j["dataregulation"] = " GDPR , GDPR".into()),
            Ok(())
        );
        // The extension has a receiver refuse a regulation it does not know.
        assert_eq!(
            read(|j| j["dataregulation"] = "GDPR,ISO-27001".into()),
            Err(Refusal::Unknown {
                attribute: "dataregulation".into(),
                value: "ISO-27001".into(),
            }
            .into())
        );
        assert_eq!(
            read(|j| {
                j.as_object_mut().unwrap().remove("dataregulation");
            }),
            Err(Refusal::Missing {
                attribute: "dataregulation".into(),
            }
            .into())
        );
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
            Err(EnvelopeError::Refused(Refusal::Unsupported { .. }))
        ));
    }

    #[test]
    fn an_attribute_given_twice_is_refused_rather_than_resolved() {
        // Two readers that keep a different one of the two values disagree
        // about which household an event belongs to.
        let raw = String::from_utf8(wire(|_| ())).unwrap().replacen(
            '{',
            r#"{"partitionkey":"haus-2","#,
            1,
        );
        assert!(matches!(
            Event::<Day>::parse(raw.as_bytes(), SITE_DAY_REPORTED),
            Err(EnvelopeError::Refused(Refusal::Duplicate { .. }))
        ));
    }

    #[test]
    fn an_event_cloudevents_does_not_allow_is_not_sent() {
        let mut nameless = event();
        nameless.id.clear();
        assert!(matches!(
            nameless.to_bytes(),
            Err(EnvelopeError::Refused(refusal)) if refusal.attribute() == Some("id")
        ));
    }

    const ROLE: RoleEvent = RoleEvent::new(
        "de.ems.site.erased",
        "urn:example:erasure:1",
        Classification::Confidential,
        Some(PersonalData::Standard),
    );

    #[test]
    fn a_role_event_round_trips_with_its_own_schema() {
        let sent = Event::new(
            ROLE,
            "s",
            "i",
            datetime!(2026-01-16 00:05:00 UTC),
            "haus-1",
            (),
        );
        let bytes = sent.to_bytes().unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["dataschema"], "urn:example:erasure:1");
        assert_eq!(Event::<()>::parse(&bytes, ROLE).unwrap(), sent);
        // A catalogued reader names the role event as the wrong kind, not a typo.
        assert!(matches!(
            Event::<()>::parse(&bytes, SITE_DAY_REPORTED),
            Err(EnvelopeError::UnknownType { .. })
        ));
    }

    #[test]
    fn a_role_event_outside_the_namespace_is_refused() {
        assert!(in_namespace("de.ems.x"));
        assert!(!in_namespace("de.ems."));
        assert!(!in_namespace("com.example.erased"));
    }
}
