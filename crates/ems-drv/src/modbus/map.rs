//! What a vendor's registers mean.
//!
//! A [`Point`] says where a quantity lives, how it is coded and which field of
//! a [`Measurement`] it becomes. A [`Map`] is the points of one asset, and a
//! [`Check`] is what the device has to state about itself before its map is
//! believed. All three are data and pure functions: [`Map::reads`] lists the
//! reads one round needs and [`Map::fold`] turns the answers into a reading.
//! The live driver, a one-off readout and a recording replayed in a test go
//! through the same two.
//!
//! # A value is right or absent
//!
//! Vendors mark "not available" with a reserved bit pattern: all bits set where
//! a number is unsigned, the largest or the smallest value where it is signed,
//! and a float that is no number. Scaled, each of them is a plausible reading
//! of something. They are absent here for every point, and no map can say
//! otherwise.

use std::collections::BTreeMap;

use ems_core::prelude::{Energy, Measurement, Power, Soc};
use time::OffsetDateTime;

use super::frame::Space;

/// How a number is coded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Word {
    /// One register, unsigned.
    #[default]
    U16,
    /// One register, two's complement.
    S16,
    /// Two registers, unsigned.
    U32,
    /// Two registers, two's complement.
    S32,
    /// Two registers, IEEE 754 single precision.
    F32,
}

/// Which of a value's two registers comes first.
///
/// The most common way a register map is read wrongly and still looks
/// plausible: 1.8 kW read the other way round is 118 MW.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Order {
    /// The most significant register first, as Modbus orders its bytes.
    #[default]
    Big,
    /// The least significant register first.
    Little,
}

impl Word {
    /// How many registers it occupies.
    #[must_use]
    pub const fn registers(self) -> u16 {
        match self {
            Self::U16 | Self::S16 => 1,
            Self::U32 | Self::S32 | Self::F32 => 2,
        }
    }

    /// The value in `words`. `None` where too few arrived, or where they hold
    /// the pattern that says there is none.
    #[must_use]
    pub fn read(self, words: &[u16], order: Order) -> Option<f64> {
        let wide = || {
            let (first, second) = (*words.first()?, *words.get(1)?);
            let (high, low) = match order {
                Order::Big => (first, second),
                Order::Little => (second, first),
            };
            Some((u32::from(high) << 16) | u32::from(low))
        };
        match self {
            Self::U16 => {
                let raw = *words.first()?;
                (raw != u16::MAX).then(|| f64::from(raw))
            }
            Self::S16 => {
                let raw = words.first()?.cast_signed();
                (raw != i16::MIN && raw != i16::MAX).then(|| f64::from(raw))
            }
            Self::U32 => {
                let raw = wide()?;
                (raw != u32::MAX).then(|| f64::from(raw))
            }
            Self::S32 => {
                let raw = wide()?.cast_signed();
                (raw != i32::MIN && raw != i32::MAX).then(|| f64::from(raw))
            }
            Self::F32 => {
                let value = f32::from_bits(wide()?);
                value.is_finite().then(|| f64::from(value))
            }
        }
    }
}

/// Which part of a [`Measurement`] a point becomes.
///
/// Deliberately a short list. Every entry is a field some driver in this
/// workspace already fills from a standard, so a register map can only ever say
/// a thing the rest of the box already knows how to use — rather than becoming a
/// second, parallel device model that only this driver understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Field {
    /// Active power in watts, **load convention** — positive into the asset.
    ///
    /// A vendor that publishes generation as positive is corrected with a
    /// negative scale.
    Power,
    /// A temperature in degrees Celsius.
    ///
    /// For a heat pump this is the **indoor** temperature: the one state the
    /// planner's thermal model is integrated from.
    TemperatureC,
    /// A state of charge, as a fraction — so a register in per cent has a scale
    /// of `0.01`.
    Soc,
    /// Cumulative energy into the asset, in Wh. Imported, for a grid meter.
    EnergyIn,
    /// Cumulative energy out of the asset, in Wh. Exported, for a grid meter.
    EnergyOut,
    /// Grid frequency in hertz.
    FrequencyHz,
    /// Cable presence, 0 disconnected or 1 connected.
    VehicleConnected,
    /// Vehicle-reported usable capacity in Wh.
    VehicleCapacityWh,
}

/// Where a device says which way a power flows, for a register that holds the
/// size and no direction anybody documents.
///
/// With neither flag set nothing flows. With both set the device contradicts
/// itself, and the power is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Direction {
    /// The register of flags, in the point's own register space.
    pub register: u16,
    /// The bit that is set while power flows into the asset; 0 is the lowest.
    pub into: u8,
    /// The bit that is set while power flows out of it.
    pub out_of: u8,
}

impl Direction {
    fn sign(self, flags: u16) -> Option<f64> {
        let set = |bit: u8| Some(flags.checked_shr(bit.into())? & 1 == 1);
        match (set(self.into)?, set(self.out_of)?) {
            (true, false) => Some(1.0),
            (false, true) => Some(-1.0),
            (false, false) => Some(0.0),
            (true, true) => None,
        }
    }
}

/// One value in a vendor's map.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Point {
    /// Which register space it lives in.
    #[cfg_attr(feature = "serde", serde(default))]
    pub space: Space,
    /// The first register.
    pub register: u16,
    /// How it is coded.
    #[cfg_attr(feature = "serde", serde(default))]
    pub word: Word,
    /// Which of its two registers comes first.
    #[cfg_attr(feature = "serde", serde(default))]
    pub order: Order,
    /// What to multiply the raw value by to reach the field's own unit.
    #[cfg_attr(feature = "serde", serde(default = "one"))]
    pub scale: f64,
    /// Which field of a measurement it becomes.
    pub field: Field,
    /// Where the device says which way the power flows, where the register
    /// itself does not.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub direction: Option<Direction>,
}

/// The scale a register map assumes where a point names none.
#[cfg(feature = "serde")]
pub(crate) fn one() -> f64 {
    1.0
}

/// One read: where, and how many registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Read {
    /// Which register space.
    pub space: Space,
    /// The first register.
    pub address: u16,
    /// How many.
    pub count: u16,
}

/// What a device answered. A read it refused is not in it.
pub type Answers = BTreeMap<Read, Vec<u16>>;

/// A register in which the device states the word order it was set to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderRegister {
    /// The register.
    pub read: Read,
    /// What it holds for [`Order::Big`].
    pub big: u16,
    /// What it holds for [`Order::Little`].
    pub little: u16,
}

/// What one round of reads said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// The quantities of the asset.
    pub measurement: Measurement,
    /// Whether a vehicle is connected, where the map has a point for it.
    pub connected: Option<bool>,
    /// The vehicle's usable capacity in Wh.
    pub capacity_wh: Option<f64>,
}

impl Reading {
    /// Whether the device said nothing at all: every point was refused, or
    /// holds the pattern for "not available".
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let m = &self.measurement;
        let nothing = Measurement::at(m.at);
        *m == nothing && self.connected.is_none() && self.capacity_wh.is_none()
    }
}

/// The points of one asset.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    points: Vec<Point>,
    order: Option<OrderRegister>,
}

impl Map {
    /// A map of `points`.
    ///
    /// # Errors
    /// Says what is wrong with it: no points, a point past the last register, a
    /// scale that is no number, a flag beyond a register's sixteen bits, or a
    /// direction for something that is not a power.
    pub fn new(points: Vec<Point>) -> Result<Self, String> {
        if points.is_empty() {
            return Err("the register map names no points".into());
        }
        for p in &points {
            let at = p.register;
            if at.checked_add(p.word.registers() - 1).is_none() {
                return Err(format!("the point at register {at} runs past the last one"));
            }
            if !p.scale.is_finite() || p.scale == 0.0 {
                return Err(format!("the point at register {at} has no usable scale"));
            }
            if let Some(d) = p.direction {
                if p.field != Field::Power {
                    return Err(format!("register {at} is no power and has no direction"));
                }
                if d.into > 15 || d.out_of > 15 || d.into == d.out_of {
                    return Err(format!(
                        "the direction of register {at} needs two different bits, 0 to 15"
                    ));
                }
            }
        }
        Ok(Self {
            points,
            order: None,
        })
    }

    /// The same map, with the word order the device states.
    ///
    /// It then governs every value of two registers. Where it cannot be read,
    /// those values are absent.
    #[must_use]
    pub fn ordered_by(mut self, register: OrderRegister) -> Self {
        self.order = Some(register);
        self
    }

    /// Every read one round needs, each once.
    ///
    /// The word order and the direction flags are read in the round whose values
    /// they govern, directly before the first of them: both can change while the
    /// device runs.
    #[must_use]
    pub fn reads(&self) -> Vec<Read> {
        let mut out: Vec<Read> = Vec::new();
        let mut add = |read: Read| {
            if !out.contains(&read) {
                out.push(read);
            }
        };
        if let Some(order) = self.order {
            add(order.read);
        }
        for point in &self.points {
            if let Some(flags) = flags_of(point) {
                add(flags);
            }
            add(read_of(point));
        }
        out
    }

    /// What `answers` mean, taken at `at`.
    ///
    /// The first point of a field that holds a value fills it, so a map can
    /// name an older register after the newer one.
    #[must_use]
    pub fn fold(&self, answers: &Answers, at: OffsetDateTime) -> Reading {
        let mut reading = Reading {
            measurement: Measurement::at(at),
            connected: None,
            capacity_wh: None,
        };
        let stated = self.order.map(|o| {
            let raw = *answers.get(&o.read)?.first()?;
            match raw {
                _ if raw == o.big => Some(Order::Big),
                _ if raw == o.little => Some(Order::Little),
                _ => None,
            }
        });
        for point in &self.points {
            let order = match stated {
                Some(order) if point.word.registers() > 1 => order,
                _ => Some(point.order),
            };
            if let Some(value) = order.and_then(|order| value_of(point, order, answers)) {
                reading.take(point.field, value);
            }
        }
        reading
    }
}

fn read_of(point: &Point) -> Read {
    Read {
        space: point.space,
        address: point.register,
        count: point.word.registers(),
    }
}

fn flags_of(point: &Point) -> Option<Read> {
    point.direction.map(|d| Read {
        space: point.space,
        address: d.register,
        count: 1,
    })
}

fn value_of(point: &Point, order: Order, answers: &Answers) -> Option<f64> {
    let raw = point.word.read(answers.get(&read_of(point))?, order)?;
    let value = match point.direction {
        None => raw * point.scale,
        Some(direction) => {
            let flags = *answers.get(&flags_of(point)?)?.first()?;
            (raw * point.scale).abs() * direction.sign(flags)?
        }
    };
    value.is_finite().then_some(value)
}

impl Reading {
    fn take(&mut self, field: Field, value: f64) {
        let m = &mut self.measurement;
        let counter = || (value >= 0.0).then(|| Energy::new(value));
        match field {
            Field::Power => {
                m.power.get_or_insert(Power::new(value));
            }
            Field::TemperatureC => {
                m.temperature_c.get_or_insert(value);
            }
            Field::FrequencyHz => {
                m.frequency_hz.get_or_insert(value);
            }
            Field::Soc => m.soc = m.soc.or_else(|| Soc::new(value).ok()),
            Field::EnergyIn => m.energy_in = m.energy_in.or_else(counter),
            Field::EnergyOut => m.energy_out = m.energy_out.or_else(counter),
            Field::VehicleConnected => {
                self.connected = self.connected.or(match value {
                    0.0 => Some(false),
                    1.0 => Some(true),
                    _ => None,
                });
            }
            Field::VehicleCapacityWh => {
                self.capacity_wh = self.capacity_wh.or((value > 0.0).then_some(value));
            }
        }
    }
}

/// What a device states about itself that makes it the one a map was written
/// for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What the device should be, for the message that says it is not.
    pub expected: String,
    /// How its model is told.
    pub model: ModelRule,
    /// Whether the asset is there at all, where the device says so.
    pub presence: Option<Presence>,
}

/// How a device's model is told from its registers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRule {
    /// One register holds a type code.
    Code {
        /// Where.
        read: Read,
        /// Every code the map is for, and the model it stands for.
        known: BTreeMap<u16, String>,
    },
    /// A run of registers holds the product's name.
    Name {
        /// Where.
        read: Read,
        /// What the name starts with, in any case.
        starts_with: String,
    },
}

/// Registers that say an asset is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    /// Where.
    pub read: Read,
    /// The values that mean there is none, where every register holds one.
    pub absent: Vec<u16>,
    /// What is missing then, in words.
    pub missing: String,
}

impl Check {
    fn model_read(&self) -> Read {
        match &self.model {
            ModelRule::Code { read, .. } | ModelRule::Name { read, .. } => *read,
        }
    }

    /// Whether the device said what it is, right or wrong. A busy one refuses
    /// the read, which is no statement about its model.
    pub(crate) fn stated(&self, answers: &Answers) -> bool {
        answers.contains_key(&self.model_read())
    }

    /// The reads [`Check::judge`] needs.
    #[must_use]
    pub fn reads(&self) -> Vec<Read> {
        std::iter::once(self.model_read())
            .chain(self.presence.as_ref().map(|p| p.read))
            .collect()
    }

    /// The device's model, where it is one the map is for and has the asset.
    ///
    /// # Errors
    /// What answered instead, in words.
    pub fn judge(&self, answers: &Answers) -> Result<String, String> {
        let model = self.model(answers)?;
        // A device that does not answer this one has not said there is none:
        // the register is newer than its firmware.
        if let Some(presence) = &self.presence
            && let Some(words) = answers.get(&presence.read)
            && words.iter().all(|w| presence.absent.contains(w))
        {
            return Err(format!("the {model} reports: {}", presence.missing));
        }
        Ok(model)
    }

    /// The device's model, whether or not it has the asset.
    ///
    /// # Errors
    /// What answered instead, in words.
    pub fn model(&self, answers: &Answers) -> Result<String, String> {
        let expected = &self.expected;
        let silent = || format!("expected {expected}; the device does not say what it is");
        match &self.model {
            ModelRule::Code { read, known } => {
                let code = answers
                    .get(read)
                    .and_then(|w| w.first())
                    .ok_or_else(silent)?;
                known.get(code).cloned().ok_or_else(|| {
                    format!("expected {expected}; the device states type code {code:#06x}")
                })
            }
            ModelRule::Name { read, starts_with } => {
                let name = text(answers.get(read).ok_or_else(silent)?);
                if name
                    .to_ascii_lowercase()
                    .starts_with(&starts_with.to_ascii_lowercase())
                {
                    Ok(name)
                } else {
                    Err(format!(
                        "expected {expected}; the device calls itself \"{name}\""
                    ))
                }
            }
        }
    }
}

/// A text in registers: two bytes each, NUL-padded.
///
/// Printable ASCII only, and the rest dropped: this text is shown to an
/// installer and written to a log, and it was chosen by whatever answered.
#[must_use]
pub fn text(registers: &[u16]) -> String {
    registers
        .iter()
        .flat_map(|r| r.to_be_bytes())
        .take_while(|b| *b != 0)
        .filter(|b| b.is_ascii_graphic() || *b == b' ')
        .map(char::from)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn point(register: u16, word: Word, field: Field) -> Point {
        Point {
            space: Space::Holding,
            register,
            word,
            order: Order::Big,
            scale: 1.0,
            field,
            direction: None,
        }
    }

    fn answers(words: &[(u16, &[u16])]) -> Answers {
        words
            .iter()
            .map(|(address, words)| {
                let read = Read {
                    space: Space::Holding,
                    address: *address,
                    count: u16::try_from(words.len()).unwrap(),
                };
                (read, words.to_vec())
            })
            .collect()
    }

    #[test]
    fn the_word_order_of_a_two_register_value_is_declared_and_not_assumed() {
        let f = 1_800.5_f32.to_bits();
        let (high, low) = ((f >> 16) as u16, (f & 0xffff) as u16);
        for (word, big, value) in [
            (Word::U32, [0, 1_800], 1_800.0),
            (Word::S32, [0xFFFF, 0xF8F8], -1_800.0),
            (Word::F32, [high, low], 1_800.5),
        ] {
            let little = [big[1], big[0]];
            assert_eq!(word.read(&big, Order::Big), Some(value), "{word:?}");
            assert_eq!(word.read(&little, Order::Little), Some(value), "{word:?}");
            assert_ne!(word.read(&little, Order::Big), Some(value), "{word:?}");
        }
        assert_eq!(Word::S16.read(&[0xFFFF], Order::Big), Some(-1.0));
    }

    #[test]
    fn a_value_that_says_there_is_none_is_absent() {
        let f = |v: f32| [(v.to_bits() >> 16) as u16, (v.to_bits() & 0xffff) as u16];
        for (word, none) in [
            (Word::U16, vec![0xFFFF]),
            (Word::S16, vec![0x8000]),
            (Word::S16, vec![0x7FFF]),
            (Word::U32, vec![0xFFFF, 0xFFFF]),
            (Word::S32, vec![0x8000, 0]),
            (Word::S32, vec![0x7FFF, 0xFFFF]),
            (Word::F32, f(f32::NAN).to_vec()),
            (Word::F32, f(f32::INFINITY).to_vec()),
        ] {
            assert_eq!(word.read(&none, Order::Big), None, "{word:?} {none:x?}");
            let swapped: Vec<u16> = none.iter().rev().copied().collect();
            assert_eq!(word.read(&swapped, Order::Little), None, "{word:?}");
        }
    }

    #[test]
    fn a_value_whose_registers_did_not_all_arrive_is_absent_rather_than_half_read() {
        assert_eq!(Word::U32.read(&[7], Order::Big), None);
        assert_eq!(Word::F32.read(&[7], Order::Little), None);
        assert_eq!(Word::U16.read(&[], Order::Big), None);
    }

    #[test]
    fn the_direction_comes_from_the_flags_whatever_sign_the_register_has() {
        let mut power = point(10, Word::S16, Field::Power);
        power.direction = Some(Direction {
            register: 5,
            into: 1,
            out_of: 2,
        });
        let map = Map::new(vec![power]).unwrap();
        for (flags, raw, expected) in [
            (0b010, 1_500_i16, Some(1_500.0)),
            (0b010, -1_500, Some(1_500.0)),
            (0b100, 1_500, Some(-1_500.0)),
            (0b100, -1_500, Some(-1_500.0)),
            (0b001, 3, Some(0.0)),
            (0b110, 1_500, None),
        ] {
            let got = map.fold(&answers(&[(5, &[flags]), (10, &[raw.cast_unsigned()])]), AT);
            assert_eq!(
                got.measurement.power,
                expected.map(Power::new),
                "{flags:#b}"
            );
        }
        let no_flags = map.fold(&answers(&[(10, &[1_500])]), AT);
        assert_eq!(no_flags.measurement.power, None);
    }

    #[test]
    fn a_stated_word_order_governs_the_round_it_was_read_in() {
        let read = Read {
            space: Space::Holding,
            address: 5,
            count: 1,
        };
        let map = Map::new(vec![
            point(20, Word::U32, Field::Power),
            point(30, Word::U16, Field::TemperatureC),
        ])
        .unwrap()
        .ordered_by(OrderRegister {
            read,
            big: 1,
            little: 0,
        });
        let round = |order: u16, words: &[u16]| {
            map.fold(&answers(&[(5, &[order]), (20, words), (30, &[21])]), AT)
                .measurement
        };
        assert_eq!(round(1, &[0, 1_800]).power, Some(Power::new(1_800.0)));
        assert_eq!(round(0, &[1_800, 0]).power, Some(Power::new(1_800.0)));
        let unknown = round(7, &[0, 1_800]);
        assert_eq!((unknown.power, unknown.temperature_c), (None, Some(21.0)));
    }

    #[test]
    fn an_older_register_fills_in_where_the_newer_one_holds_nothing() {
        let map = Map::new(vec![
            point(1, Word::U16, Field::EnergyOut),
            point(2, Word::U16, Field::EnergyOut),
        ])
        .unwrap();
        let out = |a: &[(u16, &[u16])]| map.fold(&answers(a), AT).measurement.energy_out;
        assert_eq!(out(&[(1, &[10]), (2, &[20])]), Some(Energy::new(10.0)));
        assert_eq!(out(&[(1, &[0xFFFF]), (2, &[20])]), Some(Energy::new(20.0)));
        assert_eq!(out(&[(2, &[20])]), Some(Energy::new(20.0)));
        assert!(map.fold(&answers(&[(1, &[0xFFFF])]), AT).is_empty());
    }

    #[test]
    fn a_map_that_cannot_be_read_is_refused() {
        let good = point(1, Word::U16, Field::Power);
        let with = |change: &dyn Fn(&mut Point)| {
            let mut p = good;
            change(&mut p);
            Map::new(vec![p])
        };
        assert!(Map::new(Vec::new()).is_err());
        assert!(with(&|_| {}).is_ok());
        assert!(
            with(&|p| {
                p.register = u16::MAX;
                p.word = Word::U32;
            })
            .is_err()
        );
        assert!(with(&|p| p.scale = f64::NAN).is_err());
        assert!(with(&|p| p.scale = 0.0).is_err());
        let flags = |into, out_of| {
            Some(Direction {
                register: 9,
                into,
                out_of,
            })
        };
        assert!(with(&|p| p.direction = flags(1, 16)).is_err());
        assert!(with(&|p| p.direction = flags(1, 1)).is_err());
        assert!(
            with(&|p| {
                p.field = Field::Soc;
                p.direction = flags(1, 2);
            })
            .is_err()
        );
    }

    #[test]
    fn what_the_device_calls_itself_cannot_carry_a_control_character() {
        assert_eq!(text(&[0x410a, 0x1b42, 0x0000, 0x4343]), "AB");
    }
}
