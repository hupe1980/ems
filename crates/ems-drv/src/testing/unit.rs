//! SunSpec devices as register images, written from typed values: an
//! inverter, a connection meter and a battery that a simulated household drives
//! and a gateway under test reads and commands.
//!
//! Every offset is the model definition's, asked for by the point's name and
//! never typed here.

use super::storage::Storage;
use super::{BASE, MARKER, MAX_READ, offset, zeroed};
use ems_core::prelude::Power;

/// The identifier that ends a model chain.
const END_OF_CHAIN: u16 = 0xffff;

/// Why a request is refused, as the Modbus exception it becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `0x02`: the registers are not there, or may not be written.
    Address,
    /// `0x03`: the count or a value is out of range.
    Value,
}

/// One Modbus unit: a SunSpec chain and the registers under it.
#[derive(Debug, Clone)]
pub struct Unit {
    words: Vec<u16>,
    storage: Option<Storage>,
    /// Model id → (index of its body, length).
    bodies: Vec<(u16, usize, usize)>,
}

impl Unit {
    /// A chain of the common model followed by `models`, all zeroed.
    fn new(name: &str, models: &[u16]) -> Self {
        let mut words = MARKER.to_vec();
        let mut bodies = Vec::new();
        for id in std::iter::once(&1).chain(models) {
            let body = zeroed(*id);
            words.extend([
                *id,
                u16::try_from(body.len()).expect("a model fits its length"),
            ]);
            bodies.push((*id, words.len(), body.len()));
            words.extend(body);
        }
        words.extend([END_OF_CHAIN, 0]);
        let mut unit = Self {
            words,
            bodies,
            storage: None,
        };
        let common = unit.body_mut(1);
        text(common, "Mn", "hems");
        text(common, "Md", name);
        text(common, "SN", "virtual-house");
        unit
    }

    /// A three-phase inverter with immediate controls and DER telemetry.
    #[must_use]
    pub fn inverter() -> Self {
        let mut unit = Self::new("virtual inverter", &[103, 123, 701]);
        let controls = unit.body_mut(123);
        set(controls, offset(123, "Conn"), 1);
        set(controls, offset(123, "WMaxLimPct"), 100);
        unit
    }

    /// A three-phase meter at the grid connection: model 203.
    #[must_use]
    pub fn meter() -> Self {
        Self::new("virtual meter", &[203])
    }

    /// Set the common-model identity used to rehearse a meter replacement.
    pub fn set_serial_number(&mut self, serial: &str) {
        text(self.body_mut(1), "SN", serial);
    }

    /// A battery with telemetry and bounded watt-mode control.
    #[must_use]
    pub fn battery(rating: Power) -> Self {
        let mut unit = Self::new("virtual battery", &[802, 704, 701]);
        unit.body_mut(701)[usize::from(offset(701, "ThrotPct"))] = u16::MAX;
        unit.storage = Some(Storage::new(rating, unit.body_mut(704)));
        unit
    }

    fn range(&self, id: u16) -> (usize, usize) {
        self.bodies
            .iter()
            .find(|(model, ..)| *model == id)
            .map_or((0, 0), |(_, start, len)| (*start, *len))
    }

    /// The body of model `id`; empty where the unit does not publish it.
    #[must_use]
    pub fn body(&self, id: u16) -> &[u16] {
        let (start, len) = self.range(id);
        &self.words[start..start + len]
    }

    fn body_mut(&mut self, id: u16) -> &mut [u16] {
        let (start, len) = self.range(id);
        &mut self.words[start..start + len]
    }

    fn span(&self, address: u16, count: usize) -> Result<std::ops::Range<usize>, Refusal> {
        let start = usize::from(address.checked_sub(BASE).ok_or(Refusal::Address)?);
        let end = start + count;
        if end > self.words.len() {
            return Err(Refusal::Address);
        }
        Ok(start..end)
    }

    /// Function code 3.
    ///
    /// # Errors
    /// [`Refusal`] for a count no device answers or registers that do not exist.
    pub fn read(&self, address: u16, count: u16) -> Result<Vec<u16>, Refusal> {
        if count == 0 || count > MAX_READ {
            return Err(Refusal::Value);
        }
        Ok(self.words[self.span(address, usize::from(count))?].to_vec())
    }

    /// Apply one write to the unit's supported control points.
    ///
    /// # Errors
    /// [`Refusal`] for anything else — as a real inverter answers.
    pub fn write(&mut self, address: u16, values: &[u16]) -> Result<(), Refusal> {
        let span = self.span(address, values.len())?;
        let (battery, length) = self.range(704);
        if let Some(control) = &mut self.storage {
            if span.start < battery || span.end > battery + length {
                return Err(Refusal::Address);
            }
            return control.write(
                &mut self.words[battery..battery + length],
                span.start - battery,
                values,
            );
        }
        let (start, len) = self.range(123);
        let writable = start..start + usize::from(offset(123, "VArPct_Ena")) + 1;
        if len == 0 || values.is_empty() || span.start < writable.start || span.end > writable.end {
            return Err(Refusal::Address);
        }
        let mut next = self.words.clone();
        next[span].copy_from_slice(values);
        let body = &next[start..];
        if body[usize::from(offset(123, "WMaxLimPct"))] > 100
            || body[usize::from(offset(123, "WMaxLim_Ena"))] > 1
            || body[usize::from(offset(123, "Conn"))] > 1
        {
            return Err(Refusal::Value);
        }
        self.words = next;
        Ok(())
    }

    /// The battery setpoint a gateway has written, in the load convention
    /// (charging positive; model 704's `WSet` counts discharge positive), and
    /// how long until it reverts; `None` while no setpoint is in force.
    #[must_use]
    pub fn battery_target(&self) -> Option<(Power, time::Duration)> {
        let control = self.storage.as_ref()?;
        Some((control.target?, control.remaining))
    }

    /// Let `elapsed` run off the battery setpoint's reversion timer.
    pub fn advance_battery(&mut self, elapsed: time::Duration) {
        let (start, len) = self.range(704);
        if let Some(control) = &mut self.storage {
            control.advance(&mut self.words[start..start + len], elapsed);
        }
    }

    /// The ceiling the box has written, as a fraction of the rating: `None`
    /// while no limit is in force, zero while the inverter is disconnected.
    #[must_use]
    pub fn curtailment(&self) -> Option<f64> {
        let body = self.body(123);
        let at = |register: u16| body.get(usize::from(register)).copied().unwrap_or(0);
        if at(offset(123, "Conn")) == 0 {
            return Some(0.0);
        }
        (at(offset(123, "WMaxLim_Ena")) == 1)
            .then(|| f64::from(at(offset(123, "WMaxLimPct"))) / 100.0)
    }

    /// Actual output (W), delivered energy (Wh) and throttling as a percentage of maximum active power.
    pub fn set_inverter(&mut self, watts: f64, watt_hours: f64, throttle_pct: f64) {
        let body = self.body_mut(103);
        set(body, offset(103, "W"), signed(watts));
        set(body, offset(103, "Hz"), 5_000);
        set(body, offset(103, "Hz_SF"), signed(-2.0));
        wide(body, offset(103, "WH"), watt_hours);
        set(body, offset(103, "TmpCab"), 350);
        set(body, offset(103, "Tmp_SF"), signed(-1.0));
        // `MPPT`.
        set(body, offset(103, "St"), 4);
        let der = self.body_mut(701);
        set(der, offset(701, "W"), signed(watts));
        set(
            der,
            offset(701, "ThrotPct"),
            signed(throttle_pct.clamp(0.0, 100.0)),
        );
    }

    /// What crosses the connection point (W, import positive) and the two
    /// counters (Wh).
    pub fn set_meter(&mut self, watts: f64, imported_wh: f64, exported_wh: f64) {
        let body = self.body_mut(203);
        set(body, offset(203, "W"), signed(watts));
        set(body, offset(203, "Hz"), 5_000);
        set(body, offset(203, "Hz_SF"), signed(-2.0));
        wide(body, offset(203, "TotWhImp"), imported_wh);
        wide(body, offset(203, "TotWhExp"), exported_wh);
    }

    /// The battery's state of charge, 0–1.
    pub fn set_battery(&mut self, soc: f64, draw_w: f64) {
        set(self.body_mut(701), offset(701, "W"), signed(-draw_w));
        let body = self.body_mut(802);
        set(body, offset(802, "SoC"), signed(soc * 10_000.0));
        set(body, offset(802, "SoC_SF"), signed(-2.0));
    }
}

fn set(body: &mut [u16], offset: u16, value: u16) {
    if let Some(word) = body.get_mut(usize::from(offset)) {
        *word = value;
    }
}

/// A 32-bit counter, high word first.
fn wide(body: &mut [u16], offset: u16, value: f64) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the counter's range on the same line"
    )]
    let value = value.clamp(0.0, f64::from(u32::MAX)).round() as u32;
    set(body, offset, (value >> 16) as u16);
    set(body, offset + 1, (value & 0xffff) as u16);
}

/// A signed 16-bit value as the register that carries it.
#[must_use]
pub fn signed(value: f64) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped to an i16 on the same line"
    )]
    let value = value
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX))
        .round() as i16;
    value.cast_unsigned()
}

/// A string point of the common model: sixteen registers of two characters,
/// NUL-padded.
fn text(body: &mut [u16], point: &str, value: &str) {
    let mut bytes = value.bytes().chain(std::iter::repeat(0));
    for i in 0..16 {
        let (high, low) = (bytes.next().unwrap_or(0), bytes.next().unwrap_or(0));
        set(body, offset(1, point) + i, u16::from_be_bytes([high, low]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chain_walks_from_the_marker_to_the_sentinel() {
        let unit = Unit::inverter();
        assert_eq!(unit.read(BASE, 2), Ok(MARKER.to_vec()));
        let mut address = BASE + 2;
        let mut seen = Vec::new();
        loop {
            let header = unit.read(address, 2).expect("a header");
            if header[0] == END_OF_CHAIN {
                break;
            }
            seen.push(header[0]);
            address += 2 + header[1];
        }
        assert_eq!(seen, [1, 103, 123, 701]);
    }

    #[test]
    fn a_limit_is_taken_where_the_model_puts_it_and_nowhere_else() {
        let mut unit = Unit::inverter();
        let controls = BASE + 2 + 2 + 66 + 2 + 50 + 2;
        let limit = controls + offset(123, "WMaxLimPct");
        assert_eq!(unit.curtailment(), None);
        unit.write(limit, &[40, 0, 0, 0, 1]).expect("a limit");
        assert_eq!(unit.curtailment(), Some(0.4));

        assert_eq!(unit.write(limit, &[140]), Err(Refusal::Value));
        assert_eq!(unit.write(BASE + 10, &[1]), Err(Refusal::Address));
        assert_eq!(
            unit.curtailment(),
            Some(0.4),
            "a refused write changes nothing"
        );

        // `Conn` is the register a write three too low lands on.
        unit.write(controls, &[40, 0, 0, 0, 1])
            .expect("it is writable");
        assert_eq!(
            unit.curtailment(),
            Some(0.0),
            "and it disconnects the inverter"
        );
    }

    #[test]
    fn what_the_plant_does_is_on_the_registers() {
        let word = |unit: &Unit, model, point| unit.body(model)[usize::from(offset(model, point))];
        let mut inverter = Unit::inverter();
        inverter.set_inverter(4_321.0, 70_000.0, 50.0);
        assert_eq!(word(&inverter, 103, "W"), 4_321);
        let energy = usize::from(offset(103, "WH"));
        assert_eq!(inverter.body(103)[energy..energy + 2], [1, 4_464]);
        assert_eq!(word(&inverter, 701, "ThrotPct"), 50);

        let mut meter = Unit::meter();
        meter.set_meter(-2_500.0, 1.0, 2.0);
        assert_eq!(word(&meter, 203, "W").cast_signed(), -2_500);

        let mut battery = Unit::battery(Power::new(5_000.0));
        battery.set_battery(0.42, 0.0);
        assert_eq!(word(&battery, 802, "SoC"), 4_200);
        assert_eq!(word(&battery, 802, "SoC_SF").cast_signed(), -2);
    }

    #[test]
    fn a_read_no_device_answers_is_refused() {
        let unit = Unit::meter();
        assert_eq!(unit.read(BASE, 126), Err(Refusal::Value));
        assert_eq!(unit.read(BASE - 1, 2), Err(Refusal::Address));
        assert_eq!(unit.read(BASE + 5_000, 2), Err(Refusal::Address));
    }
}
