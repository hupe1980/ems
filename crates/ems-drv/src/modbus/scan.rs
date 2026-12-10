//! Finding out what is on the other end.
//!
//! A SunSpec device does not publish a catalogue. It publishes a **chain**: the
//! four bytes `SunS` at one of three base addresses, then a run of
//! `(id, length, body…)` blocks ending at a sentinel. Walking it is the only way
//! to learn where model 103 lives on *this* inverter, because the answer differs
//! between manufacturers and between firmware versions of the same one.
//!
//! Two consequences a driver has to respect.
//!
//! *The base address is one of three and must be probed.* 40 000 is the common
//! one, 50 000 and 0 are the others, and a device answers on exactly one. Probing
//! is not a fallback: reading a model header from the wrong base returns whatever
//! that register happens to hold, which decodes as a plausible model id.
//!
//! *One exception ends the walk.* A device that has run out of models answers a
//! read past the end with `0x02`, illegal data address, rather than with a
//! sentinel. Every other refusal (busy, device failure, not permitted) says
//! nothing about what follows, and a chain cut there would hide a model the
//! device has, the one that limits it among them. The walk then starts again.

use super::decode::{LimitScale, offset};
use super::{Kind, Purpose};
use ems_core::prelude::Power;
use std::collections::BTreeMap;

/// The three addresses a SunSpec device may start at.
pub const BASES: [u16; 3] = [40_000, 50_000, 0];

/// `SunS`, as two registers.
pub(crate) const MARKER: [u16; 2] = [0x5375, 0x6e53];

/// The identifier that ends the model chain.
const END_OF_CHAIN: u16 = 0xffff;

/// Where each model lives on one device.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ModelMap {
    /// Model id → (address of the body, length in registers).
    found: BTreeMap<u16, (u16, u16)>,
    /// The device's rated power, from the site's own configuration.
    rating: Option<Power>,
    /// Model 123's `WMaxLimPct_SF`, once the device has stated a usable one.
    curtail_scale: Option<LimitScale>,
    /// Which model the current poll round is on.
    cursor: usize,
    /// What the site reads this device as, where it says.
    role: Option<Kind>,
}

/// The models worth reading every round, in the order a measurement wants them.
///
/// Deliberately short. A poll that read every model a device publishes would
/// spend a control period on nameplate data that changes once a decade, and the
/// guard is waiting.
///
/// A device that publishes a model in both its integer and its floating-point
/// form is read in the integer one only; see [`ModelMap::polled`].
const POLLED: [u16; 18] = [
    103, 102, 101, 113, 112, 111, 203, 201, 202, 204, 213, 211, 212, 214, 802, 124, 701, 704,
];

/// The models of a photovoltaic inverter, integer and floating point.
pub(crate) const INVERTERS: [u16; 6] = [103, 102, 101, 113, 112, 111];

/// The models of a meter, integer and floating point.
pub(crate) const METERS: [u16; 8] = [203, 201, 202, 204, 213, 211, 212, 214];

/// The multiple-MPPT extension: the device has photovoltaic inputs of its own.
pub(crate) const PV_INPUTS: u16 = 160;

impl ModelMap {
    /// Note a model at an address.
    pub(crate) fn insert(&mut self, id: u16, address: u16, len: u16) {
        let _ = self.found.insert(id, (address, len));
    }

    fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    /// Whether the device publishes a model.
    #[must_use]
    pub fn has(&self, id: u16) -> bool {
        self.found.contains_key(&id)
    }

    /// Every model found, as `(id, address, length)`.
    pub fn iter(&self) -> impl Iterator<Item = (u16, u16, u16)> + '_ {
        self.found.iter().map(|(id, (a, l))| (*id, *a, *l))
    }

    /// Whether the device is a battery inverter with no roof behind it.
    ///
    /// Both a battery inverter and a hybrid publish 802 beside an inverter
    /// model. Only the hybrid has photovoltaic inputs, and its alternating
    /// current then carries the roof and the battery in one figure.
    pub(crate) fn is_battery_only(&self) -> bool {
        self.kind() == Kind::Battery && !self.has(PV_INPUTS)
    }

    /// What the device is read as: what the site says, else what it publishes.
    pub(crate) fn role(&self) -> Kind {
        self.role.unwrap_or_else(|| self.kind())
    }

    /// Read the device as `role`, whatever else it publishes.
    pub(crate) fn set_role(&mut self, role: Kind) {
        self.role = Some(role);
    }

    /// Whether a model says something about the asset the device is read as.
    ///
    /// One hybrid inverter publishes its own output, the meter at the grid
    /// connection and the battery under one unit. They are three assets, and
    /// folded into one measurement the last model read would win.
    fn serves_role(&self, id: u16) -> bool {
        match self.role() {
            Kind::Inverter => INVERTERS.contains(&id) || matches!(id, 124 | 701),
            Kind::Meter => METERS.contains(&id),
            Kind::Battery => {
                matches!(id, 802 | 124 | 704)
                    || (self.is_battery_only() && (INVERTERS.contains(&id) || id == 701))
            }
        }
    }

    /// What the device is, from what it publishes.
    #[must_use]
    pub fn kind(&self) -> Kind {
        // Model 124 is the older storage block, and hybrid inverters publish it
        // beside 103 for the battery behind them. Such a device is an inverter
        // that also reports a state of charge; only a device with 124 and no
        // inverter model is a battery.
        if self.has(802) || (self.has(124) && !INVERTERS.iter().any(|id| self.has(*id))) {
            Kind::Battery
        } else if METERS.iter().any(|id| self.has(*id)) {
            Kind::Meter
        } else {
            Kind::Inverter
        }
    }

    /// Whether the device publishes the power and throttle inputs for an
    /// availability estimate. Each reading carries its own provenance.
    #[must_use]
    pub fn reports_available_power(&self) -> bool {
        self.has(701)
    }

    /// The device's rated power, if the site told the driver.
    #[must_use]
    pub fn rating(&self) -> Option<Power> {
        self.rating
    }

    /// Tell the driver what the device is rated at.
    pub(crate) fn set_rating(&mut self, rating: Power) {
        self.rating = Some(rating);
    }

    /// Whether a round reads a model: the device has it, it belongs to the
    /// asset, and it is not the floating-point twin (id + 10) of an integer
    /// model the round reads anyway.
    fn polled(&self, id: u16) -> bool {
        let twin = matches!(id, 111..=113 | 211..=214) && self.has(id - 10);
        self.has(id) && !twin && self.serves_role(id)
    }

    /// The next model to read this round.
    #[must_use]
    pub fn next_poll(&self) -> Option<(u16, u16, u16)> {
        POLLED
            .iter()
            .skip(self.cursor)
            .filter(|id| self.polled(**id))
            .find_map(|id| self.found.get(id).map(|(a, l)| (*id, *a, *l)))
    }

    /// Move past the model just read.
    pub(crate) fn advance_poll(&mut self) {
        // Step to just after whichever entry `next_poll` would have returned, so
        // a device that publishes only 203 does not re-read it for ever.
        let from = self.cursor;
        for (i, id) in POLLED.iter().enumerate().skip(from) {
            if self.polled(*id) {
                self.cursor = i + 1;
                return;
            }
        }
        self.cursor = POLLED.len();
    }

    /// Start the next round.
    pub(crate) fn rewind(&mut self) {
        self.cursor = 0;
    }

    /// `WMaxLimPct_SF`, if it has been read this session.
    #[must_use]
    pub fn curtail_scale(&self) -> Option<i16> {
        self.curtail_scale.map(LimitScale::exponent)
    }

    /// What one count of `WMaxLimPct` is worth, in per cent.
    pub(crate) fn curtail_unit(&self) -> Option<f64> {
        self.curtail_scale.map(LimitScale::unit)
    }

    /// Note the device's `WMaxLimPct_SF`.
    ///
    /// `false` where the register holds no scale factor, and then none is kept:
    /// a limit cannot be written on a guessed one.
    pub(crate) fn set_curtail_scale(&mut self, exponent: i16) -> bool {
        self.curtail_scale = LimitScale::new(exponent);
        self.curtail_scale.is_some()
    }

    /// Discard all device-derived state while keeping the configured rating and role.
    pub(crate) fn restart(&mut self) {
        self.found.clear();
        self.curtail_scale = None;
        self.rewind();
    }

    /// Where model 123 keeps `WMaxLimPct_SF`, from the model's definition.
    #[must_use]
    pub fn curtail_scale_address(&self) -> Option<u16> {
        let (body, len) = *self.found.get(&123)?;
        let offset = offset(123, "WMaxLimPct_SF")?;
        if offset >= len {
            return None;
        }
        body.checked_add(offset)
    }

    /// The registers that express a production ceiling, if the device can take one.
    ///
    /// Model 123's `WMaxLimPct` is a **percentage of the rating**, so a device
    /// that has not published a rating cannot be curtailed in watts and says so
    /// rather than being sent a percentage computed from a guess.
    /// `None` too until the device's scale factor is known.
    #[must_use]
    pub fn curtailment_write(&self, ceiling: Power) -> Option<super::CurtailWrite> {
        let (body, len) = *self.found.get(&123)?;
        if offset(123, "WMaxLim_Ena")? >= len {
            return None;
        }
        let raw = super::curtail_register(ceiling, self.rating()?, self.curtail_scale?.exponent())?;
        // `WMaxLimPct` is the **fourth** point of the model, after the three
        // `Conn` registers, and `WMaxLim_Ena` the fourth after it — the offset
        // is the model definition's, not a number typed here. The same five
        // values written at the body's first register set `Conn` to zero, which
        // disconnects the inverter. Writing the value without enabling it is
        // the classic way to curtail nothing at all and believe otherwise, so
        // both go in one write.
        let address = body.checked_add(offset(123, "WMaxLimPct")?)?;
        Some(super::CurtailWrite {
            address,
            values: vec![raw, 0, 0, 0, 1],
        })
    }
}

/// The walk that finds the models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    state: State,
    /// The walk went back to its start, so the next read is due after a pause.
    begun_again: bool,
    /// Where the last walks were refused, and how many in a row.
    refused_at: Option<(u16, u8)>,
}

/// Illegal data address: the one refusal that says "nothing here".
pub(crate) const ILLEGAL_DATA_ADDRESS: u8 = 0x02;

/// Acknowledge and server device busy: "ask again", however often it is said.
pub(crate) const ASK_AGAIN: [u8; 2] = [0x05, 0x06];

/// How many walks in a row are refused at one address before that is its end.
///
/// The specification's answer past the end is 0x02, and devices and gateways
/// answer 0x01, 0x03, 0x04 or 0x0B there. A fault passes; the end of a chain is
/// in the same place every time.
const REFUSALS_THAT_END_A_CHAIN: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Probing base address `BASES[i]` for the marker.
    Probing(usize),
    /// Reading the header of the model at `address`, `seen` models in.
    Walking {
        /// Where the next header should be.
        address: u16,
        /// How many headers this walk has already taken, so a device cannot
        /// drive it for ever. See [`MAX_MODELS`].
        seen: u16,
    },
    /// The chain has been walked.
    Done,
}

/// The most models one walk will follow before giving up on the chain.
///
/// Every step is driven by two registers the **device** chose — an identifier
/// and a length — and the next header is `address + 2 + length`, so the device
/// decides how long the walk is. A length of zero advances it two registers a
/// step and never reaches the sentinel; a length that overflows the address
/// space pins it at the top. Neither is dangerous (a driver that never finishes
/// discovery reports no models, and the guard falls back to a nameplate) and
/// both are a box that reads one device for ever and never manages it. The same
/// reasoning as `super::decode::scaled`: bound what hardware nobody here
/// controls can ask for (D128).
///
/// Sixty-four is far above anything real; the largest device this workspace has
/// met publishes eleven. Stopping needs no log line to be visible — a truncated
/// walk declares fewer [`crate::DriverCapabilities`], and `/v1/status` already
/// names an asset whose driver cannot say what it could produce.
const MAX_MODELS: u16 = 64;

impl Default for Discovery {
    fn default() -> Self {
        Self::new()
    }
}

impl Discovery {
    /// A walk that has not started.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: State::Probing(0),
            begun_again: false,
            refused_at: None,
        }
    }

    /// Begin again — a device that went quiet may come back as something else.
    pub fn restart(&mut self) {
        *self = Self::new();
    }

    /// Whether the walk gave up and went back to its start since this was last
    /// asked. The driver then waits a poll interval: a device that is busy is
    /// not helped by being asked again at once.
    pub(crate) fn take_begun_again(&mut self) -> bool {
        core::mem::take(&mut self.begun_again)
    }

    /// The next read the walk wants, if it is not finished.
    #[must_use]
    pub(crate) fn next_step(&self, _models: &ModelMap) -> Option<(u16, u16, Purpose)> {
        match self.state {
            State::Probing(i) => {
                let base = *BASES.get(i)?;
                Some((base, 2, Purpose::Marker(base)))
            }
            // A header is two registers: the model id and its length.
            State::Walking { address, .. } => Some((address, 2, Purpose::Header(address))),
            State::Done => None,
        }
    }

    /// The device answered the marker probe.
    pub(crate) fn saw_marker(&mut self, base: u16, regs: &[u16], _models: &mut ModelMap) {
        if regs.len() >= 2 && regs[0] == MARKER[0] && regs[1] == MARKER[1] {
            // The chain starts immediately after the marker.
            self.state = State::Walking {
                address: base + 2,
                seen: 0,
            };
        } else {
            self.try_next_base(base);
        }
    }

    /// The device answered a model header.
    pub(crate) fn saw_header(&mut self, address: u16, regs: &[u16], models: &mut ModelMap) {
        let seen = match self.state {
            State::Walking { seen, .. } => seen,
            _ => 0,
        };
        let (Some(&id), Some(&len)) = (regs.first(), regs.get(1)) else {
            self.state = State::Done;
            return;
        };
        // Three ways a chain ends, and only the first is the tidy one.
        //
        // The **sentinel** is what a well-behaved device sends. A **zero-length**
        // header is not a model: the body is what a model is, and a header
        // claiming none of it advances the walk by two registers for ever. And a
        // chain that would run off the end of the address space, or that has
        // already produced more models than any real device publishes, is a
        // device answering something other than the question — see
        // [`MAX_MODELS`].
        let next = address.checked_add(2).and_then(|a| a.checked_add(len));
        let (Some(next), false, true) = (next, id == END_OF_CHAIN, len > 0) else {
            self.state = State::Done;
            return;
        };
        if seen >= MAX_MODELS {
            self.state = State::Done;
            return;
        }
        // The body sits after the two-register header, and the next header
        // after the body.
        models.insert(id, address + 2, len);
        self.state = State::Walking {
            address: next,
            seen: seen + 1,
        };
    }

    /// The device refused a read.
    ///
    /// While probing, that is "not this base". While walking, it is the end of
    /// the chain where the device says there is no such address, or refuses the
    /// same one walk after walk. Anything else is a reason to start over.
    pub(crate) fn refused(&mut self, purpose: Purpose, code: u8, models: &mut ModelMap) {
        match purpose {
            Purpose::Marker(base) => self.try_next_base(base),
            _ if code == ILLEGAL_DATA_ADDRESS => self.state = State::Done,
            Purpose::Header(address) if self.ends_here(address, code, models) => {
                self.state = State::Done;
            }
            _ => {
                models.restart();
                self.state = State::Probing(0);
                self.begun_again = true;
            }
        }
    }

    fn ends_here(&mut self, address: u16, code: u8, models: &ModelMap) -> bool {
        if ASK_AGAIN.contains(&code) {
            return false;
        }
        let before = match self.refused_at {
            Some((at, times)) if at == address => times,
            _ => 0,
        };
        self.refused_at = Some((address, before.saturating_add(1)));
        before + 1 >= REFUSALS_THAT_END_A_CHAIN && !models.is_empty()
    }

    fn try_next_base(&mut self, base: u16) {
        let next = BASES.iter().position(|b| *b == base).map_or(0, |i| i + 1);
        self.state = if next < BASES.len() {
            State::Probing(next)
        } else {
            // Nothing answered on any base. Starting again is the only useful
            // behaviour: the device may be booting.
            self.begun_again = true;
            State::Probing(0)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walk a chain whose headers come from `answer`, and say how many reads it
    /// took to finish. `None` means it did not.
    fn walk(mut answer: impl FnMut(u16) -> [u16; 2]) -> Option<(usize, ModelMap)> {
        let mut discovery = Discovery::new();
        let mut models = ModelMap::default();
        for step in 0..10_000 {
            let Some((address, _, purpose)) = discovery.next_step(&models) else {
                return Some((step, models));
            };
            match purpose {
                Purpose::Marker(base) => discovery.saw_marker(base, &MARKER, &mut models),
                _ => discovery.saw_header(address, &answer(address), &mut models),
            }
        }
        None
    }

    #[test]
    fn an_ordinary_chain_is_walked_to_its_sentinel() {
        // Two models and the end marker, at the lengths a real inverter
        // publishes.
        let models = walk(|address| match address {
            40_002 => [1, 66],
            40_070 => [103, 50],
            _ => [END_OF_CHAIN, 0],
        });
        let (_, found) = models.expect("it ends");
        assert!(found.has(1) && found.has(103));
    }

    #[test]
    fn a_device_that_answers_a_length_of_zero_does_not_walk_for_ever() {
        // The failure this bound exists for. Every step of the walk is driven by
        // two registers the *device* chose, and a header claiming a body of no
        // registers advances the address by two and never reaches the sentinel:
        // a box that reads one device for ever and never manages it, with
        // nothing saying why. A model is its body, so a header with none of one
        // ends the chain.
        let (steps, found) = walk(|_| [1, 0]).expect("it stops");
        assert!(steps < 8, "it stopped immediately, not after {steps} reads");
        assert!(!found.has(1), "and a body-less header is not a model");
    }

    #[test]
    fn a_device_that_never_sends_the_sentinel_stops_at_the_bound() {
        // The other shape: every header is plausible and the chain simply never
        // ends. Sixty-four models is far more than any real device publishes.
        let (steps, _) = walk(|_| [1, 4]).expect("it stops");
        assert!(
            steps <= usize::from(MAX_MODELS) + 4,
            "it followed {steps} headers"
        );
    }

    #[test]
    fn a_chain_that_would_run_off_the_end_of_the_address_space_stops() {
        // `40_000 + 2` and a length that overflows `u16`. Saturating here would
        // pin the address at the top and re-read it for ever.
        let (steps, _) = walk(|_| [1, u16::MAX - 40_000]).expect("it stops");
        assert!(steps < 8, "it stopped after {steps} reads");
    }
}
