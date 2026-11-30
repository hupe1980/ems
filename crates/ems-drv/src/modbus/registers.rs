//! Modbus driver for a vendor-specified register map.
//!
//! A [`Point`] declares the register space (holding or input), address,
//! word width and order, scale and destination measurement field. Use the
//! manufacturer’s map for the exact model. The same numerical address can
//! identify different values in the two register spaces.
//!
//! Maps are read-only by default. A separate [`Write`] declaration can
//! drive a thermal-mode register, using explicit 16-bit raw values for
//! heating and cooling. Measurement scales never apply to those values.

use ems_core::prelude::{AssetId, Measurement, Power, Soc};
use ems_core::setpoint::Command;
use time::OffsetDateTime;

use super::Cadence;
use super::frame::{self, Request, RequestBody, Response, ResponseBody, Space};
use crate::event::{CommandOutcome, VehiclePresence};
use crate::{Driver, DriverCapabilities, DriverError, DriverEvent, LinkState};

/// How wide a value is, and in which order its registers arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Word {
    /// One register, unsigned.
    #[default]
    U16,
    /// One register, two's complement.
    S16,
    /// Two registers, unsigned, most significant first.
    U32,
    /// Two registers, two's complement, most significant first.
    S32,
    /// Two registers, unsigned, **least** significant first.
    ///
    /// The word-swapped order a good many gateways and inverters use. It is a
    /// separate variant rather than a flag because it is the single most common
    /// way a register map is read wrongly and still looks plausible.
    U32Swapped,
    /// The same, two's complement.
    S32Swapped,
}

impl Word {
    /// How many registers it occupies.
    #[must_use]
    pub const fn registers(self) -> u16 {
        match self {
            Self::U16 | Self::S16 => 1,
            _ => 2,
        }
    }

    /// The raw value in `words`, or `None` where there are not enough of them.
    #[must_use]
    pub fn read(self, words: &[u16]) -> Option<f64> {
        let (&first, rest) = words.split_first()?;
        // `cast_signed` rather than `as`: the wrap is the point — a register
        // holding `0xFFFF` *is* −1 where the vendor declared it signed — and
        // saying so explicitly is what tells it apart from an `as` somebody
        // wrote without thinking about the top bit.
        let wide = |high: u16, low: u16| (u32::from(high) << 16) | u32::from(low);
        Some(match self {
            Self::U16 => f64::from(first),
            Self::S16 => f64::from(first.cast_signed()),
            Self::U32 => f64::from(wide(first, *rest.first()?)),
            Self::S32 => f64::from(wide(first, *rest.first()?).cast_signed()),
            Self::U32Swapped => f64::from(wide(*rest.first()?, first)),
            Self::S32Swapped => f64::from(wide(*rest.first()?, first).cast_signed()),
        })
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
    /// negative scale, which is the whole of what the scale is for.
    Power,
    /// A temperature in degrees Celsius.
    ///
    /// For a heat pump this is the **indoor** temperature: the one state the
    /// planner's thermal model is integrated from, and the reason this driver
    /// exists.
    TemperatureC,
    /// A state of charge, as a fraction — so a register in per cent has a scale
    /// of `0.01`.
    Soc,
    /// Cumulative imported energy in Wh.
    EnergyIn,
    /// Cable presence, 0 disconnected or 1 connected.
    VehicleConnected,
    /// Vehicle-reported usable capacity in Wh.
    VehicleCapacityWh,
}

/// One value in a vendor's map.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Point {
    /// Which register space it lives in.
    #[cfg_attr(feature = "serde", serde(default))]
    pub space: Space,
    /// The first register.
    pub register: u16,
    /// How wide it is, and in which word order.
    #[cfg_attr(feature = "serde", serde(default))]
    pub word: Word,
    /// What to multiply the raw value by to reach the field's own unit.
    #[cfg_attr(feature = "serde", serde(default = "one"))]
    pub scale: f64,
    /// Which field of a measurement it becomes.
    pub field: Field,
}

fn one() -> f64 {
    1.0
}

/// A register a declared command may write, and the only values it may take.
///
/// Always one holding register, sixteen bits wide, and always one of an
/// enumerated set — see the module note for why both restrictions are what make
/// writing from a hand-typed file safe.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Write {
    /// The holding register to write.
    pub register: u16,
    /// Which command it serves, and the raw values it may take.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub kind: WriteKind,
}

/// What a writable register means, and its whole value set.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "command"))]
pub enum WriteKind {
    /// Which way a reversible thermal device runs.
    ///
    /// The one command no protocol in this workspace can carry, and the reason
    /// this driver writes at all.
    ThermalMode {
        /// Written for [`ems_core::prelude::ThermalMode::Heat`].
        heat: u16,
        /// Written for [`ems_core::prelude::ThermalMode::Cool`].
        cool: u16,
    },
    /// On or off.
    OnOff {
        /// Written to switch the device on.
        on: u16,
        /// Written to switch it off.
        off: u16,
    },
    /// Whole amperes per conductor, rounded down to respect a ceiling.
    ChargingAmps,
    /// A vendor's named modes, in the order the rest of the box numbers them.
    ///
    /// `modes[n - 1]` is written for `Command::OperationMode(n)`, so an SG Ready
    /// unit declares the raw value for each supported state.
    OperationMode {
        /// The raw value per state, state 1 first.
        modes: Vec<u16>,
    },
}

impl WriteKind {
    /// The raw value `command` asks this register to take, where it asks at all.
    fn value_for(&self, command: &Command) -> Option<u16> {
        match (self, command) {
            (Self::ChargingAmps, Command::ChargingCurrent(current))
                if (0.0..=f64::from(u16::MAX)).contains(&current.get()) =>
            {
                // The checked range fits an unsigned register.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let amps = current.get().floor() as u16;
                Some(amps)
            }
            (Self::ThermalMode { heat, cool }, Command::ThermalMode(mode)) => Some(match mode {
                ems_core::prelude::ThermalMode::Heat => *heat,
                ems_core::prelude::ThermalMode::Cool => *cool,
            }),
            (Self::OnOff { on, off }, Command::OnOff(wanted)) => {
                Some(if *wanted { *on } else { *off })
            }
            (Self::OperationMode { modes }, Command::OperationMode(state)) => {
                modes.get(usize::from(state.checked_sub(1)?)).copied()
            }
            _ => None,
        }
    }
}

/// A device read through a declared register map.
#[derive(Debug)]
pub struct Registers {
    asset: AssetId,
    unit: u8,
    cadence: Cadence,
    points: Vec<Point>,
    writes: Vec<Write>,
    link: LinkState,
    inbox: Vec<u8>,
    outbox: Vec<Request>,
    /// Which point each outstanding transaction is for.
    pending: Option<(u16, usize, OffsetDateTime)>,
    /// Transactions of writes still waiting for their answer.
    ///
    /// Kept so that a device **refusing** a write is reported rather than
    /// swallowed: a response whose transaction matches no outstanding read would
    /// otherwise be dropped on the floor, and everything above would go on
    /// believing a compressor had been turned round.
    written: Vec<(u16, u16)>,
    /// The next point to read this round.
    next: usize,
    next_transaction: u16,
    /// The measurement being assembled from this round's points.
    partial: Option<Measurement>,
    connected: Option<bool>,
    vehicle_capacity_wh: Option<f64>,
    events: Vec<DriverEvent>,
    due: Option<OffsetDateTime>,
}

impl Registers {
    /// A device on `unit` behind a Modbus TCP gateway, read as `points`.
    ///
    /// # Errors
    /// [`DriverError::Unsupported`] where `points` is empty — a driver with no
    /// points would connect, poll nothing and report a device that is perfectly
    /// reachable and says nothing, which is the one failure this workspace keeps
    /// finding in itself.
    pub fn new(
        asset: AssetId,
        unit: u8,
        cadence: Cadence,
        points: Vec<Point>,
    ) -> Result<Self, DriverError> {
        if points.is_empty() {
            return Err(DriverError::Unsupported(format!(
                "the register map for `{asset}` names no points, so this driver \
                 would poll nothing and report a device that says nothing"
            )));
        }
        Ok(Self {
            asset,
            unit,
            cadence,
            points,
            writes: Vec::new(),
            written: Vec::new(),
            link: LinkState::Down,
            inbox: Vec::new(),
            outbox: Vec::new(),
            pending: None,
            next: 0,
            next_transaction: 1,
            partial: None,
            connected: None,
            vehicle_capacity_wh: None,
            events: Vec::new(),
            due: None,
        })
    }

    /// The same device, with the registers a command may write.
    ///
    /// Declared separately from the read points on purpose: see the module note.
    #[must_use]
    pub fn writing(mut self, writes: Vec<Write>) -> Self {
        self.writes = writes;
        self
    }

    fn transaction(&mut self) -> u16 {
        let t = self.next_transaction;
        self.next_transaction = self.next_transaction.wrapping_add(1).max(1);
        t
    }

    /// Ask for the point at `index`.
    ///
    /// One point per request rather than one read spanning several. Coalescing
    /// is the obvious optimisation and it is wrong here: a vendor map is sparse
    /// and its gaps are not always readable — a device answers a read that
    /// crosses an unimplemented register with an exception, and the reply
    /// carries no way to say which register was the problem, so one bad number
    /// in the file would silently cost every point that shares its block.
    fn ask(&mut self, index: usize, now: OffsetDateTime) {
        let Some(point) = self.points.get(index).copied() else {
            return;
        };
        let transaction = self.transaction();
        self.outbox.push(Request {
            transaction,
            unit: self.unit,
            body: RequestBody::Read {
                space: point.space,
                address: point.register,
                count: point.word.registers(),
            },
        });
        self.pending = Some((transaction, index, now));
    }

    /// Start a fresh round.
    fn poll(&mut self, now: OffsetDateTime) {
        self.next = 0;
        self.partial = Some(Measurement::at(now));
        self.connected = None;
        self.vehicle_capacity_wh = None;
        self.ask(0, now);
    }

    /// Fold one answer in and ask for the next point, or publish the round.
    fn absorb(&mut self, response: &Response, now: OffsetDateTime) {
        // A write's answer first, because it is the one that arrives with no
        // read outstanding and would otherwise fall through every branch below.
        if response.unit != self.unit {
            return;
        }
        if let Some(i) = self
            .written
            .iter()
            .position(|(t, _)| *t == response.transaction)
        {
            let (_, register) = self.written.remove(i);
            let (accepted, detail) = match &response.body {
                ResponseBody::WriteAccepted { address, count: 1 } if *address == register => {
                    (true, None)
                }
                ResponseBody::WriteAccepted { .. } => (
                    false,
                    Some("unexpected register write acknowledgement".into()),
                ),
                ResponseBody::Exception { function, code } => (
                    false,
                    Some(format!(
                        "the device answered function {function:#04x} with exception {code:#04x}"
                    )),
                ),
                ResponseBody::Registers(_) => (false, Some("a read answered a write".to_owned())),
            };
            self.events.push(DriverEvent::Command(CommandOutcome {
                accepted,
                confirmed: None,
                at: now,
                detail,
            }));
            return;
        }
        let Some((transaction, index, _)) = self.pending else {
            return;
        };
        if response.transaction != transaction {
            return;
        }
        self.pending = None;
        if let ResponseBody::Registers(words) = &response.body {
            // A point the device refuses is left absent rather than defaulted:
            // every field is an `Option` precisely so a driver can say "this one
            // did not arrive" instead of saying nought.
            if let (Some(point), Some(into)) = (self.points.get(index), self.partial.as_mut())
                && let Some(raw) = point.word.read(words)
            {
                let value = raw * point.scale;
                match point.field {
                    Field::VehicleConnected => {
                        self.connected = match value {
                            0.0 => Some(false),
                            1.0 => Some(true),
                            _ => None,
                        };
                    }
                    Field::VehicleCapacityWh => {
                        self.vehicle_capacity_wh =
                            (value.is_finite() && value > 0.0).then_some(value);
                    }
                    Field::EnergyIn => {
                        into.energy_in = (value.is_finite() && value >= 0.0)
                            .then(|| ems_core::prelude::Energy::new(value));
                    }
                    Field::Power => into.power = Some(Power::new(value)),
                    Field::TemperatureC => into.temperature_c = Some(value),
                    Field::Soc => into.soc = Soc::new(value).ok(),
                }
            }
        }
        let next = index + 1;
        if next < self.points.len() {
            self.next = next;
            self.ask(next, now);
        } else if let Some(measurement) = self.partial.take() {
            if let Some(connected) = self.connected {
                self.events.push(DriverEvent::Vehicle(VehiclePresence {
                    connected,
                    soc: measurement.soc.filter(|_| connected).map(Soc::fraction),
                    capacity_wh: self.vehicle_capacity_wh.filter(|_| connected),
                    at: measurement.at,
                }));
            }
            self.events.push(DriverEvent::Measured(measurement));
            self.due = Some(now + self.cadence.poll);
        }
    }
}

impl Driver for Registers {
    fn asset(&self) -> &AssetId {
        &self.asset
    }

    fn capabilities(&self) -> DriverCapabilities {
        // Derived from what was declared rather than asserted, so the
        // registry's start-up refusal has something true to check against.
        let mut caps = DriverCapabilities::meter();
        caps.accepts_commands = !self.writes.is_empty();
        caps.sets_thermal_mode = self
            .writes
            .iter()
            .any(|w| matches!(w.kind, WriteKind::ThermalMode { .. }));
        caps
    }

    fn on_bytes(&mut self, bytes: &[u8], now: OffsetDateTime) -> Result<(), DriverError> {
        self.inbox.extend_from_slice(bytes);
        loop {
            match frame::decode(&self.inbox) {
                Ok(Some((response, consumed))) => {
                    self.inbox.drain(..consumed);
                    self.absorb(&response, now);
                }
                Ok(None) => return Ok(()),
                Err(error) => {
                    // The stream is no longer trustworthy: a frame boundary that
                    // has been lost cannot be recovered by reading further, and
                    // every byte after it would be decoded against the wrong
                    // offset.
                    self.inbox.clear();
                    self.pending = None;
                    self.partial = None;
                    return Err(DriverError::Malformed(error.to_string()));
                }
            }
        }
    }

    fn on_link(&mut self, state: LinkState, now: OffsetDateTime) {
        self.inbox.clear();
        self.outbox.clear();
        // A write whose answer was on the socket that dropped was never
        // confirmed, and a transaction identifier means nothing across a new
        // one — matching a stale one against a fresh reply is how a driver
        // reports a write that never happened.
        self.written.clear();
        self.pending = None;
        self.partial = None;
        if self.link != state {
            self.link = state;
            self.events.push(DriverEvent::Link(state));
        }
        if state == LinkState::Up {
            self.poll(now);
        } else {
            self.due = None;
        }
    }

    fn on_timeout(&mut self, now: OffsetDateTime) {
        // A request that was never answered. The round is abandoned rather than
        // published half-filled: a measurement carrying the two points that did
        // arrive and not the third reads downstream as a device that has stopped
        // reporting the third, which is a different fault from a slow one.
        // See `stepped_back`: a step back must not leave a request that never
        // expires or a poll that is an hour away.
        if self
            .due
            .is_some_and(|due| super::stepped_back(due, now, self.cadence.poll))
        {
            self.due = Some(now);
        }
        if let Some((_, _, sent)) = self.pending
            && (now - sent >= self.cadence.timeout || sent > now)
        {
            self.pending = None;
            self.partial = None;
            if self.link == LinkState::Up {
                self.link = LinkState::Stale;
                self.events.push(DriverEvent::Link(LinkState::Stale));
            }
            self.due = Some(now + self.cadence.poll);
        }
        if self.pending.is_none() && self.due.is_some_and(|due| now >= due) && self.link.is_usable()
        {
            self.poll(now);
        }
    }

    fn command(&mut self, command: &Command, _: OffsetDateTime) -> Result<(), DriverError> {
        let Some((register, value)) = self
            .writes
            .iter()
            .find_map(|w| w.kind.value_for(command).map(|v| (w.register, v)))
        else {
            // Refused rather than dropped. A driver that silently ignores a
            // command it cannot carry out is the failure this workspace keeps
            // finding in itself: everything above goes on believing the device
            // was told.
            return Err(DriverError::Unsupported(format!(
                "`{}`'s register map declares no register for {command}",
                self.asset
            )));
        };
        let transaction = self.transaction();
        self.written.push((transaction, register));
        self.outbox.push(Request {
            transaction,
            unit: self.unit,
            body: RequestBody::Write {
                address: register,
                values: vec![value],
            },
        });
        Ok(())
    }

    fn poll_event(&mut self) -> Option<DriverEvent> {
        if self.events.is_empty() {
            None
        } else {
            Some(self.events.remove(0))
        }
    }

    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        if self.outbox.is_empty() {
            None
        } else {
            Some(self.outbox.remove(0).encode())
        }
    }

    fn poll_deadline(&self) -> Option<OffsetDateTime> {
        match self.pending {
            Some((_, _, sent)) => Some(sent + self.cadence.timeout),
            None => self.due,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ems_core::prelude::ThermalMode;
    use time::macros::datetime;

    const START: OffsetDateTime = datetime!(2026-01-15 08:00:00 UTC);

    fn at(seconds: i64) -> OffsetDateTime {
        START + time::Duration::seconds(seconds)
    }

    fn asset() -> AssetId {
        AssetId::new("waermepumpe").expect("a valid identifier")
    }

    /// A Stiebel-ish map: the room temperature in tenths of a kelvin, and the
    /// compressor's draw as a 32-bit watt figure.
    fn points() -> Vec<Point> {
        vec![
            Point {
                space: Space::Input,
                register: 507,
                word: Word::S16,
                scale: 0.1,
                field: Field::TemperatureC,
            },
            Point {
                space: Space::Holding,
                register: 2_240,
                word: Word::U32,
                scale: 1.0,
                field: Field::Power,
            },
        ]
    }

    fn driver() -> Registers {
        Registers::new(asset(), 1, Cadence::default(), points()).expect("two points is a map")
    }

    /// The answer a device gives to whatever was last asked.
    fn answer(driver: &mut Registers, words: &[u16]) -> Vec<u8> {
        let request = driver.poll_transmit().expect("a request went out");
        // The transaction identifier is the first two bytes of the request, and
        // echoing it is what makes the answer *this* answer.
        let transaction = u16::from_be_bytes([request[0], request[1]]);
        let function = request[7];
        let mut pdu = vec![
            function,
            u8::try_from(words.len() * 2).expect("a short read"),
        ];
        for w in words {
            pdu.extend_from_slice(&w.to_be_bytes());
        }
        let mut out = Vec::new();
        out.extend_from_slice(&transaction.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(pdu.len() + 1).expect("short").to_be_bytes());
        out.push(1);
        out.extend_from_slice(&pdu);
        out
    }

    fn measurements(driver: &mut Registers) -> Vec<Measurement> {
        let mut out = Vec::new();
        while let Some(event) = driver.poll_event() {
            if let DriverEvent::Measured(m) = event {
                out.push(m);
            }
        }
        out
    }

    #[test]
    fn a_declared_map_becomes_the_measurement_the_rest_of_the_box_already_reads() {
        // The whole point, and the one measurement the planner's thermal model
        // is gated on: a heat pump has been reporting the room temperature in a
        // register the entire time, and nothing in this workspace could read it.
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        let reply = answer(&mut d, &[213]);
        d.on_bytes(&reply, at(0)).expect("a well-formed frame");
        assert!(
            measurements(&mut d).is_empty(),
            "one point of two is not a round"
        );
        let reply = answer(&mut d, &[0, 1_800]);
        d.on_bytes(&reply, at(0)).expect("a well-formed frame");

        let m = measurements(&mut d).pop().expect("the round completed");
        assert_eq!(m.temperature_c, Some(21.3), "tenths of a kelvin, scaled");
        assert_eq!(m.power, Some(Power::from_kw(1.8)));
    }

    #[test]
    fn a_clock_that_steps_back_neither_stalls_a_request_nor_the_next_poll() {
        // A request goes out at 12:00:00 and the clock is then corrected an hour
        // back. Before, `now − sent` was negative for an hour: the request never
        // expired and the link stayed Up while the device said nothing.
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        assert!(d.poll_transmit().is_some(), "the first read went out");
        d.on_timeout(at(-3600));
        assert!(
            std::iter::from_fn(|| d.poll_event())
                .any(|e| matches!(e, DriverEvent::Link(LinkState::Stale))),
            "the unanswered request expired at the step"
        );
        // …and the next poll is one interval from the corrected clock, not an
        // hour and one interval.
        let deadline = d.poll_deadline().expect("a deadline");
        assert!(
            deadline <= at(-3600) + Cadence::default().poll,
            "{deadline}"
        );
    }

    #[test]
    fn each_point_is_read_from_the_space_it_was_declared_in() {
        // Holding and input registers are separately addressed, so a device that
        // implements both keeps different values at the same number in each.
        // Reading the wrong space returns a plausible number from somewhere else
        // in the map, which is worse than an error.
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        let first = d.poll_transmit().expect("a request");
        assert_eq!(first[7], frame::function::READ_INPUT, "the temperature");
        assert_eq!(u16::from_be_bytes([first[8], first[9]]), 507);

        let reply = answer_to(&first, &[213]);
        d.on_bytes(&reply, at(0)).expect("a frame");
        let second = d.poll_transmit().expect("the next request");
        assert_eq!(second[7], frame::function::READ_HOLDING, "the power");
        assert_eq!(u16::from_be_bytes([second[8], second[9]]), 2_240);
    }

    /// The same as `answer`, for a request already taken off the driver.
    fn answer_to(request: &[u8], words: &[u16]) -> Vec<u8> {
        let transaction = u16::from_be_bytes([request[0], request[1]]);
        let mut pdu = vec![request[7], u8::try_from(words.len() * 2).expect("short")];
        for w in words {
            pdu.extend_from_slice(&w.to_be_bytes());
        }
        let mut out = Vec::new();
        out.extend_from_slice(&transaction.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(pdu.len() + 1).expect("short").to_be_bytes());
        out.push(1);
        out.extend_from_slice(&pdu);
        out
    }

    #[test]
    fn the_word_order_of_a_thirty_two_bit_value_is_declared_and_not_assumed() {
        // The single most common way a register map is read wrongly and still
        // looks plausible. 1,8 kW read the other way round is 117 964 800 W —
        // which a guard would treat as a household drawing a hundred megawatts,
        // and which no bounds check would call impossible in the way a negative
        // temperature is impossible.
        assert_eq!(Word::U32.read(&[0, 1_800]), Some(1_800.0));
        assert_eq!(Word::U32Swapped.read(&[1_800, 0]), Some(1_800.0));
        assert_eq!(Word::U32.read(&[1_800, 0]), Some(117_964_800.0));

        // And a negative one, which is how a vendor reports export.
        assert_eq!(Word::S16.read(&[0xFFFF]), Some(-1.0));
        assert_eq!(Word::S32.read(&[0xFFFF, 0xF8F8]), Some(-1_800.0));
        assert_eq!(Word::S32Swapped.read(&[0xF8F8, 0xFFFF]), Some(-1_800.0));
    }

    #[test]
    fn a_value_whose_registers_did_not_all_arrive_is_absent_rather_than_half_read() {
        // A short answer to a 32-bit read. Taking the one register that came is
        // a number three orders of magnitude out; every field is an `Option`
        // precisely so a driver can say "this did not arrive".
        assert_eq!(Word::U32.read(&[7]), None);
        assert_eq!(Word::U32.read(&[]), None);
    }

    #[test]
    fn a_map_with_no_points_is_refused_at_construction() {
        // It would connect, poll nothing, and report a device that is perfectly
        // reachable and says nothing — which is the shape of defect this
        // workspace keeps finding in itself.
        let err = Registers::new(asset(), 1, Cadence::default(), Vec::new())
            .expect_err("a map with no points is not a map");
        assert!(matches!(err, DriverError::Unsupported(_)), "{err}");
    }

    #[test]
    fn a_register_map_writes_only_what_it_was_told_to_write() {
        // The original rule, kept where it still holds: a map that could write
        // anything is one where a typo in a configuration file starts a
        // compressor. What changed is that *declaring* a register is now how a
        // household says otherwise, one command at a time — so the default is
        // still a driver that refuses everything.
        let mut d = driver();
        let refused = d.command(&Command::OnOff(true), at(0));
        assert!(refused.is_err());
        assert!(!d.capabilities().accepts_commands);
    }

    #[test]
    fn a_round_that_never_finished_is_abandoned_rather_than_published_half_filled() {
        // A measurement carrying the point that arrived and not the one that did
        // not reads downstream as a device that has stopped reporting the
        // second, which is a different fault from a slow one — and the guard's
        // response to the two is different.
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        let reply = answer(&mut d, &[213]);
        d.on_bytes(&reply, at(0)).expect("a frame");
        let _ = d.poll_transmit();

        d.on_timeout(at(30));
        assert!(
            measurements(&mut d).is_empty(),
            "half a round is not a measurement"
        );
        assert_eq!(
            d.link,
            LinkState::Stale,
            "and a device that stopped answering mid-round is one the guard has \
             to stop believing"
        );
    }

    /// The same map, able to turn a reversible unit round.
    fn reversible() -> Registers {
        driver().writing(vec![Write {
            register: 1_501,
            kind: WriteKind::ThermalMode { heat: 1, cool: 2 },
        }])
    }

    #[test]
    fn a_map_with_no_writes_still_refuses_every_command() {
        let mut d = driver();
        assert!(!d.capabilities().accepts_commands);
        assert!(!d.capabilities().sets_thermal_mode);
        assert!(
            d.command(&Command::ThermalMode(ThermalMode::Cool), at(0))
                .is_err(),
            "a read-only map must stay read-only"
        );
    }

    #[test]
    fn a_declared_mode_register_is_written_with_the_declared_value() {
        let mut d = reversible();
        assert!(d.capabilities().accepts_commands);
        assert!(d.capabilities().sets_thermal_mode);
        d.on_link(LinkState::Up, at(0));
        // Drain the poll the link brought with it.
        let _ = d.poll_transmit();

        d.command(&Command::ThermalMode(ThermalMode::Cool), at(1))
            .expect("the map declares a mode register");
        let bytes = d.poll_transmit().expect("a write went out");
        // function, address, count, byte count, value
        assert_eq!(bytes[7], frame::function::WRITE_MULTIPLE);
        assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), 1_501);
        assert_eq!(u16::from_be_bytes([bytes[10], bytes[11]]), 1);
        assert_eq!(u16::from_be_bytes([bytes[13], bytes[14]]), 2, "cool = 2");

        d.command(&Command::ThermalMode(ThermalMode::Heat), at(2))
            .expect("and the other way");
        let bytes = d.poll_transmit().expect("a second write");
        assert_eq!(u16::from_be_bytes([bytes[13], bytes[14]]), 1, "heat = 1");
    }

    /// The whole of the safety argument: only what was declared is ever sent.
    #[test]
    fn a_command_the_map_does_not_declare_is_refused_rather_than_guessed() {
        let contact = WriteKind::OperationMode {
            modes: vec![8, 4, 2],
        };
        for (state, expected) in [(0, None), (1, Some(8)), (3, Some(2)), (4, None)] {
            assert_eq!(contact.value_for(&Command::OperationMode(state)), expected);
        }
        let mut d = reversible();
        for command in [
            Command::OnOff(true),
            Command::OperationMode(2),
            Command::ConsumptionCeiling(Power::from_kw(3.0)),
        ] {
            assert!(
                d.command(&command, at(0)).is_err(),
                "{command} is not in this map and must not be invented"
            );
        }
        assert!(
            d.poll_transmit().is_none(),
            "and nothing at all went on to the wire"
        );
    }

    #[test]
    fn a_current_acknowledgement_must_echo_the_written_range() {
        for (address, count, accepted) in [(2, 1, true), (3, 1, false), (2, 2, false)] {
            let mut d = driver().writing(vec![Write {
                register: 2,
                kind: WriteKind::ChargingAmps,
            }]);
            d.command(
                &Command::ChargingCurrent(ems_core::prelude::Current::new(10.9)),
                at(0),
            )
            .unwrap();
            let frame = d.poll_transmit().unwrap();
            assert_eq!(&frame[frame.len() - 2..], &10u16.to_be_bytes());
            d.absorb(
                &Response {
                    transaction: u16::from_be_bytes([frame[0], frame[1]]),
                    unit: 1,
                    function: frame::function::WRITE_MULTIPLE,
                    body: ResponseBody::WriteAccepted { address, count },
                },
                at(1),
            );
            assert!(
                matches!(d.poll_event(), Some(DriverEvent::Command(outcome)) if outcome.accepted == accepted)
            );
        }
    }

    /// A refused write that nobody hears is a compressor running the wrong way.
    #[test]
    fn a_device_that_refuses_a_write_is_reported_rather_than_assumed() {
        let mut d = reversible();
        d.on_link(LinkState::Up, at(0));
        let _ = d.poll_transmit();
        d.command(&Command::ThermalMode(ThermalMode::Cool), at(1))
            .expect("declared");
        let request = d.poll_transmit().expect("a write");
        let transaction = u16::from_be_bytes([request[0], request[1]]);

        // Exception 0x02: the device has no such register.
        let mut out = Vec::new();
        out.extend_from_slice(&transaction.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&3u16.to_be_bytes());
        out.push(1);
        out.extend_from_slice(&[frame::function::WRITE_MULTIPLE | 0x80, 0x02]);
        d.on_bytes(&out, at(2))
            .expect("a refusal is not a broken frame");

        let outcome = std::iter::from_fn(|| d.poll_event())
            .find_map(|e| match e {
                DriverEvent::Command(c) => Some(c),
                _ => None,
            })
            .expect("the refusal has to be an event");
        assert!(!outcome.accepted);
        assert!(outcome.detail.is_some_and(|d| d.contains("exception")));
    }

    /// A write whose answer was on the socket that dropped was never confirmed.
    #[test]
    fn a_reconnect_forgets_an_unanswered_write() {
        let mut d = reversible();
        d.on_link(LinkState::Up, at(0));
        let _ = d.poll_transmit();
        d.command(&Command::ThermalMode(ThermalMode::Cool), at(1))
            .expect("declared");
        let request = d.poll_transmit().expect("a write");
        let transaction = u16::from_be_bytes([request[0], request[1]]);

        d.on_link(LinkState::Down, at(2));
        d.on_link(LinkState::Up, at(3));
        while d.poll_event().is_some() {}

        // The old transaction, answered on the new socket. It must decide
        // nothing: the identifier is meaningless across a reconnect.
        let mut out = Vec::new();
        out.extend_from_slice(&transaction.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&6u16.to_be_bytes());
        out.push(1);
        out.extend_from_slice(&[frame::function::WRITE_MULTIPLE]);
        out.extend_from_slice(&1_501u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        d.on_bytes(&out, at(4)).expect("a well-formed frame");
        assert!(
            !std::iter::from_fn(|| d.poll_event()).any(|e| matches!(e, DriverEvent::Command(_))),
            "a stale transaction must not confirm a write that never happened"
        );
    }
}
