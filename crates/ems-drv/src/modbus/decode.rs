//! Register blocks, as a household understands them.
//!
//! Every function here is a fold from one model's registers into the
//! [`Measurement`] the guard reads. The register maps, the scale factors and the
//! "not implemented" values are [`sunspec_kit`]'s; this module only says which
//! quantity goes where, and with which sign.
//!
//! # A quantity is right or absent
//!
//! SunSpec stores a value and a separate signed exponent: `W = 231`,
//! `W_SF = 1` is 2 310 watts. Either register may hold a sentinel instead
//! (`0x8000`), and an exponent outside −10..=10 is a register that was misread.
//! A reading without a usable scale is not a reading: 4 998 could be 499,8 W or
//! 49,98 kW, and both look like a plausible household. The field stays empty
//! and the guard falls back to its conservative assumption for the asset.

use ems_core::prelude::{Energy, Measurement, Power, Soc};
use sunspec_kit::{Model, Quantity};

/// The exponents SunSpec defines a scale factor over (DIM v1.2 § 6.4.8).
const SCALE_FACTOR_RANGE: std::ops::RangeInclusive<i16> = -10..=10;

/// A device's scale factor for the limit it takes, once it is known to be one.
///
/// The only way to a factor for a **write**. The sentinel `0x8000` and every
/// exponent outside the specification's range are refused here, so no caller
/// can scale a limit by a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LimitScale(i16);

impl LimitScale {
    /// The scale factor in a register, if it holds one.
    pub(crate) fn new(exponent: i16) -> Option<Self> {
        SCALE_FACTOR_RANGE
            .contains(&exponent)
            .then_some(Self(exponent))
    }

    /// What one count of the register is worth.
    pub(crate) fn unit(self) -> f64 {
        10f64.powi(i32::from(self.0))
    }

    /// The exponent as the device states it.
    pub(crate) fn exponent(self) -> i16 {
        self.0
    }
}

/// Where a model keeps a point, counted from the first register of its body.
pub(crate) fn offset(id: u16, name: &str) -> Option<u16> {
    let mut at = 0u16;
    for point in sunspec_kit::model(id)?.group.points {
        if point.name == name {
            // `ID` and `L` come first in every definition and are not the body.
            return at.checked_sub(2);
        }
        at = at.checked_add(point.size)?;
    }
    None
}

/// A model from its body.
///
/// The header states what arrived, not what was promised: a point beyond a
/// short answer is then absent, and the points before it are still read.
pub(crate) fn model(id: u16, body: &[u16]) -> Option<Model> {
    let len = u16::try_from(body.len()).ok()?;
    let words: Vec<u16> = [id, len].into_iter().chain(body.iter().copied()).collect();
    Model::new(0, words).ok()
}

/// Fold one model's registers, without its header, into a measurement.
///
/// Unknown models are ignored rather than refused: a device publishes what it
/// publishes, and a driver that failed on an unfamiliar model would stop working
/// the day a manufacturer added one.
pub(crate) fn fold(id: u16, body: &[u16], into: &mut Measurement) {
    let Some(model) = model(id, body) else {
        return;
    };
    match id {
        101..=103 | 111..=113 => inverter(&model, into),
        201..=204 | 211..=214 => meter(&model, into),
        802 => into.soc = soc(&model),
        // The older storage block (`ChaState`). Where a device publishes both
        // and they disagree, the battery model proper is believed.
        124 if into.soc.is_none() => into.soc = soc(&model),
        701 => der(&model, into),
        _ => {}
    }
}

/// A quantity the device implements, scaled and finite: a float model can carry
/// an infinity, which is no quantity of anything.
fn read(model: &Model, quantity: Quantity) -> Option<f64> {
    model
        .quantity(quantity)
        .ok()?
        .as_f64()
        .filter(|v| v.is_finite())
}

/// An energy counter, in watt-hours. Zero is a reading: the export register of
/// a house without a roof holds it for good.
fn counter(model: &Model, quantity: Quantity) -> Option<Energy> {
    read(model, quantity).map(Energy::new)
}

/// A point the device implements, scaled and finite.
fn point(model: &Model, name: &str) -> Option<f64> {
    model.get(name).ok()?.as_f64().filter(|v| v.is_finite())
}

/// Models 101–103 and their floating-point twins 111–113: a photovoltaic inverter.
///
/// Reported in the **load convention** like everything else in this workspace:
/// an inverter produces, so its power is negative.
fn inverter(model: &Model, into: &mut Measurement) {
    into.power = read(model, Quantity::AcPower).map(|w| Power::new(-w));
    into.frequency_hz = read(model, Quantity::Frequency);
    into.temperature_c = point(model, "TmpCab");
    into.energy_out = counter(model, Quantity::AcEnergyExported);
}

/// Models 201–204 and their floating-point twins 211–214: a meter.
fn meter(model: &Model, into: &mut Measurement) {
    into.power = read(model, Quantity::AcPower).map(Power::new);
    into.frequency_hz = read(model, Quantity::Frequency);
    into.energy_in = counter(model, Quantity::AcEnergyImported);
    into.energy_out = counter(model, Quantity::AcEnergyExported);
}

/// Models 802 and 124: the state of charge, in per cent on the wire.
fn soc(model: &Model) -> Option<Soc> {
    Soc::new(read(model, Quantity::StateOfCharge)? / 100.0).ok()
}

/// Model 701 reports active power and throttling as a percentage of maximum
/// active power. At partial throttle the controller can estimate headroom;
/// consumers that need independent availability must exclude that estimate.
fn der(model: &Model, into: &mut Measurement) {
    let Some(w) = read(model, Quantity::AcPower) else {
        return;
    };
    let producing = -w;
    if into.power.is_none() {
        into.power = Some(Power::new(producing));
    }
    if let Some(throttled) = point(model, "ThrotPct") {
        let fraction = throttled / 100.0;
        if fraction < 1.0 {
            into.available_power = Some(Power::new(producing.abs() / (1.0 - fraction)));
            into.estimated_availability = throttled > 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sunspec_kit::PointType;
    use time::OffsetDateTime;

    /// A device image whose points and scale factors all hold a value.
    fn implemented(id: u16) -> Vec<u16> {
        let mut model = Model::blank(id, 0).expect("a defined model");
        let names: Vec<_> = model.points().map(|p| (p.def().name, p.def().ty)).collect();
        for (name, ty) in names {
            if ty == PointType::Sunssf {
                write(&mut model, name, 0);
            }
        }
        model.words()[2..].to_vec()
    }

    /// Put a raw register at a point, as a device's firmware would.
    fn write(model: &mut Model, name: &str, raw: u16) {
        let at = usize::from(model.point(name).expect("a point").address());
        let mut words = model.words().to_vec();
        words[at] = raw;
        *model = Model::new(0, words).expect("the same model");
    }

    fn poke(id: u16, body: &mut [u16], name: &str, raw: &[u16]) {
        let model = Model::blank(id, 0).expect("a defined model");
        let at = usize::from(model.point(name).expect("a point").address()) - 2;
        body[at..at + raw.len()].copy_from_slice(raw);
    }

    fn folded(id: u16, body: &[u16]) -> Measurement {
        let mut m = Measurement::at(OffsetDateTime::UNIX_EPOCH);
        fold(id, body, &mut m);
        m
    }

    /// The registers a limit or a setpoint is written to, as the published
    /// model definitions number them. A wrong one switches something else:
    /// `Conn`, one register before the ceiling, disconnects the inverter.
    #[test]
    fn the_registers_written_are_the_published_ones() {
        for (id, name, register) in [
            (123, "Conn", 2),
            (123, "WMaxLimPct", 3),
            (123, "WMaxLim_Ena", 7),
            (123, "WMaxLimPct_SF", 21),
            (704, "WSetEna", 20),
            (704, "WSetMod", 21),
            (704, "WSet", 22),
            (704, "WSetRvrtTms", 29),
            (704, "WSetRvrtRem", 31),
            (704, "WSet_SF", 53),
        ] {
            assert_eq!(offset(id, name), Some(register), "model {id}, {name}");
        }
    }

    /// Every integer model with a power, over every scale factor that is not one.
    #[test]
    fn a_power_without_a_usable_scale_is_absent_and_the_rest_is_kept() {
        for id in [101, 102, 103, 201, 202, 203, 204, 701] {
            let mut body = implemented(id);
            poke(id, &mut body, "W", &[4998]);
            poke(id, &mut body, "Hz", &[5000]);
            if id == 701 {
                poke(id, &mut body, "Hz", &[0, 5000]);
            }
            assert_eq!(
                folded(id, &body).power.map(|p| p.get().abs()),
                Some(4998.0),
                "{id}"
            );
            for scale in [0x8000, 11, (-11i16).cast_unsigned(), 4998] {
                poke(id, &mut body, "W_SF", &[scale]);
                let m = folded(id, &body);
                assert_eq!(m.power, None, "model {id}, scale {scale:#x}");
                assert_eq!(m.available_power, None, "model {id}, scale {scale:#x}");
                if id != 701 {
                    assert_eq!(m.frequency_hz, Some(5000.0), "model {id}");
                }
            }
        }
    }

    #[test]
    fn an_unimplemented_power_is_absent_at_every_scale() {
        for id in [101, 102, 103, 201, 202, 203, 204, 701] {
            let mut body = implemented(id);
            poke(id, &mut body, "W", &[0x8000]);
            for scale in [0u16, 1, (-2i16).cast_unsigned()] {
                poke(id, &mut body, "W_SF", &[scale]);
                assert_eq!(folded(id, &body).power, None, "model {id}");
            }
        }
    }

    #[test]
    fn the_float_models_are_read_by_the_same_rule() {
        let words = |v: f32| {
            let bits = v.to_bits();
            [(bits >> 16) as u16, (bits & 0xffff) as u16]
        };
        for (id, sign) in [
            (111, -1.0),
            (112, -1.0),
            (113, -1.0),
            (211, 1.0),
            (212, 1.0),
            (213, 1.0),
            (214, 1.0),
        ] {
            let mut body = implemented(id);
            assert_eq!(folded(id, &body).power, None, "a blank {id} knows nothing");
            poke(id, &mut body, "W", &words(4998.5));
            assert_eq!(
                folded(id, &body).power,
                Some(Power::new(sign * 4998.5)),
                "model {id}"
            );
            for nothing in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                poke(id, &mut body, "W", &words(nothing));
                assert_eq!(folded(id, &body).power, None, "model {id}, {nothing}");
            }
        }
    }

    #[test]
    fn a_state_of_charge_without_a_usable_scale_is_absent() {
        for (id, name, scale) in [(802, "SoC", "SoC_SF"), (124, "ChaState", "ChaState_SF")] {
            let mut body = implemented(id);
            poke(id, &mut body, name, &[55]);
            assert_eq!(folded(id, &body).soc, Soc::new(0.55).ok(), "model {id}");
            poke(id, &mut body, scale, &[0x8000]);
            assert_eq!(folded(id, &body).soc, None, "model {id}");
            poke(id, &mut body, scale, &[0]);
            poke(id, &mut body, name, &[0xffff]);
            assert_eq!(folded(id, &body).soc, None, "model {id}");
        }
    }

    #[test]
    fn a_short_answer_keeps_what_arrived() {
        let mut body = implemented(103);
        poke(103, &mut body, "W", &[4998]);
        // Up to and including `W_SF`, which follows `W`.
        let m = folded(103, &body[..14]);
        assert_eq!(m.power, Some(Power::new(-4998.0)));
        assert_eq!((m.frequency_hz, m.energy_out), (None, None));
        assert_eq!(folded(103, &[]).power, None);
    }

    /// A new meter has exported nothing, and a house without a roof never will.
    #[test]
    fn a_counter_at_zero_is_zero_unless_its_scale_is_unusable() {
        let mut body = implemented(203);
        poke(203, &mut body, "TotWhImp", &[0, 1500]);
        poke(203, &mut body, "TotWhExp", &[0, 0]);
        let m = folded(203, &body);
        assert_eq!(m.energy_in, Some(Energy::new(1500.0)));
        assert_eq!(m.energy_out, Some(Energy::ZERO));
        poke(203, &mut body, "TotWh_SF", &[0x8000]);
        let m = folded(203, &body);
        assert_eq!((m.energy_in, m.energy_out), (None, None));
    }

    #[test]
    fn a_limit_scale_is_one_the_specification_allows() {
        for exponent in -10..=10 {
            assert!(LimitScale::new(exponent).is_some());
        }
        for exponent in [i16::MIN, -11, 11, i16::MAX] {
            assert_eq!(LimitScale::new(exponent), None);
        }
    }
}
