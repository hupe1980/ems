//! Device profiles: what one device family publishes, as data.
//!
//! A profile is a file in `profiles/`. It names the manufacturer's document,
//! its version and date, how the device is reached and recognised, and the
//! registers of each asset in the document's own numbering, so that it can be
//! checked against the document line by line. Profiles are compiled in and only
//! read.
//!
//! # What a profile rests on
//!
//! [`Evidence`] is not something a profile can claim. It is `recorded` once a
//! [`Recording`] of a real device is in `profiles/recordings/`, which a test
//! replays, and `manual` until then.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use ems_core::prelude::{AssetId, Measurement};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::frame::Space;
use super::map::{
    Answers, Check, Direction, Field, Map, ModelRule, Order, OrderRegister, Point, Presence, Read,
    Word, one, text,
};
use super::registers::Registers;
use super::{Cadence, Kind};

/// Every profile, as its file name and its text.
const PROFILES: [(&str, &str); 2] = [
    (
        "kostal-plenticore",
        include_str!("../../profiles/kostal-plenticore.toml"),
    ),
    ("sungrow-sh", include_str!("../../profiles/sungrow-sh.toml")),
];

/// Every recording, as its file name and its text.
const RECORDINGS: [(&str, &str); 0] = [];

/// What a profile's registers were checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Evidence {
    /// The manufacturer's document.
    Manual,
    /// The document, and at least one recording of a real device.
    Recorded,
}

/// The document a profile was written from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Its title.
    pub title: String,
    /// Its version.
    pub version: String,
    /// Its date, `YYYY-MM-DD`.
    pub date: String,
    /// Where the manufacturer publishes it.
    pub url: String,
}

/// What one device family publishes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// The name a configuration selects it by.
    pub id: String,
    /// Who makes the device.
    pub manufacturer: String,
    /// What the family is called.
    pub name: String,
    /// The document behind every number in the profile.
    pub source: Source,
    wire: Wiring,
    identity: Identity,
    pv: Option<Asset>,
    battery: Option<Asset>,
    meter: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wiring {
    port: u16,
    unit: u8,
    space: Space,
    /// What the document's numbers are above the address on the wire.
    numbering: u16,
    order: WordOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum WordOrder {
    Fixed(Order),
    Stated(StatedOrder),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct StatedOrder {
    register: u16,
    big: u16,
    little: u16,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    model: Model,
    serial: Run,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum Model {
    Code(CodedModel),
    Name(NamedModel),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct CodedModel {
    register: u16,
    codes: Vec<(u16, String)>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedModel {
    register: u16,
    length: u16,
    starts_with: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    register: u16,
    length: u16,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    points: Vec<Entry>,
    presence: Option<Absence>,
    confirm: Option<Question>,
}

/// A fact about the installation that decides what a register means and that the
/// device does not publish, worded to follow "Check that" and "Prüfen Sie, dass".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// In English.
    pub en: String,
    /// In German.
    pub de: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Absence {
    register: u16,
    #[serde(default = "single")]
    length: u16,
    absent: Vec<u16>,
    missing: String,
}

fn single() -> u16 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    register: u16,
    word: Word,
    #[serde(default = "one")]
    scale: f64,
    field: Field,
    direction: Option<Direction>,
}

/// What a device said about itself, where a profile knows it.
///
/// A claim from whatever answered: Modbus authenticates nobody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recognised {
    /// The model.
    pub model: String,
    /// The serial number; empty where the device withholds it.
    pub serial: String,
}

impl Profile {
    /// Every profile, by name.
    #[must_use]
    pub fn all() -> &'static [Profile] {
        static ALL: OnceLock<Vec<Profile>> = OnceLock::new();
        ALL.get_or_init(|| {
            // A file that does not parse fails the tests, never a gateway.
            PROFILES
                .iter()
                .filter_map(|(_, text)| toml::from_str(text).ok())
                .collect()
        })
    }

    /// The profile called `id`.
    #[must_use]
    pub fn find(id: &str) -> Option<&'static Profile> {
        Self::all().iter().find(|p| p.id == id)
    }

    /// The TCP port the device listens on, unless its owner changed it.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.wire.port
    }

    /// The Modbus unit the device answers as, unless its owner changed it.
    #[must_use]
    pub fn unit(&self) -> u8 {
        self.wire.unit
    }

    /// What the profile's registers were checked against.
    #[must_use]
    pub fn evidence(&self) -> Evidence {
        if Recording::all().iter().any(|r| r.profile == self.id) {
            Evidence::Recorded
        } else {
            Evidence::Manual
        }
    }

    /// The assets the device can be read as.
    pub fn kinds(&self) -> impl Iterator<Item = Kind> + '_ {
        [Kind::Meter, Kind::Inverter, Kind::Battery]
            .into_iter()
            .filter(|kind| self.asset(*kind).is_some())
    }

    /// What somebody has to confirm before the device is read as `kind`.
    #[must_use]
    pub fn question(&self, kind: Kind) -> Option<&Question> {
        self.asset(kind)?.confirm.as_ref()
    }

    /// The registers of the device as `kind`.
    ///
    /// # Errors
    /// Where the profile has none, or they are not a [`Map`].
    pub fn map(&self, kind: Kind) -> Result<Map, String> {
        let asset = self
            .asset(kind)
            .ok_or_else(|| format!("{} {} has no such asset", self.manufacturer, self.name))?;
        let (order, stated) = match self.wire.order {
            WordOrder::Fixed(order) => (order, None),
            WordOrder::Stated(s) => (
                Order::Big,
                Some(OrderRegister {
                    read: self.read(s.register, 1)?,
                    big: s.big,
                    little: s.little,
                }),
            ),
        };
        let points = asset
            .points
            .iter()
            .map(|e| {
                Ok(Point {
                    space: self.wire.space,
                    register: self.address(e.register)?,
                    word: e.word,
                    order,
                    scale: e.scale,
                    field: e.field,
                    direction: match e.direction {
                        Some(d) => Some(Direction {
                            register: self.address(d.register)?,
                            ..d
                        }),
                        None => None,
                    },
                })
            })
            .collect::<Result<_, String>>()?;
        let map = Map::new(points)?;
        Ok(match stated {
            Some(register) => map.ordered_by(register),
            None => map,
        })
    }

    /// What the device has to state before it is read as `kind`.
    ///
    /// # Errors
    /// Where the profile has no such asset, or names an impossible register.
    pub fn check(&self, kind: Kind) -> Result<Check, String> {
        let asset = self
            .asset(kind)
            .ok_or_else(|| format!("{} {} has no such asset", self.manufacturer, self.name))?;
        let presence = match &asset.presence {
            None => None,
            Some(p) => Some(Presence {
                read: self.read(p.register, p.length)?,
                absent: p.absent.clone(),
                missing: p.missing.clone(),
            }),
        };
        Ok(Check {
            presence,
            ..self.model_check()?
        })
    }

    /// A driver that reads the device as `kind`.
    ///
    /// # Errors
    /// Where the profile has no such asset.
    pub fn driver(
        &self,
        asset: AssetId,
        kind: Kind,
        unit: u8,
        cadence: Cadence,
    ) -> Result<Registers, String> {
        Ok(Registers::reading(asset, unit, cadence, self.map(kind)?).checking(self.check(kind)?))
    }

    /// The reads that tell whether a device is one of this family: what it is,
    /// then its serial number.
    ///
    /// The first decides. Where [`Profile::recognise`] does not know it, the
    /// second is not worth asking.
    ///
    /// # Errors
    /// Where the profile names an impossible register.
    pub fn identity_reads(&self) -> Result<[Read; 2], String> {
        let model = self.model_check()?.reads();
        let serial = self.read(self.identity.serial.register, self.identity.serial.length)?;
        Ok([*model.first().ok_or("no identity")?, serial])
    }

    /// What `answers` to [`Profile::identity_reads`] say. `None` where the
    /// device is not of this family.
    #[must_use]
    pub fn recognise(&self, answers: &Answers) -> Option<Recognised> {
        let model = self.model_check().ok()?.model(answers).ok()?;
        let [_, serial] = self.identity_reads().ok()?;
        Some(Recognised {
            model,
            serial: answers.get(&serial).map(|w| text(w)).unwrap_or_default(),
        })
    }

    fn asset(&self, kind: Kind) -> Option<&Asset> {
        match kind {
            Kind::Inverter => self.pv.as_ref(),
            Kind::Battery => self.battery.as_ref(),
            Kind::Meter => self.meter.as_ref(),
        }
    }

    fn address(&self, register: u16) -> Result<u16, String> {
        register
            .checked_sub(self.wire.numbering)
            .ok_or_else(|| format!("register {register} has no address"))
    }

    fn read(&self, register: u16, count: u16) -> Result<Read, String> {
        Ok(Read {
            space: self.wire.space,
            address: self.address(register)?,
            count,
        })
    }

    fn model_check(&self) -> Result<Check, String> {
        let model = match &self.identity.model {
            Model::Code(m) => ModelRule::Code {
                read: self.read(m.register, 1)?,
                known: m.codes.iter().cloned().collect::<BTreeMap<_, _>>(),
            },
            Model::Name(m) => ModelRule::Name {
                read: self.read(m.register, m.length)?,
                starts_with: m.starts_with.clone(),
            },
        };
        Ok(Check {
            expected: format!("{} {}", self.manufacturer, self.name),
            model,
            presence: None,
        })
    }
}

/// The raw registers of one real device at one moment, and what they mean.
///
/// Holds nothing that names the device or its owner: neither the serial number
/// nor the address, and the day rather than the time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    /// The profile it was read with.
    pub profile: String,
    /// The model the device stated.
    pub model: String,
    /// The day, `YYYY-MM-DD`.
    pub taken: String,
    /// What each asset read, as somebody compared it with the device's display.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readings: BTreeMap<String, Values>,
    /// What the device answered.
    pub registers: Vec<Words>,
}

/// One answered read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Words {
    /// Which register space.
    pub space: Space,
    /// The address on the wire.
    pub address: u16,
    /// The registers from there.
    pub words: Vec<u16>,
}

/// The quantities of one asset, with their units in their names.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Values {
    /// Power into the asset, watts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_w: Option<f64>,
    /// State of charge, per cent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soc_percent: Option<f64>,
    /// Energy into the asset, watt-hours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_in_wh: Option<f64>,
    /// Energy out of the asset, watt-hours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_out_wh: Option<f64>,
    /// Temperature, degrees Celsius.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<f64>,
    /// Grid frequency, hertz.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
}

impl From<&Measurement> for Values {
    fn from(m: &Measurement) -> Self {
        // A float register carries about seven digits; more would be noise that
        // differs with the way it was computed.
        let round = |v: f64| (v * 1_000.0).round() / 1_000.0;
        Self {
            power_w: m.power.map(|p| round(p.get())),
            soc_percent: m.soc.map(|s| round(s.percent())),
            energy_in_wh: m.energy_in.map(|e| round(e.get())),
            energy_out_wh: m.energy_out.map(|e| round(e.get())),
            temperature_c: m.temperature_c.map(round),
            frequency_hz: m.frequency_hz.map(round),
        }
    }
}

/// How a recording and a configuration name an asset kind.
#[must_use]
pub const fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Inverter => "pv",
        Kind::Battery => "battery",
        Kind::Meter => "meter",
    }
}

impl Recording {
    /// Every recording the profiles rest on.
    #[must_use]
    pub fn all() -> &'static [Recording] {
        static ALL: OnceLock<Vec<Recording>> = OnceLock::new();
        ALL.get_or_init(|| {
            RECORDINGS
                .iter()
                .filter_map(|(_, text)| toml::from_str(text).ok())
                .collect()
        })
    }

    /// What `answers` of a device recognised as `model` recorded on `day` mean.
    ///
    /// Only the reads the profile needs are kept, and the serial number is not
    /// one of them.
    ///
    /// # Errors
    /// Where the profile is not usable.
    pub fn take(
        profile: &Profile,
        model: &str,
        day: time::Date,
        answers: &Answers,
    ) -> Result<Self, String> {
        let mut registers = Vec::new();
        let mut readings = BTreeMap::new();
        for kind in profile.kinds() {
            let (check, map) = (profile.check(kind)?, profile.map(kind)?);
            for read in check.reads().into_iter().chain(map.reads()) {
                if let Some(words) = answers.get(&read)
                    && !registers.iter().any(|w: &Words| {
                        (w.space, w.address, w.words.len())
                            == (read.space, read.address, words.len())
                    })
                {
                    registers.push(Words {
                        space: read.space,
                        address: read.address,
                        words: words.clone(),
                    });
                }
            }
            if let Some(values) = values(&check, &map, answers) {
                readings.insert(kind_name(kind).to_owned(), values);
            }
        }
        Ok(Self {
            profile: profile.id.clone(),
            model: model.to_owned(),
            taken: day.to_string(),
            readings,
            registers,
        })
    }

    /// Whether the profile still reads these registers as they were read then.
    ///
    /// # Errors
    /// What reads differently.
    pub fn replay(&self) -> Result<(), String> {
        let profile = Profile::find(&self.profile)
            .ok_or_else(|| format!("no profile is called `{}`", self.profile))?;
        let answers: Answers = self
            .registers
            .iter()
            .filter_map(|w| {
                let read = Read {
                    space: w.space,
                    address: w.address,
                    count: u16::try_from(w.words.len()).ok()?,
                };
                Some((read, w.words.clone()))
            })
            .collect();
        if self.readings.is_empty() {
            return Err("the recording holds no reading".into());
        }
        for kind in profile.kinds() {
            let name = kind_name(kind);
            let (check, map) = (profile.check(kind)?, profile.map(kind)?);
            let model = check.model(&answers)?;
            if model != self.model {
                return Err(format!("recorded on a {}, read as a {model}", self.model));
            }
            let (was, is) = (
                self.readings.get(name).copied(),
                values(&check, &map, &answers),
            );
            if was != is {
                return Err(format!("{name}: recorded {was:?}, read now {is:?}"));
            }
        }
        Ok(())
    }
}

fn values(check: &Check, map: &Map, answers: &Answers) -> Option<Values> {
    check.judge(answers).ok()?;
    let reading = map.fold(answers, OffsetDateTime::UNIX_EPOCH);
    (!reading.is_empty()).then(|| Values::from(&reading.measurement))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_parses_and_every_recording_replays() {
        for (name, text) in PROFILES {
            let profile: Profile = toml::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(profile.id, name);
        }
        for (name, text) in RECORDINGS {
            let recording: Recording =
                toml::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            recording.replay().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn every_profile_names_its_document_and_can_be_read() {
        for p in Profile::all() {
            let source = &p.source;
            assert!(source.url.starts_with("https://"), "{}", p.id);
            assert!(!source.title.is_empty() && !source.version.is_empty());
            let date = time::format_description::well_known::Iso8601::DATE;
            time::Date::parse(&source.date, &date).expect("a date");
            assert!(p.kinds().count() > 0);
            assert!(p.identity_reads().is_ok());
            for kind in p.kinds() {
                let map = p.map(kind).unwrap_or_else(|e| panic!("{}: {e}", p.id));
                p.check(kind).unwrap_or_else(|e| panic!("{}: {e}", p.id));
                assert_ne!(map.reads(), []);
            }
            if let Model::Code(m) = &p.identity.model {
                let distinct: BTreeMap<_, _> = m.codes.iter().cloned().collect();
                assert_eq!(distinct.len(), m.codes.len(), "{}: a code twice", p.id);
            }
        }
    }

    #[test]
    fn a_profile_cannot_claim_its_evidence() {
        let (_, text) = PROFILES[0];
        let claimed = format!("evidence = \"recorded\"\n{text}");
        assert!(toml::from_str::<Profile>(&claimed).is_err());
    }
}
