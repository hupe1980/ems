//! Modbus driver for a vendor-specified register map.
//!
//! A [`Point`] declares the register space (holding or input), address,
//! number format, word order, scale and destination measurement field. Use the
//! manufacturer’s map for the exact model. The same numerical address can
//! identify different values in the two register spaces.
//!
//! With a [`Check`] the driver first asks the device what it is, after every
//! connect and every silence, and reports nothing while the answer is wrong.
//!
//! Maps are read-only by default. A separate [`Write`] declaration can
//! drive a thermal-mode register, using explicit 16-bit raw values for
//! heating and cooling. Measurement scales never apply to those values.

use ems_core::prelude::{AssetId, Soc};
use ems_core::setpoint::Command;
use time::{Duration, OffsetDateTime};

use super::Cadence;
use super::frame::{self, Request, Response, ResponseBody};
use super::map::{Answers, Reading};
pub use super::map::{Check, Direction, Field, Map, Order, Point, Read, Word};
use crate::event::{CommandOutcome, VehiclePresence};
use crate::{Driver, DriverCapabilities, DriverError, DriverEvent, LinkState};

/// A register a declared command may write, and the only values it may take.
///
/// Always one holding register, sixteen bits wide, and always one of an
/// enumerated set — see the module note for why both restrictions are what make
/// writing from a hand-typed file safe.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "Written"))]
pub struct Write {
    /// The holding register to write.
    pub register: u16,
    /// Which command it serves, and the raw values it may take.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub kind: WriteKind,
}

/// [`Write`] as a file spells it. A flattened enum cannot refuse a key it does
/// not know, and a misspelt `cool` must not leave a register half declared.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    register: u16,
    command: String,
    heat: Option<u16>,
    cool: Option<u16>,
    on: Option<u16>,
    off: Option<u16>,
    modes: Option<Vec<u16>>,
}

#[cfg(feature = "serde")]
impl TryFrom<Written> for Write {
    type Error = String;

    fn try_from(w: Written) -> Result<Self, String> {
        let kind = match (w.command.as_str(), w.heat, w.cool, w.on, w.off, w.modes) {
            ("thermal_mode", Some(heat), Some(cool), None, None, None) => {
                WriteKind::ThermalMode { heat, cool }
            }
            ("on_off", None, None, Some(on), Some(off), None) => WriteKind::OnOff { on, off },
            ("charging_amps", None, None, None, None, None) => WriteKind::ChargingAmps,
            ("operation_mode", None, None, None, None, Some(modes)) => {
                WriteKind::OperationMode { modes }
            }
            (other, ..) => {
                return Err(format!(
                    "`{other}` at register {}: thermal_mode takes heat and cool, on_off takes \
                     on and off, operation_mode takes modes, charging_amps takes nothing else",
                    w.register
                ));
            }
        };
        Ok(Self {
            register: w.register,
            kind,
        })
    }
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
    map: Map,
    /// What the device has to state before its registers are read.
    check: Option<Check>,
    /// It has, since the link last came up or the device last went quiet.
    checked: bool,
    writes: Vec<Write>,
    link: LinkState,
    wire: frame::Wire,
    outbox: Vec<Request>,
    /// The outstanding read and when it was asked.
    pending: Option<(u16, OffsetDateTime)>,
    /// That request already got a fresh deadline after a clock step.
    rebased: bool,
    /// Transactions of writes still waiting for their answer.
    ///
    /// Kept so that a device **refusing** a write is reported rather than
    /// swallowed: a response whose transaction matches no outstanding read would
    /// otherwise be dropped on the floor, and everything above would go on
    /// believing a compressor had been turned round.
    written: Vec<(u16, u16)>,
    /// The reads of this round that were answered or are still to ask.
    round: Option<Round>,
    /// The last round held no value, and that has been said.
    empty: bool,
    next_transaction: u16,
    events: Vec<DriverEvent>,
    due: Option<OffsetDateTime>,
}

/// One pass over the device.
#[derive(Debug)]
struct Round {
    at: OffsetDateTime,
    reads: Vec<Read>,
    /// How many of `reads` are done.
    done: usize,
    answers: Answers,
}

/// How long a device that is not the right one is left alone.
///
/// Whoever is there may be somebody else's, and nothing gets better by asking
/// it every second. A minute is soon enough to notice the cable was moved back.
const ASK_AGAIN: Duration = Duration::minutes(1);

impl Registers {
    /// A device on `unit` behind a Modbus TCP gateway, read as `points`.
    ///
    /// # Errors
    /// [`DriverError::Unsupported`] where the points are not a map: see
    /// [`Map::new`].
    pub fn new(
        asset: AssetId,
        unit: u8,
        cadence: Cadence,
        points: Vec<Point>,
    ) -> Result<Self, DriverError> {
        let map = Map::new(points)
            .map_err(|why| DriverError::Unsupported(format!("`{asset}`: {why}")))?;
        Ok(Self::reading(asset, unit, cadence, map))
    }

    /// A device read through a finished `map`.
    #[must_use]
    pub fn reading(asset: AssetId, unit: u8, cadence: Cadence, map: Map) -> Self {
        Self {
            asset,
            unit,
            cadence,
            map,
            check: None,
            checked: false,
            writes: Vec::new(),
            written: Vec::new(),
            link: LinkState::Down,
            wire: frame::Wire::default(),
            outbox: Vec::new(),
            pending: None,
            rebased: false,
            round: None,
            empty: false,
            next_transaction: 1,
            events: Vec::new(),
            due: None,
        }
    }

    /// The same device, believed only once it has stated what `check` asks.
    #[must_use]
    pub fn checking(mut self, check: Check) -> Self {
        self.check = Some(check);
        self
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

    /// Ask for the round's next read. `false` where none is left.
    ///
    /// One point per request rather than one read spanning several. Coalescing
    /// is the obvious optimisation and it is wrong here: a vendor map is sparse
    /// and its gaps are not always readable — a device answers a read that
    /// crosses an unimplemented register with an exception, and the reply
    /// carries no way to say which register was the problem, so one bad number
    /// in the file would silently cost every point that shares its block.
    fn ask(&mut self, now: OffsetDateTime) -> bool {
        while let Some(read) = self
            .round
            .as_ref()
            .and_then(|r| r.reads.get(r.done).copied())
        {
            let transaction = self.transaction();
            if let Ok(request) =
                Request::read(transaction, self.unit, read.space, read.address, read.count)
            {
                self.outbox.push(request);
                self.pending = Some((transaction, now));
                self.rebased = false;
                return true;
            }
            // A read the protocol cannot carry is one the device never answers.
            if let Some(round) = &mut self.round {
                round.done += 1;
            }
        }
        false
    }

    /// Start a fresh round: what the device is, where that is still to be
    /// settled, and its values otherwise.
    fn poll(&mut self, now: OffsetDateTime) {
        let reads = match &self.check {
            Some(check) if !self.checked => check.reads(),
            _ => self.map.reads(),
        };
        self.round = Some(Round {
            at: now,
            reads,
            done: 0,
            answers: Answers::new(),
        });
        self.due = None;
        let _ = self.ask(now);
    }

    /// Say the link changed, once.
    fn set_link(&mut self, state: LinkState) {
        if self.link != state {
            self.link = state;
            self.events.push(DriverEvent::Link(state));
        }
    }

    /// Every read of the round is answered.
    fn finish(&mut self, now: OffsetDateTime) -> Result<(), DriverError> {
        let Some(round) = self.round.take() else {
            return Ok(());
        };
        if let Some(check) = &self.check
            && !self.checked
        {
            if let Err(why) = check.judge(&round.answers) {
                let stated = check.stated(&round.answers);
                self.set_link(LinkState::Stale);
                if stated {
                    self.due = Some(now + ASK_AGAIN);
                    return Err(DriverError::Refused(why));
                }
                // Asked again like any other poll, and said once.
                self.due = Some(now + self.cadence.poll);
                let news = !self.empty;
                self.empty = true;
                return if news {
                    Err(DriverError::Refused(why))
                } else {
                    Ok(())
                };
            }
            self.checked = true;
            self.poll(now);
            return Ok(());
        }
        self.due = Some(now + self.cadence.poll);
        let reading = self.map.fold(&round.answers, round.at);
        // A device that answers and says nothing has not been heard. Reported
        // as a measurement it would look alive on every screen.
        let empty = reading.is_empty();
        let news = empty && !self.empty;
        self.empty = empty;
        if news {
            return Err(DriverError::Refused(
                "none of the registers read holds a value".into(),
            ));
        }
        if !empty {
            self.set_link(LinkState::Up);
            self.report(&reading);
        }
        Ok(())
    }

    fn report(&mut self, reading: &Reading) {
        let measurement = reading.measurement;
        if let Some(connected) = reading.connected {
            self.events.push(DriverEvent::Vehicle(VehiclePresence {
                connected,
                soc: measurement.soc.filter(|_| connected).map(Soc::fraction),
                capacity_wh: reading.capacity_wh.filter(|_| connected),
                at: measurement.at,
            }));
        }
        self.events.push(DriverEvent::Measured(measurement));
    }

    /// Take one answer and ask for the next point, or publish the round.
    fn absorb(&mut self, response: &Response, now: OffsetDateTime) -> Result<(), DriverError> {
        // A write's answer first, because it is the one that arrives with no
        // read outstanding and would otherwise fall through every branch below.
        if response.unit != self.unit {
            return Ok(());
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
            return Ok(());
        }
        let Some((transaction, _)) = self.pending else {
            return Ok(());
        };
        if response.transaction != transaction {
            return Ok(());
        }
        self.pending = None;
        if let Some(round) = &mut self.round {
            // A read the device refuses is left out: "this one did not arrive"
            // is not nought.
            if let (ResponseBody::Registers(words), Some(read)) =
                (&response.body, round.reads.get(round.done))
            {
                round.answers.insert(*read, words.clone());
            }
            round.done += 1;
        }
        if self.ask(now) {
            Ok(())
        } else {
            self.finish(now)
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
        match self.wire.receive(bytes) {
            Ok(answers) => {
                let mut result = Ok(());
                for response in answers {
                    result = result.and(self.absorb(&response, now));
                }
                result
            }
            Err(error) => {
                // The stream is no longer trustworthy: a frame boundary that
                // has been lost cannot be recovered by reading further, and
                // every byte after it would be decoded against the wrong
                // offset.
                self.pending = None;
                self.round = None;
                self.due = Some(now + self.cadence.poll);
                Err(DriverError::Malformed(error.to_string()))
            }
        }
    }

    fn on_link(&mut self, state: LinkState, now: OffsetDateTime) {
        self.wire.reset();
        self.outbox.clear();
        // A write whose answer was on the socket that dropped was never
        // confirmed, and a transaction identifier means nothing across a new
        // one — matching a stale one against a fresh reply is how a driver
        // reports a write that never happened.
        self.written.clear();
        self.pending = None;
        self.round = None;
        // Another device may be at the address by now.
        self.checked = false;
        self.empty = false;
        self.set_link(state);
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
        let interval = if self.check.is_some() && !self.checked {
            self.cadence.poll.max(ASK_AGAIN)
        } else {
            self.cadence.poll
        };
        if self
            .due
            .is_some_and(|due| super::stepped_back(due, now, interval))
        {
            self.due = Some(now);
        }
        if let Some((_, sent)) = &mut self.pending
            && !self.rebased
            && super::leapt_forward(*sent, now, self.cadence.timeout)
        {
            *sent = now;
            self.rebased = true;
        }
        if let Some((_, sent)) = self.pending
            && (now - sent >= self.cadence.timeout || sent > now)
        {
            self.pending = None;
            self.round = None;
            self.checked = false;
            if self.link == LinkState::Up {
                self.set_link(LinkState::Stale);
            }
            self.due = Some(now + self.cadence.poll);
        }
        // Stale is a device to ask again, not one to give up: the connection is
        // still there, and nothing but the next answer ends the silence.
        if self.pending.is_none()
            && self.due.is_some_and(|due| now >= due)
            && matches!(self.link, LinkState::Up | LinkState::Stale)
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
        let request = Request::write(transaction, self.unit, register, &[value])
            .map_err(|e| DriverError::Unsupported(e.to_string()))?;
        self.written.push((transaction, register));
        self.outbox.push(request);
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
            Some(self.wire.send(self.outbox.remove(0)))
        }
    }

    fn poll_deadline(&self) -> Option<OffsetDateTime> {
        match self.pending {
            Some((_, sent)) => Some(sent + self.cadence.timeout),
            None => self.due,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame::Space;
    use super::*;
    use crate::Measurement;
    use ems_core::prelude::{Power, ThermalMode};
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
                order: Order::Big,
                scale: 0.1,
                field: Field::TemperatureC,
                direction: None,
            },
            Point {
                space: Space::Holding,
                register: 2_240,
                word: Word::U32,
                order: Order::Big,
                scale: 1.0,
                field: Field::Power,
                direction: None,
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
    fn a_clock_that_steps_forward_gives_a_request_one_fresh_deadline() {
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        assert!(d.poll_transmit().is_some(), "the first read went out");
        d.on_timeout(at(3600));
        assert_eq!(d.link, LinkState::Up, "not silent: the clock moved");
        let deadline = d.poll_deadline().expect("a fresh deadline");
        assert_eq!(deadline, at(3600) + Cadence::default().timeout);
        d.on_timeout(deadline);
        assert_eq!(d.link, LinkState::Stale);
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

        d.on_timeout(at(0) + Cadence::default().timeout);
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

    /// One lost answer must not end a device's readings for as long as its
    /// socket stays open.
    #[test]
    fn a_device_that_went_quiet_is_asked_again_and_comes_back() {
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        let _ = d.poll_transmit();
        d.on_timeout(at(5));
        assert_eq!(d.link, LinkState::Stale);
        d.on_timeout(at(6));
        for words in [&[213][..], &[0, 1_800]] {
            let reply = answer(&mut d, words);
            d.on_bytes(&reply, at(6)).expect("a frame");
        }
        assert_eq!(d.link, LinkState::Up);
        assert_eq!(measurements(&mut d).len(), 1);
    }

    #[test]
    fn a_round_without_a_single_value_is_not_a_measurement_and_is_said_once() {
        let mut d = driver();
        d.on_link(LinkState::Up, at(0));
        let mut said = 0;
        for round in 0..3 {
            for words in [&[0x8000][..], &[0xFFFF, 0xFFFF]] {
                let reply = answer(&mut d, words);
                said += usize::from(d.on_bytes(&reply, at(round)).is_err());
            }
            d.on_timeout(at(round + 1));
        }
        assert_eq!(said, 1);
        assert_eq!(measurements(&mut d), []);
    }

    fn checked() -> Registers {
        driver().checking(Check {
            expected: "a WP 12".into(),
            model: super::super::map::ModelRule::Code {
                read: Read {
                    space: Space::Input,
                    address: 1,
                    count: 1,
                },
                known: [(12, "WP 12".to_owned())].into(),
            },
            presence: None,
        })
    }

    #[test]
    fn nothing_is_measured_before_the_device_has_said_what_it_is() {
        let mut d = checked();
        d.on_link(LinkState::Up, at(0));
        let reply = answer(&mut d, &[99]);
        let refused = d.on_bytes(&reply, at(0)).expect_err("another device");
        assert!(refused.to_string().contains("WP 12"), "{refused}");
        assert_eq!(d.link, LinkState::Stale);
        d.on_timeout(at(30));
        assert!(d.poll_transmit().is_none(), "it is left alone for a minute");

        d.on_timeout(at(60));
        for words in [&[12][..], &[213], &[0, 1_800]] {
            let reply = answer(&mut d, words);
            d.on_bytes(&reply, at(60)).expect("the right one");
        }
        assert_eq!(measurements(&mut d).len(), 1);
        assert_eq!(d.link, LinkState::Up);

        // The same after a reconnect: who is there is asked anew.
        d.on_link(LinkState::Down, at(61));
        d.on_link(LinkState::Up, at(62));
        let reply = answer(&mut d, &[99]);
        assert!(d.on_bytes(&reply, at(62)).is_err());
        assert_eq!(measurements(&mut d), []);
    }

    /// A busy device has not said it is another one, and a minute without its
    /// meter is longer than the guard waits for a reading.
    #[test]
    fn a_device_too_busy_to_say_what_it_is_is_asked_at_the_next_poll() {
        let mut d = checked();
        d.on_link(LinkState::Up, at(0));
        for (round, errors) in [(0, 1), (1, 0)] {
            d.on_timeout(at(round));
            let sent = d.poll_transmit().expect("asked again");
            let busy = [sent[0], sent[1], 0, 0, 0, 3, sent[6], sent[7] | 0x80, 0x06];
            let said = usize::from(d.on_bytes(&busy, at(round)).is_err());
            assert_eq!(said, errors, "said once");
        }
        d.on_timeout(at(2));
        for words in [&[12][..], &[213], &[0, 1_800]] {
            let reply = answer(&mut d, words);
            d.on_bytes(&reply, at(2)).expect("the right one");
        }
        assert_eq!(measurements(&mut d).len(), 1);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_misspelt_key_is_refused_and_named() {
        let point = |text: &str| serde_json::from_str::<Point>(text).map_err(|e| e.to_string());
        assert!(point(r#"{"register":1,"field":"power","scale":0.1}"#).is_ok());
        let refused = point(r#"{"register":1,"field":"power","scael":0.1}"#).unwrap_err();
        assert!(refused.contains("scael"), "{refused}");
        let write = |text: &str| serde_json::from_str::<Write>(text).map_err(|e| e.to_string());
        let mode = write(r#"{"register":1,"command":"thermal_mode","heat":1,"cool":2}"#);
        let back = serde_json::to_string(&mode.unwrap()).unwrap();
        assert!(write(&back).is_ok(), "{back}");
        let refused = write(r#"{"register":1,"command":"thermal_mode","heat":1,"kool":2}"#);
        assert!(refused.unwrap_err().contains("kool"));
        let refused = write(r#"{"register":1,"command":"on_off","on":1}"#);
        assert!(refused.unwrap_err().contains("on and off"));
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
            )
            .unwrap();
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
