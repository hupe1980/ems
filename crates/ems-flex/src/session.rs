//! Being a Resource Manager, not only describing one.
//!
//! [`describe`](crate::describe) says what a household's devices *are* in S2's
//! vocabulary. This is the other half: the conversation a Customer Energy
//! Manager actually has with one of them — the handshake, the control type it
//! chooses, the statuses it is owed while the connection is up, and the
//! instructions it sends back.
//!
//! S2's whole argument is that a device that says what it can do can be planned
//! by software that has never heard of it. A device that says so and then ignores
//! the answer has made the argument and declined the consequence.
//!
//! # The protocol is s2-kit's; the household is this crate's
//!
//! The handshake, the version agreement, every `ReceptionStatus` both ways, the
//! acknowledgement timeouts, duplicate identifiers, schema validation, and the
//! refusal of a control type or an actuator this resource never offered are
//! [`s2_kit::session::RmSession`]'s, which implements S2 Connect's state table and
//! the S2 JSON rules (`S2-RMD-001`, `S2-FRBC-003`, `S2-STATE-001` …) once for every
//! Resource Manager. What stays here is what only a household knows: which
//! description it offers, what an instruction means in its own units, when a
//! scheduled instruction is due, and what it is actually doing.
//!
//! # Sans-I/O, like everything else that decides
//!
//! No socket, no clock, no task. Messages in, messages out, and `now` is a
//! parameter — the same contract [`ems_drv`] holds a protocol driver to, for
//! the same reason: a handshake, a rejected instruction and a CEM that selects a
//! control type nobody offered are all unit tests rather than a WebSocket and a
//! sleep. `s2_kit::io` (`Driver`, `WebSocket`, feature `tokio`) is the async
//! transport for anyone who wants one; `hemsd` owns the socket and hands the
//! bytes here.
//!
//! [`ems_drv`]: https://docs.rs/ems-drv
//!
//! # One session is one resource
//!
//! S2 puts one Resource Manager on one connection: `ResourceManagerDetails`
//! identifies a single resource and the CEM selects a single control type for
//! it. A household is therefore several sessions rather than one multiplexed
//! one, and [`crate::describe_site`] is what produces their offers. Doing it the
//! other way — one connection carrying the whole house — would need a resource
//! identifier on every message that S2 does not have.
//!
//! # What the RM owes, and what it may refuse
//!
//! Every message except a `ReceptionStatus` is answered with one, and the answer
//! is not a formality: `INVALID_CONTENT` is how a Resource Manager says *that
//! actuator is not mine* to a manager that has confused two devices, and a
//! session that answered `OK` to everything would let a CEM believe it was
//! driving something.
//!
//! An **instruction is answered twice** — a `ReceptionStatus` for the message
//! and an [`InstructionStatusUpdate`](s2_kit::types::common::InstructionStatusUpdate) for the decision — because they are
//! different questions. "I read it" is about the wire; "I will do it" is about
//! the household, and a hot-water tank that has just been told to heat while its
//! own thermostat holds it off has received the message perfectly and is not
//! going to carry it out.
//!
//! # What this deliberately does not do
//!
//! It does not *obey*. A decoded instruction becomes a [`SessionEvent`],
//! and what happens to it is the arbiter's decision: a CEM is one more voice with an
//! opinion about a device, and it ranks below the guard exactly as the planner
//! does. An S2 session that wrote setpoints straight to hardware would be a
//! second control plane with no § 14a precedence in it.

use ems_core::prelude::{AssetId, Power};
use ems_device::sg_ready::SgReadyState;
use s2_kit::message::{Message, MessageKind};
use s2_kit::session::{Outgoing, Refusal, RmConfig, RmEvent, RmSession};
use s2_kit::types::Id;
use s2_kit::types::common::{
    CommodityQuantity, ControlType, InstructionStatus, PowerMeasurement, PowerValue,
    ResourceManagerDetails,
};
use s2_kit::types::{frbc, ombc, pebc, ppbc};
use time::OffsetDateTime;

pub use s2_kit::session::{CloseReason, SessionState};

use crate::describe::{
    BatteryDescription, DhwDescription, EvDescription, HeatPumpDescription, ProgrammeDescription,
};
use crate::instruct::{self, InstructError};

/// An instant, in the shape S2 wants it.
fn utc(at: OffsetDateTime) -> s2_kit::types::Timestamp {
    at.into()
}

/// What this Resource Manager is offering on this connection.
///
/// One variant per control type this crate can describe, carrying the same
/// description [`crate::describe_site`] built — so the IDs an instruction names
/// are the IDs that were sent, and a session cannot answer an instruction
/// against a description somebody else produced.
#[derive(Debug, Clone)]
pub enum Offer {
    /// A stationary battery: `FRBC`.
    Battery(Box<BatteryDescription>),
    /// A charge point with a car and a departure time: `FRBC`.
    Ev(Box<EvDescription>),
    /// A hot-water tank: `FRBC`.
    Dhw(Box<DhwDescription>),
    /// Anything that only needs a bound — an inverter, a charge point with no
    /// deadline, a heat pump that takes a ceiling: `PEBC`.
    Envelope(Box<pebc::PowerConstraints>),
    /// An SG Ready heat pump: `OMBC`.
    HeatPump(Box<HeatPumpDescription>),
    /// An appliance loaded with a programme: `PPBC`.
    Programme(Box<ProgrammeDescription>),
}

impl Offer {
    /// The control type this offer can be driven in.
    #[must_use]
    pub const fn control_type(&self) -> ControlType {
        match self {
            Self::Battery(_) | Self::Ev(_) | Self::Dhw(_) => ControlType::FillRateBasedControl,
            Self::Envelope(_) => ControlType::PowerEnvelopeBasedControl,
            Self::HeatPump(_) => ControlType::OperationModeBasedControl,
            Self::Programme(_) => ControlType::PowerProfileBasedControl,
        }
    }

    /// The description to send once the CEM has selected that control type.
    ///
    /// `PEBC` is the one that sends nothing here: its constraints are the
    /// description, and S2 has the RM publish them as their own message rather
    /// than as a `SystemDescription`.
    #[must_use]
    fn system_description(&self) -> Message {
        match self {
            Self::Battery(d) => d.system.clone().into(),
            Self::Ev(d) => d.system.clone().into(),
            Self::Dhw(d) => d.system.clone().into(),
            Self::Envelope(c) => (**c).clone().into(),
            Self::HeatPump(d) => d.system.clone().into(),
            Self::Programme(d) => d.definition.clone().into(),
        }
    }
}

/// Something the household has to act on.
///
/// Deliberately **not** a command: see the module note. The arbiter decides what
/// a CEM's opinion is worth against the guard's, and it is the only thing that
/// may.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// The CEM chose a control type and the description has been sent.
    Ready(ControlType),
    /// An instruction this Resource Manager accepted, now due.
    Instructed {
        /// The asset it is about.
        asset: AssetId,
        /// What the CEM asked for.
        wanted: Instructed,
        /// The instruction's own identifier, for the status update that follows
        /// once the household has actually done it.
        instruction: Id,
    },
    /// A message from the CEM this Resource Manager refused, and why.
    ///
    /// Reported rather than swallowed: a CEM that keeps addressing an actuator
    /// this household does not have is a commissioning fault, and it is
    /// invisible from the CEM's side because it is being answered politely every
    /// time.
    Refused {
        /// The asset the session is about.
        asset: AssetId,
        /// What was refused, as the `ReceptionStatus` diagnostic said it.
        reason: String,
    },
    /// The CEM handed the resource back.
    ///
    /// `SelectControlType { NO_SELECTION }` — a **state** rather than a
    /// capability, *"to be used if no control type is or has been selected"* —
    /// which is how a manager stops driving without dropping the connection: an
    /// aggregator finishing a dispatch window, a building manager handing a flat
    /// back to its tenant.
    ///
    /// Reported rather than swallowed, because a CEM's instruction ranks **above
    /// the box's own plan**: a resource that stays selected after its manager let
    /// go is a household obeying somebody who has stopped asking.
    Released,
    /// The protocol said something worth a log line and nothing more: a refused
    /// or unanswered message of ours, or a peer's message accepted with warnings.
    Noted(String),
    /// The session ended.
    Closed(CloseReason),
}

/// What a CEM asked a resource to do, in hems's own units.
#[derive(Debug, Clone, PartialEq)]
pub enum Instructed {
    /// A power, load convention — positive draws, negative feeds in.
    Power(Power),
    /// A power **envelope** rather than a value.
    ///
    /// Handed on undecoded, and that is the honest shape: which end of an
    /// envelope binds is a property of the *asset* — an inverter is bounded from
    /// below and a wallbox from above — and a session holds a description rather
    /// than an asset. [`crate::envelope_command`] is what turns it into a
    /// command, and its caller has both.
    Envelope(Box<pebc::Instruction>),
    /// An SG Ready contact state.
    SgReady(SgReadyState),
    /// Start the appliance's programme at this instant.
    ///
    /// An instant already past means "as soon as possible", which S2 states
    /// explicitly and this does not silently correct — the session reads no
    /// clock.
    Start(OffsetDateTime),
}

/// What the household knows about this resource now.
///
/// Handed in by whoever is holding the measurements; the session turns it into
/// the messages S2 owes a CEM while a connection is up. Every field is optional
/// because a box is allowed not to know: a resource nobody metered reports
/// nothing rather than reporting zero, which is the same rule the guard applies
/// to a silent device and for the same reason.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Report {
    /// What a meter saw, load convention.
    pub power: Option<Power>,
    /// How full the store is, in the unit its description used — kilowatt-hours
    /// for a battery and a car, kilowatt-hours of heat for a tank.
    pub fill: Option<f64>,
}

/// A Resource Manager's side of one S2 connection.
#[derive(Debug)]
pub struct Session {
    asset: AssetId,
    offer: Offer,
    ratings: Ratings,
    /// The commodity its power is measured in: the first its details offer.
    quantity: CommodityQuantity,
    rm: RmSession,
    events: Vec<SessionEvent>,
    /// The control type the CEM activated, while it is in force.
    active: Option<ControlType>,
    /// The operation mode reported last, so a status can name the one before it
    /// — which S2 requires of every status but the first.
    active_mode: Option<Id>,
}

/// How many instructions may wait for their `execution_time` at once.
///
/// S2's data model says of `execution_time`: *"When to start. In the past means
/// as soon as possible."* So an instruction is a **schedule**, which s2-kit keeps
/// (`RmConfig::scheduling`), and a Resource Manager that acted on receipt would
/// fire a manager's whole day at once.
///
/// A manager scheduling a day of quarter hours needs ninety-six; one that has
/// lost track of what it has sent must not be able to exhaust a gateway box's
/// memory through a socket. Two days' worth, and the next is answered
/// `REJECTED` rather than silently dropped, because a queue that discards is a
/// manager planning against a household that is quietly not listening.
const MAX_PENDING: usize = 192;

impl Session {
    /// A session for one resource, not yet opened.
    ///
    /// It offers S2 JSON `v1.0.0` and `0.0.2-beta`, and the CEM chooses. A
    /// message that is not allowed in the session's state closes it: S2's
    /// handshake is what fixes the encoding, and a message that arrives before it
    /// is one this side may be reading under the wrong version of the schema.
    #[must_use]
    pub fn new(
        asset: AssetId,
        details: ResourceManagerDetails,
        offer: Offer,
        ratings: Ratings,
    ) -> Self {
        let quantity = details
            .provides_power_measurement_types
            .first()
            .copied()
            .unwrap_or(CommodityQuantity::ElectricPower3PhaseSymmetric);
        let mut rm = RmSession::new(
            RmConfig::default()
                .strict_ordering()
                .scheduling(MAX_PENDING),
            details,
        );
        // An instruction this household cannot express in its own units is
        // refused on the wire, before s2-kit accepts and schedules it: "I read
        // it" and "I cannot read it as anything I could do" are the same answer.
        let (translating, rated) = (offer.clone(), ratings);
        rm.set_inbound_policy(move |message: &Message| {
            match translate(&translating, rated, message)? {
                Ok(_) => None,
                Err(reason) => Some(Refusal::Content(reason.to_string())),
            }
        });
        Self {
            asset,
            offer,
            ratings,
            quantity,
            rm,
            events: Vec::new(),
            active: None,
            active_mode: None,
        }
    }

    /// Which asset this session is about.
    #[must_use]
    pub const fn asset(&self) -> &AssetId {
        &self.asset
    }

    /// Where it has got to.
    #[must_use]
    pub fn state(&self) -> &SessionState {
        self.rm.state()
    }

    /// The control type this resource can be driven in.
    #[must_use]
    pub const fn control_type(&self) -> ControlType {
        self.offer.control_type()
    }

    /// How many accepted instructions are waiting for their moment.
    #[must_use]
    pub fn scheduled(&self) -> usize {
        self.rm.scheduled().len()
    }

    /// Begin: queue the `Handshake` that opens an S2 conversation.
    ///
    /// The **RM speaks first**, and its handshake is the one that must carry a
    /// version list.
    pub fn open(&mut self, now: OffsetDateTime) {
        self.rm.open(utc(now));
        self.pump(now);
    }

    /// The next frame to put on the wire, already encoded for the agreed version.
    pub fn poll_transmit(&mut self) -> Option<Outgoing> {
        self.rm.poll_transmit()
    }

    /// Everything that has happened since this was last called.
    pub fn drain(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.events)
    }

    /// When [`Session::on_timeout`] next has something to do: an
    /// acknowledgement that is overdue, or a scheduled instruction that is due.
    #[must_use]
    pub fn poll_timeout(&self) -> Option<OffsetDateTime> {
        self.rm
            .poll_timeout()
            .and_then(|at| OffsetDateTime::try_from(at).ok())
    }

    /// Time passed: expire acknowledgements and release what is due.
    ///
    /// A household that goes quiet still has a schedule to keep: a manager that
    /// sends nothing between 16:00 and 18:00 has still asked for something at
    /// 17:00.
    pub fn on_timeout(&mut self, now: OffsetDateTime) {
        self.rm.handle_timeout(utc(now));
        self.pump(now);
    }

    /// Feed in one text frame from the CEM.
    ///
    /// Never fails: a frame that is not an S2 message is answered with the
    /// `ReceptionStatus` S2 owes it, and reported.
    pub fn on_text(&mut self, text: &str, now: OffsetDateTime) {
        // Anything already due goes out *before* this message is handled, so an
        // instruction for 17:00 and a message arriving at 17:05 leave in the
        // order they happened rather than the order they were spoken.
        self.on_timeout(now);
        self.rm.handle_text(text, utc(now));
        self.pump(now);
    }

    /// Feed in one already-decoded message from the CEM.
    pub fn on_message(&mut self, message: Message, now: OffsetDateTime) {
        self.on_timeout(now);
        self.rm.handle_message(message, utc(now));
        self.pump(now);
    }

    /// The transport under the session went away.
    pub fn transport_closed(&mut self, now: OffsetDateTime) {
        self.rm.transport_closed();
        self.pump(now);
    }

    /// Turn what the protocol engine reports into what the household does.
    fn pump(&mut self, now: OffsetDateTime) {
        while let Some(event) = self.rm.poll_event() {
            match event {
                RmEvent::Ready { control_type } => self.ready(control_type, now),
                RmEvent::Deselected => self.release(),
                RmEvent::Due(instructed) => self.due(&instructed.message, now),
                RmEvent::InstructionRejected(instructed) => {
                    let reason = if instructed.explanation.is_actionable() {
                        format!(
                            "this resource is already holding {MAX_PENDING} scheduled instructions"
                        )
                    } else {
                        "it can no longer be carried out as described".to_owned()
                    };
                    self.events.push(SessionEvent::Refused {
                        asset: self.asset.clone(),
                        reason: format!("instruction {}: {reason}", instructed.id),
                    });
                }
                RmEvent::Refused { kind, report, .. } => {
                    let reason = report
                        .diagnostic_label()
                        .unwrap_or_else(|| format!("{kind:?} refused"));
                    self.events.push(SessionEvent::Refused {
                        asset: self.asset.clone(),
                        reason,
                    });
                }
                RmEvent::Nacked {
                    handle,
                    status,
                    diagnostic,
                    ..
                } => self.events.push(SessionEvent::Noted(format!(
                    "the manager answered our {:?} {status:?}: {}",
                    handle.kind,
                    diagnostic.unwrap_or_default()
                ))),
                RmEvent::AckTimedOut(handle) => self.events.push(SessionEvent::Noted(format!(
                    "the manager never acknowledged our {:?}",
                    handle.kind
                ))),
                RmEvent::Warnings { kind, report } | RmEvent::OutboundWarnings { kind, report } => {
                    self.events.push(SessionEvent::Noted(format!(
                        "{kind:?}: {}",
                        report.diagnostic_label().unwrap_or_default()
                    )));
                }
                RmEvent::Closed { reason, .. } => {
                    // s2-kit drops the schedule with the session: a manager that
                    // has gone must not go on moving a household's battery from a
                    // queue nobody can revoke.
                    self.active = None;
                    self.events.push(SessionEvent::Closed(reason));
                }
                _ => {}
            }
        }
    }

    /// The CEM activated a control type. s2-kit has already refused one this
    /// resource did not offer (`S2-RMD-001`), so this is ours.
    fn ready(&mut self, selected: ControlType, now: OffsetDateTime) {
        if selected != self.offer.control_type() {
            // `NOT_CONTROLABLE`: legal, and nothing to drive.
            self.release();
            return;
        }
        let description = self.offer.system_description();
        if !self.send(now, description) {
            // Without a description there is nothing a manager could instruct.
            self.release();
            return;
        }
        self.active = Some(selected);
        self.events.push(SessionEvent::Ready(selected));
    }

    /// `NO_SELECTION`: the manager let go. The connection stays up — a manager
    /// that is not driving may still want the measurements — and the resource
    /// goes back to the household's own plan.
    fn release(&mut self) {
        self.active_mode = None;
        if self.active.take().is_some() {
            self.events.push(SessionEvent::Released);
        }
    }

    /// A scheduled instruction is due, and s2-kit has answered `STARTED`.
    ///
    /// The policy already refused anything that does not translate, so a failure
    /// here means the description changed under a waiting instruction: the
    /// manager is told it was not carried out.
    fn due(&mut self, message: &Message, now: OffsetDateTime) {
        match translate(&self.offer, self.ratings, message) {
            Some(Ok((instruction, wanted))) => self.events.push(SessionEvent::Instructed {
                asset: self.asset.clone(),
                wanted,
                instruction,
            }),
            Some(Err(reason)) => {
                if let Some(id) = message.instruction_id() {
                    self.status(id, InstructionStatus::Aborted, now);
                }
                self.events.push(SessionEvent::Refused {
                    asset: self.asset.clone(),
                    reason: reason.to_string(),
                });
            }
            None => {}
        }
    }

    /// Send an `InstructionStatusUpdate`.
    fn status(&mut self, instruction: Id, status: InstructionStatus, now: OffsetDateTime) {
        if let Err(error) = self.rm.instruction_status(instruction, status, utc(now)) {
            self.events.push(SessionEvent::Noted(format!(
                "{status:?} for {instruction} not sent: {error}"
            )));
        }
        self.pump(now);
    }

    /// Send one message, saying so where s2-kit refused it.
    ///
    /// A refusal here is this side's bug — a status before a selection, a
    /// description s2-kit's validator finds wrong — and the right place to learn
    /// about it is the log, not a peer's `INVALID_CONTENT`. Answers whether it
    /// was sent.
    fn send(&mut self, now: OffsetDateTime, message: Message) -> bool {
        let kind: MessageKind = message.kind();
        let sent = self.rm.send(message, utc(now));
        if let Err(error) = &sent {
            self.events.push(SessionEvent::Noted(format!(
                "our {kind:?} was not sent: {error}"
            )));
        }
        sent.is_ok()
    }

    /// Publish what the household knows about this resource.
    ///
    /// A no-op until the CEM has chosen a control type: a status before the
    /// selection is a message about a description the manager has not been sent.
    pub fn report(&mut self, report: &Report, now: OffsetDateTime) {
        self.on_timeout(now);
        let Some(control) = self.active else {
            return;
        };
        if let Some(power) = report.power {
            self.send(
                now,
                PowerMeasurement::builder()
                    .measurement_timestamp(utc(now))
                    .values(vec![PowerValue {
                        commodity_quantity: self.quantity(),
                        value: power.get(),
                    }])
                    .build()
                    .into(),
            );
        }
        if control != ControlType::FillRateBasedControl {
            self.report_modes(report, now);
            return;
        }
        if let Some(fill) = report.fill {
            self.send(now, frbc::StorageStatus::new(fill).into());
        }
        self.report_modes(report, now);
    }

    /// The `ActuatorStatus` or `Status` a measured power implies.
    ///
    /// The inverse of [`crate::instruct`], and it has to be: a CEM that is told
    /// "charge mode, factor 0,5" and then reads a power measurement has to be
    /// able to reconcile the two, and two different arithmetics for one fact is
    /// how it stops being able to.
    fn report_modes(&mut self, report: &Report, now: OffsetDateTime) {
        let Some(power) = report.power else {
            return;
        };
        let Some((mode, factor)) = self.activity(power) else {
            return;
        };
        let previous = self.active_mode.filter(|m| *m != mode);
        self.active_mode = Some(mode);
        let transition = previous.as_ref().map(|_| utc(now));
        let message: Message = match &self.offer {
            Offer::Battery(d) => frbc::ActuatorStatus {
                actuator_id: d.actuator,
                active_operation_mode_id: mode,
                previous_operation_mode_id: previous,
                operation_mode_factor: factor,
                message_id: Id::generate(),
                transition_timestamp: transition,
            }
            .into(),
            Offer::Ev(d) => frbc::ActuatorStatus {
                actuator_id: d.actuator,
                active_operation_mode_id: mode,
                previous_operation_mode_id: previous,
                operation_mode_factor: factor,
                message_id: Id::generate(),
                transition_timestamp: transition,
            }
            .into(),
            Offer::Dhw(d) => frbc::ActuatorStatus {
                actuator_id: d.actuator,
                active_operation_mode_id: mode,
                previous_operation_mode_id: previous,
                operation_mode_factor: factor,
                message_id: Id::generate(),
                transition_timestamp: transition,
            }
            .into(),
            Offer::HeatPump(_) => ombc::Status {
                active_operation_mode_id: mode,
                previous_operation_mode_id: previous,
                operation_mode_factor: factor,
                message_id: Id::generate(),
                transition_timestamp: transition,
            }
            .into(),
            // PEBC has no operation modes and PPBC's status is about a
            // *sequence* rather than a rate — see `progress`.
            Offer::Envelope(_) | Offer::Programme(_) => return,
        };
        self.send(now, message);
    }

    /// Which operation mode a measured power puts this resource in, and how far
    /// into it.
    fn activity(&self, power: Power) -> Option<(Id, f64)> {
        let fraction = |limit: Power| {
            if limit <= Power::ZERO {
                0.0
            } else {
                (power.abs().get() / limit.get()).clamp(0.0, 1.0)
            }
        };
        match &self.offer {
            Offer::Battery(d) => Some(if power < Power::ZERO {
                (d.discharge, 1.0 - fraction(self.ratings.discharge))
            } else {
                (d.charge, fraction(self.ratings.charge))
            }),
            Offer::Ev(d) => {
                let mode = if power < Power::ZERO {
                    d.discharge?
                } else {
                    d.charge
                };
                let range = d.power_range(&mode)?;
                let watts = power.get();
                if !(range.start_of_range..=range.end_of_range).contains(&watts) {
                    return None;
                }
                let width = range.end_of_range - range.start_of_range;
                Some((
                    mode,
                    if width > 0.0 {
                        (watts - range.start_of_range) / width
                    } else {
                        0.0
                    },
                ))
            }
            Offer::Dhw(d) => Some((d.heat, fraction(self.ratings.charge))),
            // An SG Ready unit's state is a contact position rather than
            // something a meter can be inverted into: two states draw the same
            // power and mean different things. The box reports the state it
            // commanded, through `Session::in_mode`.
            Offer::HeatPump(_) | Offer::Envelope(_) | Offer::Programme(_) => None,
        }
    }

    /// Say which discrete mode this resource is actually in.
    ///
    /// For an SG Ready heat pump, and it is a *setter* rather than something
    /// inferred from a measurement: states 2 and 3 can draw the same kilowatt
    /// and mean different things to the unit, so only whoever closed the
    /// contacts knows which one it is in. Everything else reports its mode from
    /// its power, because for a store the two are the same fact.
    pub fn in_mode(&mut self, state: SgReadyState, now: OffsetDateTime) {
        let Offer::HeatPump(d) = &self.offer else {
            return;
        };
        let Some((mode, _)) = d.modes.iter().find(|(_, s)| *s == state) else {
            return;
        };
        let mode = *mode;
        if self.active_mode.as_ref() == Some(&mode) {
            return;
        }
        let previous = self.active_mode.replace(mode);
        if self.active.is_none() {
            return;
        }
        self.send(
            now,
            ombc::Status {
                active_operation_mode_id: mode,
                previous_operation_mode_id: previous,
                operation_mode_factor: 1.0,
                message_id: Id::generate(),
                transition_timestamp: previous.map(|_| utc(now)),
            }
            .into(),
        );
    }

    /// Say where an appliance's programme has got to.
    ///
    /// `PPBC`'s status is about a **sequence** rather than a rate, so it has no
    /// place in [`Session::report`]'s measurement path: a dishwasher is not half
    /// on. It is a setter for the same reason [`Session::in_mode`] is — only the
    /// box knows whether the machine was started — and the case that matters is
    /// the boring one: an appliance **waiting** is exactly what a CEM has to see
    /// to schedule it, and the status an implementation forgets to send.
    ///
    /// `progress` is how far into the sequence it is, and S2 requires it while the
    /// programme is `EXECUTING` (`S2-PPBC-005`). A status without it is not sent,
    /// and the session reports it as [`SessionEvent::Noted`].
    pub fn programme_is(
        &mut self,
        status: ppbc::PowerSequenceStatus,
        progress: Option<s2_kit::types::Duration>,
        now: OffsetDateTime,
    ) {
        let Offer::Programme(d) = &self.offer else {
            return;
        };
        if self.active.is_none() {
            return;
        }
        let message = profile_status(d, status, progress);
        self.send(now, message.into());
    }

    /// Tell the CEM what became of an instruction it sent.
    ///
    /// The second half of the pair the module note describes: acceptance says
    /// the household intends to carry it out, and this says whether it did.
    /// A CEM planning against a resource whose instructions all end `ABORTED` is
    /// planning against a household that is quietly refusing, and only this says
    /// so.
    pub fn instruction_became(
        &mut self,
        instruction: Id,
        status: InstructionStatus,
        now: OffsetDateTime,
    ) {
        if self.active.is_none() {
            return;
        }
        self.status(instruction, status, now);
    }

    /// The commodity this resource's power is measured in.
    const fn quantity(&self) -> CommodityQuantity {
        self.quantity
    }
}

/// What an instruction asks of this resource, in ems's units.
///
/// `None` for a message that is not an instruction for this offer — a
/// `PowerForecast`, say, which a CEM may send and this RM has no use for.
fn translate(
    offer: &Offer,
    ratings: Ratings,
    message: &Message,
) -> Option<Result<(Id, Instructed), InstructError>> {
    // The signed power an FRBC factor implies, against the ratings the caller gave
    // this session — one arithmetic with `instruct`, so a session and a planner
    // cannot disagree about what a factor meant.
    let power = |direction: instruct::Direction, factor: f64| match direction {
        instruct::Direction::In => Power::new(ratings.charge.get() * factor),
        instruct::Direction::Out => Power::new(-ratings.discharge.get() * (1.0 - factor)),
    };
    Some(match (offer, message) {
        (Offer::Battery(d), Message::FrbcInstruction(i)) => {
            instruct::actuator_factor(&d.actuator, &d.charge, Some(&d.discharge), i)
                .map(|(id, dir, f)| (id, Instructed::Power(power(dir, f))))
        }
        (Offer::Ev(d), Message::FrbcInstruction(i)) => {
            instruct::actuator_factor(&d.actuator, &d.charge, d.discharge.as_ref(), i).and_then(
                |(id, _, f)| {
                    let r = d
                        .power_range(&i.operation_mode)
                        .ok_or(InstructError::UnknownOperationMode)?;
                    Ok((
                        id,
                        Instructed::Power(Power::new(
                            r.start_of_range + f * (r.end_of_range - r.start_of_range),
                        )),
                    ))
                },
            )
        }
        (Offer::Dhw(d), Message::FrbcInstruction(i)) => {
            instruct::actuator_factor(&d.actuator, &d.heat, None, i)
                .map(|(id, dir, f)| (id, Instructed::Power(power(dir, f))))
        }
        (Offer::HeatPump(d), Message::OmbcInstruction(i)) => {
            instruct::heat_pump_state(d, i).map(|s| (i.id, Instructed::SgReady(s)))
        }
        (Offer::Programme(d), Message::PpbcScheduleInstruction(i)) => {
            instruct::programme_start(d, i).map(|at| (i.id, Instructed::Start(at)))
        }
        (Offer::Envelope(_), Message::PebcInstruction(i)) => {
            instruct::check_envelopes(i).map(|()| (i.id, Instructed::Envelope(i.clone())))
        }
        _ => return None,
    })
}

/// What a resource can move, so a measured power can be read back as a fraction
/// of an operation mode.
///
/// The ratings live on the *asset* rather than in the description — S2 describes
/// a fill rate in kWh/s and a factor is relative to the mode's own range — so
/// they are a parameter here rather than a field. A caller passing the wrong
/// ones reports a factor that does not match the power measurement beside it,
/// which is why the two are produced in one call.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ratings {
    /// The most it can draw.
    pub charge: Power,
    /// The most it can give back. Zero for anything one-way.
    pub discharge: Power,
}

impl Ratings {
    /// A one-way resource.
    #[must_use]
    pub const fn draws(charge: Power) -> Self {
        Self {
            charge,
            discharge: Power::ZERO,
        }
    }

    /// A two-way one.
    #[must_use]
    pub const fn both(charge: Power, discharge: Power) -> Self {
        Self { charge, discharge }
    }
}

/// The `PPBC.PowerProfileStatus` for an appliance that has not been scheduled.
///
/// Its own function because a profile status is about a *sequence container*
/// rather than about a rate, so it has no place in [`Session::report`]'s
/// measurement path — and because an appliance that is waiting is exactly the
/// case a CEM needs to see, and the one an implementation forgets.
#[must_use]
pub fn profile_status(
    description: &ProgrammeDescription,
    status: ppbc::PowerSequenceStatus,
    into: Option<s2_kit::types::Duration>,
) -> ppbc::PowerProfileStatus {
    let chosen = matches!(
        status,
        ppbc::PowerSequenceStatus::Scheduled
            | ppbc::PowerSequenceStatus::Executing
            | ppbc::PowerSequenceStatus::Finished
    )
    .then(|| description.sequence);
    ppbc::PowerProfileStatus {
        message_id: Id::generate(),
        sequence_container_status: vec![ppbc::PowerSequenceContainerStatus {
            power_profile_id: description.definition.id,
            sequence_container_id: description.container,
            selected_sequence_id: chosen,
            status,
            progress: into,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::{describe_battery, describe_heat_pump};
    use crate::resource_manager_details;
    use ems_core::asset::{Asset, AssetMeta, Battery, Capabilities, HeatPump, HeatPumpControl};
    use ems_core::prelude::{CircuitId, Energy, PhaseConnection, PhaseMode, Soc};
    use s2_kit::types::common::{
        EnergyManagementRole, Handshake, HandshakeResponse, ReceptionStatus, ReceptionStatusValues,
        RevokableObjects, RevokeObject, SelectControlType,
    };
    use time::macros::datetime;

    const T0: OffsetDateTime = datetime!(2026-01-15 12:00 UTC);

    fn battery() -> Battery {
        Battery {
            meta: AssetMeta::new(
                AssetId::new("battery").unwrap(),
                CircuitId::new("main").unwrap(),
                PhaseConnection::Three,
                Power::from_kw(5.0),
            )
            .with_capabilities(Capabilities::MEASURE | Capabilities::SET_POWER),
            capacity: Energy::from_kwh(10.0),
            max_charge: Power::from_kw(5.0),
            max_discharge: Power::from_kw(5.0),
            efficiency_charge: 0.95,
            efficiency_discharge: 0.95,
            soc_min: Soc::new(0.05).unwrap(),
            soc_max: Soc::FULL,
            reserve_soc: Soc::new(0.1).unwrap(),
            grid_charging_allowed: true,
        }
    }

    fn battery_session() -> (Session, BatteryDescription) {
        let b = battery();
        let description = describe_battery(&b, T0);
        let asset = Asset::Battery(b.clone());
        let session = Session::new(
            b.meta.id.clone(),
            resource_manager_details(&asset, PhaseMode::Three, false),
            Offer::Battery(Box::new(description.clone())),
            Ratings::both(b.max_charge, b.max_discharge),
        );
        (session, description)
    }

    #[test]
    fn ev_instructions_and_reports_use_the_same_advertised_range() {
        use ems_core::asset::Evse;
        use ems_core::prelude::Current;

        let ev = Evse {
            meta: battery().meta,
            min_current: Current::new(6.0),
            max_current: Current::new(16.0),
            bidirectional: true,
            public: false,
            charge_limit: None,
        };
        let mode = PhaseMode::Three;
        let description = crate::describe::describe_ev(
            &ev,
            &crate::EvStorage {
                stored: Energy::from_kwh(18.0),
                capacity: Energy::from_kwh(60.0),
                efficiency: 0.92,
            },
            mode,
            T0,
        );
        let mut session = Session::new(
            ev.meta.id.clone(),
            resource_manager_details(&Asset::Evse(ev.clone()), mode, true),
            Offer::Ev(Box::new(description.clone())),
            Ratings::both(ev.max_power(mode), ev.max_power(mode)),
        );
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = session.drain();
        let min = ev.min_power(mode).get();
        let max = ev.max_power(mode).get();
        for (mode_id, from, to) in [
            (description.charge, min, max),
            (description.discharge.unwrap(), -max, -min),
        ] {
            for factor in [0.0, 0.25, 1.0] {
                let expected = Power::new(from + factor * (to - from));
                let instruction = frbc::Instruction {
                    id: Id::generate(),
                    message_id: Id::generate(),
                    actuator_id: description.actuator,
                    operation_mode: mode_id,
                    operation_mode_factor: factor,
                    execution_time: utc(T0),
                    abnormal_condition: false,
                };
                session.on_message(instruction.into(), T0);
                assert!(session.drain().iter().any(|event| matches!(event, SessionEvent::Instructed {wanted: Instructed::Power(p), ..} if *p == expected)));
                assert_eq!(session.activity(expected), Some((mode_id, factor)));
            }
        }
        assert_eq!(session.activity(Power::ZERO), None);
    }

    /// What the session told the household, without its protocol notes.
    ///
    /// Jumping the clock past an instruction's time also expires the
    /// acknowledgements a scripted manager never sends, and the session notes
    /// those; what these tests ask is whether the household was moved.
    fn acted(session: &mut Session) -> Vec<SessionEvent> {
        session
            .drain()
            .into_iter()
            .filter(|e| !matches!(e, SessionEvent::Noted(_)))
            .collect()
    }

    /// Everything the session sent, drained and decoded back.
    fn sent(session: &mut Session) -> Vec<Message> {
        let mut out = Vec::new();
        while let Some(m) = session.poll_transmit() {
            out.push(s2_kit::codec::decode(&m.text).expect("what we send decodes"));
        }
        out
    }

    /// The version every deployed CEM still negotiates.
    fn version() -> s2_kit::types::ProtocolVersion {
        s2_kit::types::ProtocolVersion::V0_0_2_BETA
    }

    /// The CEM's own handshake. S2 makes its version list *optional* — the RM is
    /// the constrained side — so this deliberately sends none.
    fn cem_handshake() -> Message {
        Handshake::builder()
            .role(EnergyManagementRole::Cem)
            // **Absent**, not empty. S2 makes the list optional because the RM
            // is the constrained side, and `s2-kit` types it as
            // `Option<Vec<_>>` — so the distinction the schema draws is one this
            // test can now express rather than approximate with an empty vector.
            .build()
            .into()
    }

    /// Drive the handshake to the point where a CEM may instruct.
    fn negotiate(session: &mut Session, control: ControlType) -> Vec<Message> {
        session.open(T0);
        let opening = sent(session);
        session.on_message(cem_handshake(), T0);
        session.on_message(
            HandshakeResponse::builder()
                .selected_protocol_version(version())
                .build()
                .into(),
            T0,
        );
        session.on_message(
            SelectControlType {
                control_type: control,
                message_id: Id::generate(),
            }
            .into(),
            T0,
        );
        let mut all = opening;
        all.extend(sent(session));
        all
    }

    /// A whole conversation, with no socket in it.
    ///
    /// The point of the module: every step of an S2 negotiation is an assertion
    /// rather than a WebSocket and a sleep.
    #[test]
    fn a_whole_negotiation_is_a_unit_test() {
        let (mut session, _) = battery_session();
        assert_eq!(*session.state(), SessionState::Idle);

        session.open(T0);
        let opening = sent(&mut session);
        assert!(
            matches!(opening.as_slice(), [Message::Handshake(h)]
                if h.role == EnergyManagementRole::Rm
                    && h.supported_protocol_versions.as_ref().is_some_and(|v| !v.is_empty())),
            "the RM speaks first, and its handshake is the one that must list versions: {opening:?}"
        );
        assert_eq!(*session.state(), SessionState::Handshaking);

        session.on_message(cem_handshake(), T0);
        assert_eq!(*session.state(), SessionState::Handshaking);

        session.on_message(
            HandshakeResponse::builder()
                .selected_protocol_version(version())
                .build()
                .into(),
            T0,
        );
        assert_eq!(*session.state(), SessionState::Connected);
        let after_version = sent(&mut session);
        assert!(
            after_version
                .iter()
                .any(|m| matches!(m, Message::ResourceManagerDetails(_))),
            "the details go out once the version is agreed: {after_version:?}"
        );

        session.on_message(
            SelectControlType {
                control_type: ControlType::FillRateBasedControl,
                message_id: Id::generate(),
            }
            .into(),
            T0,
        );
        assert_eq!(
            *session.state(),
            SessionState::ControlTypeSelected(ControlType::FillRateBasedControl)
        );
        let after_select = sent(&mut session);
        assert!(
            after_select
                .iter()
                .any(|m| matches!(m, Message::FrbcSystemDescription(_))),
            "the description follows the selection: {after_select:?}"
        );
        assert_eq!(
            session.drain(),
            vec![SessionEvent::Ready(ControlType::FillRateBasedControl)]
        );
    }

    /// Every message is acknowledged, and a `ReceptionStatus` is not.
    ///
    /// S2 makes the acknowledgement mandatory, and answering one would be an
    /// infinite politeness.
    #[test]
    fn every_message_is_acknowledged_except_an_acknowledgement() {
        let (mut session, _) = battery_session();
        session.open(T0);
        let _ = sent(&mut session);

        session.on_message(cem_handshake(), T0);
        let out = sent(&mut session);
        assert!(
            out.iter().any(
                |m| matches!(m, Message::ReceptionStatus(r) if r.status == ReceptionStatusValues::Ok)
            ),
            "{out:?}"
        );

        session.on_message(
            ReceptionStatus {
                subject_message_id: Id::generate(),
                status: ReceptionStatusValues::Ok,
                diagnostic_label: None,
            }
            .into(),
            T0,
        );
        assert!(
            sent(&mut session).is_empty(),
            "acknowledging an acknowledgement never terminates"
        );
    }

    /// A CEM that selects a control type this resource does not offer is
    /// refused, and may choose again: the session stays up.
    #[test]
    fn a_control_type_nobody_offered_is_refused_and_the_manager_may_choose_again() {
        let (mut session, _) = battery_session();
        session.open(T0);
        let _ = sent(&mut session);
        session.on_message(cem_handshake(), T0);
        session.on_message(
            HandshakeResponse::builder()
                .selected_protocol_version(version())
                .build()
                .into(),
            T0,
        );
        let _ = sent(&mut session);

        session.on_message(
            SelectControlType {
                control_type: ControlType::PowerProfileBasedControl,
                message_id: Id::generate(),
            }
            .into(),
            T0,
        );
        assert_eq!(*session.state(), SessionState::Connected);
        let out = sent(&mut session);
        assert!(
            out.iter().any(|m| matches!(m, Message::ReceptionStatus(r)
                if r.status == ReceptionStatusValues::InvalidContent
                && r.diagnostic_label.as_ref().is_some_and(|l| l.contains("S2-RMD-001")))),
            "the refusal says which rule it broke: {out:?}"
        );
        assert!(
            session
                .drain()
                .iter()
                .any(|e| matches!(e, SessionEvent::Refused { .. })),
            "the household sees the refusal too"
        );

        session.on_message(
            SelectControlType {
                control_type: ControlType::FillRateBasedControl,
                message_id: Id::generate(),
            }
            .into(),
            T0,
        );
        assert_eq!(
            *session.state(),
            SessionState::ControlTypeSelected(ControlType::FillRateBasedControl)
        );
    }

    /// A version the RM never offered ends the session rather than being
    /// guessed at.
    #[test]
    fn a_version_that_was_never_offered_is_refused() {
        let (mut session, _) = battery_session();
        session.open(T0);
        let _ = sent(&mut session);
        session.on_message(cem_handshake(), T0);
        session.on_message(
            HandshakeResponse::builder()
                .selected_protocol_version(s2_kit::types::ProtocolVersion::new("9.9.9"))
                .build()
                .into(),
            T0,
        );
        assert!(matches!(
            session.state(),
            SessionState::Closed(CloseReason::UnsupportedVersion { .. })
        ));
    }

    /// An instruction is answered **twice**, and the two answers are different
    /// questions.
    #[test]
    fn an_instruction_is_read_and_then_decided_on() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = session.drain();

        let id = Id::generate();
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.discharge,
                operation_mode_factor: 0.25,
                execution_time: utc(T0),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );

        let events = session.drain();
        assert_eq!(
            events,
            vec![SessionEvent::Instructed {
                asset: AssetId::new("battery").unwrap(),
                // One quarter of the way from −5 kW to zero.
                wanted: Instructed::Power(Power::from_kw(-3.75)),
                instruction: id,
            }]
        );

        let out = sent(&mut session);
        assert!(
            out.iter().any(|m| matches!(m, Message::ReceptionStatus(_))),
            "the wire is answered: {out:?}"
        );
        assert!(
            out.iter()
                .any(|m| matches!(m, Message::InstructionStatusUpdate(u)
                if u.instruction_id == id && u.status_type == InstructionStatus::Accepted)),
            "and so is the household: {out:?}"
        );
    }

    /// An instruction for later is carried out **later**.
    ///
    /// `execution_time` is "when to start; in the past means as soon as
    /// possible", so a time in the future is a schedule rather than a
    /// suggestion. A test that sets it to the session's own `now` cannot tell
    /// the two behaviours apart.
    #[test]
    fn an_instruction_for_later_is_not_carried_out_now() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = session.drain();

        let id = Id::generate();
        let later = T0 + time::Duration::hours(2);
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.discharge,
                operation_mode_factor: 0.5,
                execution_time: utc(later),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );

        assert_eq!(
            session.drain(),
            vec![],
            "an instruction two hours out must not move the battery now"
        );
        let out = sent(&mut session);
        assert!(
            out.iter()
                .any(|m| matches!(m, Message::InstructionStatusUpdate(u)
                if u.instruction_id == id && u.status_type == InstructionStatus::Accepted)),
            "…and it is still accepted, because it is a perfectly good instruction: {out:?}"
        );
    }

    /// …and it *is* carried out when its moment comes.
    ///
    /// The other half, without which the fix above is indistinguishable from
    /// dropping the instruction on the floor.
    #[test]
    fn an_instruction_for_later_is_carried_out_then() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = session.drain();

        let id = Id::generate();
        let later = T0 + time::Duration::hours(2);
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.discharge,
                operation_mode_factor: 0.5,
                execution_time: utc(later),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );
        assert_eq!(session.scheduled(), 1);
        let _ = session.drain();
        let _ = sent(&mut session);

        // A minute early is still early.
        session.on_timeout(later - time::Duration::minutes(1));
        assert_eq!(acted(&mut session), vec![]);

        session.on_timeout(later);
        assert_eq!(
            session.drain(),
            vec![SessionEvent::Instructed {
                asset: AssetId::new("battery").unwrap(),
                wanted: Instructed::Power(Power::from_kw(-2.5)),
                instruction: id,
            }]
        );
        assert_eq!(session.scheduled(), 0, "and it is not carried out twice");
        let out = sent(&mut session);
        assert!(
            out.iter()
                .any(|m| matches!(m, Message::InstructionStatusUpdate(u)
                if u.instruction_id == id && u.status_type == InstructionStatus::Started)),
            "`Started` is the status S2 has for exactly this moment: {out:?}"
        );
    }

    /// A manager that hands the resource back is heard.
    ///
    /// `NO_SELECTION` is a **state**, not a capability: "to be used if no
    /// control type is or has been selected". Read as an unoffered control type
    /// it would tear the session down at selection time; answered `OK` and
    /// ignored on an active one, it would leave a household obeying a manager
    /// that has stopped asking, at a rank *above its own plan*.
    #[test]
    fn a_manager_that_selects_no_control_type_hands_the_resource_back() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let later = T0 + time::Duration::hours(2);
        session.on_message(
            frbc::Instruction {
                id: Id::generate(),
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.discharge,
                operation_mode_factor: 1.0,
                execution_time: utc(later),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );
        assert_eq!(session.scheduled(), 1);
        let _ = session.drain();
        let _ = sent(&mut session);

        session.on_message(
            SelectControlType::builder()
                .control_type(ControlType::NoSelection)
                .build()
                .into(),
            T0,
        );

        assert!(
            session.drain().contains(&SessionEvent::Released),
            "the arbiter has to be told, or the hold outlives the manager"
        );
        assert_eq!(session.scheduled(), 0, "and the schedule goes with it");
        assert!(
            !matches!(session.state(), SessionState::Closed(_)),
            "the connection stays up: a manager that is not driving may still \
             want the measurements S2 keeps flowing"
        );
        session.on_timeout(later);
        assert_eq!(
            acted(&mut session),
            vec![],
            "nothing it was holding moves the household afterwards"
        );

        // …and it can pick the resource up again without reconnecting.
        session.on_message(
            SelectControlType::builder()
                .control_type(ControlType::FillRateBasedControl)
                .build()
                .into(),
            T0,
        );
        assert!(
            session
                .drain()
                .contains(&SessionEvent::Ready(ControlType::FillRateBasedControl)),
            "selecting again is how a manager comes back"
        );
    }

    /// A manager may withdraw an instruction it has not had carried out yet.
    ///
    /// Only load-bearing since instructions started waiting for their execution
    /// time: before that there was never anything to revoke, so `RevokeObject`
    /// fell through the catch-all and a manager that scheduled a discharge for
    /// the evening and thought better of it was ignored.
    #[test]
    fn a_scheduled_instruction_can_be_withdrawn() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let id = Id::generate();
        let later = T0 + time::Duration::hours(2);
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.discharge,
                operation_mode_factor: 1.0,
                execution_time: utc(later),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );
        assert_eq!(session.scheduled(), 1);
        let _ = session.drain();
        let _ = sent(&mut session);

        session.on_message(
            RevokeObject::builder()
                .object_type(RevokableObjects::FrbcInstruction)
                .object_id(id)
                .build()
                .into(),
            T0,
        );
        assert_eq!(session.scheduled(), 0);
        let out = sent(&mut session);
        assert!(
            out.iter()
                .any(|m| matches!(m, Message::InstructionStatusUpdate(u)
                if u.instruction_id == id && u.status_type == InstructionStatus::Revoked)),
            "`Revoked` is the status S2 has for this: {out:?}"
        );

        session.on_timeout(later);
        assert_eq!(
            acted(&mut session),
            vec![],
            "and a withdrawn instruction does not move the household afterwards"
        );
    }

    /// A manager that has lost track of what it sent must not exhaust the box.
    #[test]
    fn a_schedule_is_bounded_and_the_refusal_is_told_to_the_manager() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let instruct = |session: &mut Session, n: i64| -> Id {
            let id = Id::generate();
            session.on_message(
                frbc::Instruction {
                    id,
                    message_id: Id::generate(),
                    actuator_id: description.actuator,
                    operation_mode: description.charge,
                    operation_mode_factor: 1.0,
                    execution_time: utc(T0 + time::Duration::minutes(15 * n)),
                    abnormal_condition: false,
                }
                .into(),
                T0,
            );
            id
        };
        for n in 1..=i64::try_from(MAX_PENDING).unwrap() {
            let _ = instruct(&mut session, n);
        }
        assert_eq!(session.scheduled(), MAX_PENDING);
        let _ = sent(&mut session);

        let refused = instruct(&mut session, 9_999);
        assert_eq!(session.scheduled(), MAX_PENDING, "the queue held");
        let out = sent(&mut session);
        assert!(
            out.iter()
                .any(|m| matches!(m, Message::InstructionStatusUpdate(u)
                if u.instruction_id == refused && u.status_type == InstructionStatus::Rejected)),
            "a dropped instruction the manager was not told about is a manager \
             planning against a household that is quietly not listening: {out:?}"
        );
    }

    /// What became of an instruction reaches the CEM, and only while the session
    /// is up.
    ///
    /// Acceptance says the household intends to carry an instruction out, this
    /// says whether it did. A CEM planning against a resource whose instructions
    /// all end `ABORTED` is planning against a household that is quietly refusing.
    #[test]
    fn what_became_of_an_instruction_is_reported_while_the_session_is_up() {
        let (mut session, description) = battery_session();
        let id = Id::generate();

        // Before the handshake there is nobody to tell, and the message must not
        // queue up waiting for one: a status update about an instruction the
        // peer never sent is a protocol error at the far end.
        let fresh = {
            let (mut s, _) = battery_session();
            s.instruction_became(id, InstructionStatus::Started, T0);
            sent(&mut s)
        };
        assert!(
            fresh.is_empty(),
            "nothing is queued for a peer that is not there: {fresh:?}"
        );

        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = sent(&mut session);

        // Due at once, so s2-kit answers `STARTED`; the household adds the rest.
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.charge,
                operation_mode_factor: 1.0,
                execution_time: utc(T0),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );
        session.instruction_became(id, InstructionStatus::Aborted, T0);
        let out = sent(&mut session);
        let updates: Vec<_> = out
            .iter()
            .filter_map(|m| match m {
                Message::InstructionStatusUpdate(u) if u.instruction_id == id => {
                    Some(u.status_type)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            updates,
            vec![
                InstructionStatus::Accepted,
                InstructionStatus::Started,
                InstructionStatus::Aborted
            ],
            "all, in order, and about the instruction they name: {out:?}"
        );
    }

    /// An instruction naming somebody else's actuator is refused on both
    /// channels, and the refusal reaches the box as an event.
    ///
    /// A CEM that keeps addressing an actuator this household does not have is a
    /// commissioning fault, and it is invisible from its own side because it is
    /// being answered politely every time.
    #[test]
    fn an_instruction_for_another_actuator_is_refused_and_reported() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = session.drain();

        let id = Id::generate();
        session.on_message(
            frbc::Instruction {
                id,
                message_id: Id::generate(),
                actuator_id: Id::generate(),
                operation_mode: description.charge,
                operation_mode_factor: 1.0,
                execution_time: utc(T0),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );

        let events = session.drain();
        assert!(
            matches!(events.as_slice(), [SessionEvent::Refused { reason, .. }] if reason.contains("S2-FRBC-003")),
            "{events:?}"
        );
        let out = sent(&mut session);
        assert!(
            out.iter().any(|m| matches!(m, Message::ReceptionStatus(r)
                if r.status == ReceptionStatusValues::InvalidContent)),
            "refused on the wire: {out:?}"
        );
        assert!(
            !out.iter().any(
                |m| matches!(m, Message::InstructionStatusUpdate(u) if u.instruction_id == id)
            ),
            "an instruction that was never read has no decision to report: {out:?}"
        );
    }

    /// An envelope nothing could follow is refused on the wire, not accepted
    /// and then silently dropped by the control loop.
    #[test]
    fn an_envelope_that_is_not_exact_is_refused_not_accepted() {
        let pv = ems_core::asset::PvArray {
            meta: battery().meta,
            kwp_dc: Power::from_kw(9.8),
            ac_nominal: Power::from_kw(8.0),
            tilt_deg: 35.0,
            azimuth_deg: 180.0,
            para9: ems_core::asset::Para9Status::default(),
        };
        let constraints = crate::describe_pv(&pv, T0);
        let asset = Asset::Pv(pv.clone());
        let mut session = Session::new(
            pv.meta.id.clone(),
            resource_manager_details(&asset, PhaseMode::Three, false),
            Offer::Envelope(Box::new(constraints.clone())),
            Ratings::draws(Power::ZERO),
        );
        let _ = negotiate(&mut session, ControlType::PowerEnvelopeBasedControl);
        assert_eq!(
            session.drain(),
            [SessionEvent::Ready(ControlType::PowerEnvelopeBasedControl)],
            "the description itself is valid and was sent"
        );

        let instruction = |lower: f64| pebc::Instruction {
            message_id: Id::generate(),
            id: Id::generate(),
            execution_time: utc(T0),
            abnormal_condition: false,
            power_constraints_id: constraints.id,
            power_envelopes: vec![pebc::PowerEnvelope {
                id: Id::generate(),
                commodity_quantity:
                    s2_kit::types::common::CommodityQuantity::ElectricPower3PhaseSymmetric,
                power_envelope_elements: vec![pebc::PowerEnvelopeElement::new(
                    s2_kit::types::Duration::from_secs(900),
                    lower,
                    0.0,
                )],
            }],
        };

        session.on_message(instruction(-4_000.0).into(), T0);
        let events = session.drain();
        assert!(
            matches!(events.as_slice(), [SessionEvent::Instructed { .. }]),
            "a whole-watt envelope is followed: {events:?}"
        );

        session.on_message(instruction(-4_000.5).into(), T0);
        let events = session.drain();
        assert!(
            matches!(events.as_slice(), [SessionEvent::Refused { reason, .. }] if reason.contains("not exact")),
            "{events:?}"
        );
        assert!(
            sent(&mut session)
                .iter()
                .any(|m| matches!(m, Message::ReceptionStatus(r)
                if r.status == ReceptionStatusValues::InvalidContent)),
            "refused on the wire"
        );
    }

    /// A status says the same thing the power measurement beside it does.
    ///
    /// The inverse of `instruct`, and it has to be exact: a CEM reconciles the
    /// two, and two arithmetics for one fact is how it stops being able to.
    #[test]
    fn a_status_and_the_measurement_beside_it_agree() {
        let (mut session, description) = battery_session();
        let _ = negotiate(&mut session, ControlType::FillRateBasedControl);
        let _ = sent(&mut session);

        session.report(
            &Report {
                power: Some(Power::from_kw(-3.75)),
                fill: Some(6.4),
            },
            T0,
        );
        let out = sent(&mut session);

        let measured = out.iter().find_map(|m| match m {
            Message::PowerMeasurement(p) => p.values.first().map(|v| v.value),
            _ => None,
        });
        assert_eq!(measured, Some(-3750.0));

        let status = out.iter().find_map(|m| match m {
            Message::FrbcActuatorStatus(s) => Some(s),
            _ => None,
        });
        let status = status.expect("an actuator status");
        assert_eq!(status.active_operation_mode_id, description.discharge);
        assert!((status.operation_mode_factor - 0.25).abs() < 1e-9);

        assert!(
            out.iter()
                .any(|m| matches!(m, Message::FrbcStorageStatus(s) if (s.present_fill_level - 6.4).abs() < 1e-9)),
            "a store owes its fill level: {out:?}"
        );
    }

    /// A status before the CEM has chosen a control type is not sent.
    ///
    /// It would be a message about a description the manager has not been sent.
    #[test]
    fn nothing_is_reported_before_a_control_type_is_chosen() {
        let (mut session, _) = battery_session();
        session.open(T0);
        let _ = sent(&mut session);
        session.report(
            &Report {
                power: Some(Power::from_kw(1.0)),
                fill: Some(5.0),
            },
            T0,
        );
        assert_eq!(sent(&mut session), []);
    }

    /// An SG Ready state is **told**, not inferred.
    ///
    /// Two of its states can draw the same kilowatt and mean different things to
    /// the unit, so only whoever closed the contacts knows which one it is in.
    #[test]
    fn a_contact_state_is_reported_by_whoever_closed_the_contacts() {
        let hp = HeatPump {
            meta: AssetMeta::new(
                AssetId::new("waermepumpe").unwrap(),
                CircuitId::new("main").unwrap(),
                PhaseConnection::Three,
                Power::from_kw(3.0),
            )
            .with_capabilities(Capabilities::MEASURE | Capabilities::SET_MODE),
            electrical_nominal: Power::from_kw(3.0),
            heating_rod: None,
            cooling_electrical: None,
            control: HeatPumpControl::SgReady,
            modulating: false,
            comfort_min_c: 20.0,
            comfort_max_c: 23.0,
            cop: ems_core::prelude::CopCurve::air_source(),
        };
        let description = describe_heat_pump(&hp, Power::from_kw(22.0), T0);
        let asset = Asset::HeatPump(hp.clone());
        let mut session = Session::new(
            hp.meta.id.clone(),
            resource_manager_details(&asset, PhaseMode::Three, false),
            Offer::HeatPump(Box::new(description.clone())),
            Ratings::draws(hp.electrical_nominal),
        );
        let _ = negotiate(&mut session, ControlType::OperationModeBasedControl);
        let _ = sent(&mut session);

        // A measurement alone says nothing about which state it is in.
        session.report(
            &Report {
                power: Some(Power::from_kw(3.0)),
                fill: None,
            },
            T0,
        );
        let measured = sent(&mut session);
        assert!(
            !measured.iter().any(|m| matches!(m, Message::OmbcStatus(_))),
            "a power cannot be inverted into a contact position: {measured:?}"
        );

        session.in_mode(SgReadyState::Boost, T0);
        let out = sent(&mut session);
        let status = out
            .iter()
            .find_map(|m| match m {
                Message::OmbcStatus(s) => Some(s),
                _ => None,
            })
            .expect("a status once somebody says which state it is");
        assert_eq!(
            description.state_of(&status.active_operation_mode_id),
            Some(SgReadyState::Boost)
        );
    }

    /// An appliance waiting is a status a CEM has to be sent.
    ///
    /// It is the boring case and the one an implementation forgets: a manager
    /// cannot schedule a dishwasher it has not been told is waiting.
    #[test]
    fn an_appliance_says_it_is_waiting_and_then_that_it_is_running() {
        use ems_core::asset::{FlexibleLoad, LoadKind, Programme};
        let programme = Programme::from_steps([Power::from_kw(2.0), Power::from_kw(0.4)]);
        let load = FlexibleLoad {
            meta: AssetMeta::new(
                AssetId::new("spuelmaschine").unwrap(),
                CircuitId::new("main").unwrap(),
                PhaseConnection::Single {
                    phase: ems_core::prelude::Phase::L1,
                },
                Power::from_kw(2.0),
            )
            .with_capabilities(Capabilities::MEASURE),
            nominal: Power::from_kw(2.0),
            kind: LoadKind::Shiftable(programme.clone()),
        };
        let description = crate::describe::describe_programme(
            &load,
            &programme,
            T0,
            T0 + time::Duration::hours(8),
        );
        let asset = Asset::Load(load.clone());
        let mut session = Session::new(
            load.meta.id.clone(),
            resource_manager_details(&asset, PhaseMode::Single, false),
            Offer::Programme(Box::new(description.clone())),
            Ratings::draws(programme.peak()),
        );
        let _ = negotiate(&mut session, ControlType::PowerProfileBasedControl);
        let _ = sent(&mut session);

        // A power measurement says nothing about a sequence: a dishwasher is
        // not half on.
        session.report(
            &Report {
                power: Some(Power::from_kw(2.0)),
                fill: None,
            },
            T0,
        );
        let measured = sent(&mut session);
        assert!(
            !measured
                .iter()
                .any(|m| matches!(m, Message::PpbcPowerProfileStatus(_))),
            "{measured:?}"
        );

        session.programme_is(ppbc::PowerSequenceStatus::NotScheduled, None, T0);
        let waiting = sent(&mut session);
        let status = waiting
            .iter()
            .find_map(|m| match m {
                Message::PpbcPowerProfileStatus(s) => s.sequence_container_status.first(),
                _ => None,
            })
            .expect("a profile status");
        assert_eq!(status.status, ppbc::PowerSequenceStatus::NotScheduled);
        assert_eq!(
            status.selected_sequence_id, None,
            "nothing is selected until something is scheduled"
        );
        assert_eq!(status.sequence_container_id, description.container);

        // A running programme says how far in it is (`S2-PPBC-005`); one that
        // does not is this side's bug, reported here rather than sent.
        session.programme_is(ppbc::PowerSequenceStatus::Executing, None, T0);
        assert_eq!(sent(&mut session), Vec::<Message>::new());
        assert!(
            session
                .drain()
                .iter()
                .any(|e| matches!(e, SessionEvent::Noted(n) if n.contains("S2-PPBC-005")))
        );

        let ten_minutes = s2_kit::types::Duration::from_secs(600);
        session.programme_is(ppbc::PowerSequenceStatus::Executing, Some(ten_minutes), T0);
        let running = sent(&mut session);
        let status = running
            .iter()
            .find_map(|m| match m {
                Message::PpbcPowerProfileStatus(s) => s.sequence_container_status.first(),
                _ => None,
            })
            .expect("a profile status");
        assert_eq!(
            status.selected_sequence_id.as_ref(),
            Some(&description.sequence),
            "a running appliance names the sequence it is running"
        );
    }

    /// A message out of order ends the session rather than being read under a
    /// schema version nobody agreed.
    #[test]
    fn a_message_before_the_handshake_ends_the_session() {
        let (mut session, _) = battery_session();
        session.open(T0);
        let _ = sent(&mut session);
        session.on_message(
            SelectControlType {
                control_type: ControlType::FillRateBasedControl,
                message_id: Id::generate(),
            }
            .into(),
            T0,
        );
        assert!(matches!(
            session.state(),
            SessionState::Closed(CloseReason::ProtocolError(_))
        ));
    }

    /// Everything a session puts on the wire survives the standard's own schema.
    ///
    /// The same assertion `SiteDescription::messages` earns: a message that
    /// cannot be serialised is a message that cannot be sent, and round-tripping
    /// checks the whole module against the schema for the price of one test.
    #[test]
    fn every_message_a_session_sends_round_trips_through_json() {
        let (mut session, description) = battery_session();
        let mut out = negotiate(&mut session, ControlType::FillRateBasedControl);
        session.report(
            &Report {
                power: Some(Power::from_kw(2.0)),
                fill: Some(7.5),
            },
            T0,
        );
        session.on_message(
            frbc::Instruction {
                id: Id::generate(),
                message_id: Id::generate(),
                actuator_id: description.actuator,
                operation_mode: description.charge,
                operation_mode_factor: 0.4,
                execution_time: utc(T0),
                abnormal_condition: false,
            }
            .into(),
            T0,
        );
        out.extend(sent(&mut session));
        assert!(out.len() > 6, "there should be a conversation here");
        for message in out {
            let json = serde_json::to_string(&message).expect("every S2 message serialises");
            let back: Message = serde_json::from_str(&json).expect("and comes back");
            assert_eq!(back, message);
        }
    }
}
