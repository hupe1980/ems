//! Commissioned SunSpec three-phase meter, model 203 or its float form 213. A device qualifies after its common
//! identity, model chain and first complete measurement have been read.

use crate::{Driver, DriverCapabilities, DriverError, DriverEvent, LinkState};
use ems_core::prelude::{AssetId, Measurement};
use ems_core::setpoint::Command;
use std::collections::VecDeque;
use time::OffsetDateTime;

use super::frame::{self, Request, ResponseBody, Space};
use super::probe::{Identity, Probe};
use super::{Cadence, decode};

/// Read-only three-phase wye meter, shared by TCP and RTU clients.
pub struct Meter {
    asset: AssetId,
    unit: u8,
    cadence: Cadence,
    probe: Probe,
    link: LinkState,
    transaction: u16,
    pending: Option<Request>,
    outbox: Option<Vec<u8>>,
    wire: frame::Wire,
    due: Option<OffsetDateTime>,
    /// The request in flight already got a fresh deadline after a clock step.
    rebased: bool,
    events: VecDeque<DriverEvent>,
}

impl Meter {
    /// Commission a single unit. Link activation starts model discovery.
    pub fn new(asset: AssetId, unit: u8, cadence: Cadence) -> Self {
        Self {
            asset,
            unit,
            cadence,
            probe: Probe::new(unit),
            link: LinkState::Down,
            transaction: 0,
            pending: None,
            outbox: None,
            wire: frame::Wire::default(),
            due: None,
            rebased: false,
            events: VecDeque::new(),
        }
    }

    fn set_link(&mut self, state: LinkState) {
        if self.link != state {
            self.link = state;
            self.events.push_back(DriverEvent::Link(state));
        }
    }

    fn next_read(&mut self, now: OffsetDateTime) {
        // Skips zero, as the live driver does: some gateways treat a zero
        // transaction as uncorrelated.
        self.transaction = self.transaction.wrapping_add(1).max(1);
        let transaction = self.transaction;
        let request = self.probe.request(transaction).or_else(|| {
            let (_, address, count) = self.probe.meter_block()?;
            Request::read(transaction, self.unit, Space::Holding, address, count).ok()
        });
        if let Some(request) = request {
            self.outbox = Some(self.wire.send(request.clone()));
            self.pending = Some(request);
            self.due = Some(now + self.cadence.timeout);
            self.rebased = false;
        } else {
            self.on_link(LinkState::Stale, now);
        }
    }

    fn receive(&mut self, reply: &frame::Response, now: OffsetDateTime) -> Result<(), DriverError> {
        let Some(request) = &self.pending else {
            return Ok(());
        };
        if reply.transaction != request.transaction() || reply.unit != self.unit {
            return Ok(());
        }
        // The byte count was checked against the quantity asked for when the
        // reply was decoded; only the function is left to check.
        if reply.function != frame::function::READ_HOLDING {
            return Err(DriverError::Malformed(
                "unexpected SunSpec meter reply".into(),
            ));
        }
        self.pending = None;
        if let Some((model, ..)) = self.probe.meter_block() {
            let mut reading = Measurement::at(now);
            if let ResponseBody::Registers(words) = &reply.body {
                decode::fold(model, words, &mut reading);
            }
            if reading.power.is_none()
                || reading.energy_in.is_none()
                || reading.energy_out.is_none()
            {
                return Err(DriverError::Malformed(
                    "unusable SunSpec meter reading".into(),
                ));
            }
            self.set_link(LinkState::Up);
            self.events.push_back(DriverEvent::Measured(reading));
            self.due = Some(now + self.cadence.poll);
        } else {
            self.probe.answer(&reply.body);
            self.next_read(now);
        }
        Ok(())
    }
}

impl Driver for Meter {
    fn asset(&self) -> &AssetId {
        &self.asset
    }

    fn meter_identity(&self) -> Option<&Identity> {
        self.probe
            .found()
            .filter(|identity| identity.connection_meter)
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities::meter()
    }

    fn on_link(&mut self, state: LinkState, now: OffsetDateTime) {
        self.pending = None;
        self.outbox = None;
        self.wire.reset();
        self.probe = Probe::new(self.unit);
        match state {
            LinkState::Connecting | LinkState::Up => {
                self.set_link(LinkState::Connecting);
                self.next_read(now);
            }
            LinkState::Down | LinkState::Stale => {
                self.set_link(state);
                self.due = (state == LinkState::Stale).then(|| now + self.cadence.poll);
            }
        }
    }

    fn on_bytes(&mut self, bytes: &[u8], now: OffsetDateTime) -> Result<(), DriverError> {
        // Only one read is in flight. The wire holds at most one unfinished
        // frame (260 bytes) and drops whole frames that are not the answer.
        let result = match self.wire.receive(bytes) {
            Ok(replies) => replies
                .iter()
                .try_for_each(|reply| self.receive(reply, now)),
            Err(error) => Err(DriverError::Malformed(error.to_string())),
        };
        if result.is_err() {
            self.on_link(LinkState::Stale, now);
        }
        result
    }

    fn on_timeout(&mut self, now: OffsetDateTime) {
        // See `stepped_back`: after a step back the deadline is rebased, so a
        // request in flight is declared stale and a poll is due at once.
        let interval = self.cadence.poll.max(self.cadence.timeout);
        if self
            .due
            .is_some_and(|at| super::stepped_back(at, now, interval))
        {
            self.due = Some(now);
        }
        if self.pending.is_some()
            && !self.rebased
            && self.due.is_some_and(|due| {
                super::leapt_forward(due - self.cadence.timeout, now, self.cadence.timeout)
            })
        {
            self.due = Some(now + self.cadence.timeout);
            self.rebased = true;
        }
        if self.due.is_some_and(|at| at <= now) {
            if self.pending.is_some() {
                self.on_link(LinkState::Stale, now);
            } else {
                self.next_read(now);
            }
        }
    }

    fn command(&mut self, _: &Command, _: OffsetDateTime) -> Result<(), DriverError> {
        Err(DriverError::Unsupported(
            "the grid meter is read-only".into(),
        ))
    }

    fn poll_event(&mut self) -> Option<DriverEvent> {
        self.events.pop_front()
    }
    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.outbox.take()
    }
    fn poll_deadline(&self) -> Option<OffsetDateTime> {
        self.due
    }
}
