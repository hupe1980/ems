//! Modbus TCP requests and replies, built and checked by `modbus-kit`.
//!
//! ```text
//! ┌──────────────┬──────────────┬────────┬──────┬─────────────┐
//! │ transaction  │ protocol (0) │ length │ unit │ PDU         │
//! │ 2 bytes      │ 2 bytes      │ 2      │ 1    │ length − 1  │
//! └──────────────┴──────────────┴────────┴──────┴─────────────┘
//! ```
//!
//! The bytes are `modbus-kit`'s: a sans-I/O codec checked against every example
//! of the Modbus specification and fuzzed for panics. What stays here is what a
//! driver needs on top of it: an owned request it can keep while the answer is
//! on its way, and a reply decoded **against that request**.
//!
//! # A request that would be altered is refused
//!
//! A [`Request`] exists only when it is valid: a read of 1–125 registers, a
//! write of 1–123, no range past address 65535. This module used to shorten a
//! read that asked for more and to saturate a write's byte count, so the device
//! received a different request from the one the driver made — for a setpoint
//! write, half a value or a misaligned one. Now the driver gets an error that
//! names the function, the count and the limit, and nothing reaches the wire.
//!
//! # A reply is matched, not assumed
//!
//! [`decode`] takes the request that is outstanding. A reply to another
//! transaction (a late answer to a request that timed out) or from another unit
//! behind a gateway is [`Decoded::Discarded`], never the answer; a reply whose
//! function, byte count or write echo does not fit the request is
//! [`FrameError::Protocol`].
//!
//! There is no socket, no retry and no timeout here: those are decisions, and
//! decisions live one layer up where they can be tested against a clock that
//! does not tick by itself.

use core::fmt;

use modbus_kit::pdu::{MAX_PDU, MAX_READ_REGISTERS, MAX_WRITE_REGISTERS};
use modbus_kit::{InvalidRequest, ProtocolError, UnitId, tcp};

/// The function codes this driver uses.
///
/// SunSpec lives in holding registers, so `0x03` reads and `0x10` writes.
/// `0x04` reads the **input** register space, which is where most vendors put
/// their sensors — a heat pump's room and flow temperatures among them — and
/// which nothing in SunSpec ever touches.
///
/// Which space a value lives in is declared and never guessed: the two are
/// separately addressed, so reading the wrong one returns plausible numbers
/// from somewhere else in the map, which is worse than an error.
pub mod function {
    /// Read holding registers.
    pub const READ_HOLDING: u8 = 0x03;
    /// Read input registers.
    pub const READ_INPUT: u8 = 0x04;
    /// Write multiple holding registers.
    pub const WRITE_MULTIPLE: u8 = 0x10;
}

/// Which register space a read addresses.
///
/// Declared rather than discovered. A device that implements both keeps
/// different values at the same number in each, and a driver that tried one and
/// fell back to the other would report whichever answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Space {
    /// Read/write registers — where SunSpec lives.
    #[default]
    Holding,
    /// Read-only registers — where most vendors put their sensors.
    Input,
}

impl Space {
    /// The function code that reads it.
    #[must_use]
    pub const fn function(self) -> u8 {
        match self {
            Self::Holding => function::READ_HOLDING,
            Self::Input => function::READ_INPUT,
        }
    }
}

/// The most registers a single read may ask for.
///
/// A response carries its byte count in one byte, so 125 registers is the
/// largest read that can be described. A SunSpec model longer than that is read
/// in several passes; the driver plans the passes, the frame never shortens one.
pub const MAX_REGISTERS_PER_READ: u16 = MAX_READ_REGISTERS;

/// The most registers a single write may carry: 123, so that the request fits
/// the 253-byte protocol data unit.
pub const MAX_REGISTERS_PER_WRITE: u16 = MAX_WRITE_REGISTERS;

/// Why a request could not be built or a reply could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// The request breaks the specification: a count or range out of bounds.
    /// The message names the function, the count and the limit.
    #[error("{0}")]
    Invalid(InvalidRequest),
    /// The header says this is not Modbus TCP.
    #[error("protocol identifier {0} is not Modbus TCP")]
    NotModbus(u16),
    /// The length field is impossible, so no frame boundary can be found any
    /// more: the stream has to be dropped.
    #[error("declared length {0} is not a frame")]
    BadLength(u16),
    /// The answer to the outstanding request breaks the protocol: the wrong
    /// function, a byte count that disagrees with the quantity asked for, or a
    /// write acknowledgement that does not echo the write.
    #[error("{0}")]
    Protocol(ProtocolError),
    /// Bytes arrived on a serial line, but not this request's answer: a bad
    /// CRC or noise points at the baud rate, parity or wiring, another unit at
    /// the address.
    #[error("not the answer: {0}")]
    NotTheAnswer(modbus_kit::client::Discard),
    /// The bytes are not the shape this driver can use.
    #[error("malformed {0}")]
    Malformed(&'static str),
}

/// One decoded response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// Unit identifier echoed in the MBAP header.
    pub unit: u8,
    /// Function code, without the exception bit.
    pub function: u8,
    /// The transaction identifier the request carried.
    pub transaction: u16,
    /// What came back.
    pub body: ResponseBody,
}

/// The part of a response that differs by function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseBody {
    /// Register values, in the order they were asked for.
    Registers(Vec<u16>),
    /// A write was accepted.
    WriteAccepted {
        /// The first register written.
        address: u16,
        /// How many.
        count: u16,
    },
    /// The device refused.
    ///
    /// An answer, not a broken frame: a `0x02` (illegal data address) while
    /// walking the SunSpec model chain is the ordinary way a device says "that
    /// is the end of the list", and a driver that could not tell it from a
    /// `0x04` (device failure) would either give up early or hammer a broken
    /// inverter for ever.
    Exception {
        /// The function that failed.
        function: u8,
        /// Why.
        code: u8,
    },
}

/// A valid request, with the bytes that carry it.
///
/// Built only by [`Request::read`] and [`Request::write`], which refuse what
/// the specification does not allow; so a `Request` that exists can be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    transaction: u16,
    unit: u8,
    body: RequestBody,
    adu: Vec<u8>,
}

/// What a request asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestBody {
    /// Read `count` registers from `address` in `space`.
    Read {
        /// Which register space.
        space: Space,
        /// The first register.
        address: u16,
        /// How many: 1 to [`MAX_REGISTERS_PER_READ`].
        count: u16,
    },
    /// Write `values` starting at `address`.
    Write {
        /// The first register.
        address: u16,
        /// What to put there: 1 to [`MAX_REGISTERS_PER_WRITE`] values.
        values: Vec<u16>,
    },
}

impl RequestBody {
    fn kit(&self) -> Result<modbus_kit::Request<'_>, InvalidRequest> {
        match self {
            Self::Read {
                space: Space::Holding,
                address,
                count,
            } => modbus_kit::Request::read_holding_registers(*address, *count),
            Self::Read {
                space: Space::Input,
                address,
                count,
            } => modbus_kit::Request::read_input_registers(*address, *count),
            Self::Write { address, values } => {
                modbus_kit::Request::write_multiple_registers(*address, values.as_slice())
            }
        }
    }
}

impl Request {
    /// Read `count` registers from `address` in `space`.
    ///
    /// # Errors
    /// [`FrameError::Invalid`] for a count outside 1–125 or a range past
    /// address 65535.
    pub fn read(
        transaction: u16,
        unit: u8,
        space: Space,
        address: u16,
        count: u16,
    ) -> Result<Self, FrameError> {
        Self::build(
            transaction,
            unit,
            RequestBody::Read {
                space,
                address,
                count,
            },
        )
    }

    /// Write `values` to the holding registers from `address`.
    ///
    /// # Errors
    /// [`FrameError::Invalid`] for 0 or more than 123 values, or a range past
    /// address 65535.
    pub fn write(
        transaction: u16,
        unit: u8,
        address: u16,
        values: &[u16],
    ) -> Result<Self, FrameError> {
        Self::build(
            transaction,
            unit,
            RequestBody::Write {
                address,
                values: values.to_vec(),
            },
        )
    }

    fn build(transaction: u16, unit: u8, body: RequestBody) -> Result<Self, FrameError> {
        let mut pdu = [0; MAX_PDU];
        let len = body
            .kit()
            .map_err(FrameError::Invalid)?
            .encode(&mut pdu)
            .map_err(encode_error)?;
        let mut adu = [0; tcp::MAX_ADU];
        let n = tcp::encode(
            transaction,
            UnitId(unit),
            pdu.get(..len).unwrap_or(&[]),
            &mut adu,
        )
        .map_err(encode_error)?;
        Ok(Self {
            transaction,
            unit,
            body,
            adu: adu.get(..n).unwrap_or(&[]).to_vec(),
        })
    }

    /// The transaction identifier the reply must carry.
    #[must_use]
    pub const fn transaction(&self) -> u16 {
        self.transaction
    }

    /// Which device behind the gateway.
    #[must_use]
    pub const fn unit(&self) -> u8 {
        self.unit
    }

    /// What it asks for.
    #[must_use]
    pub const fn body(&self) -> &RequestBody {
        &self.body
    }

    /// The Modbus TCP frame that carries it.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.adu
    }

    /// The Modbus TCP frame, owned.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.adu.clone()
    }
}

fn encode_error(error: modbus_kit::pdu::EncodeError) -> FrameError {
    match error {
        modbus_kit::pdu::EncodeError::Invalid(e) => FrameError::Invalid(e),
        _ => FrameError::Malformed("a request that does not fit one frame"),
    }
}

/// Why bytes that were a whole frame were not the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discard {
    /// Nothing is outstanding: a reply nobody waits for.
    NotAwaiting,
    /// Another transaction: a late answer to an abandoned request, or one the
    /// driver never sent.
    Transaction(u16),
    /// The right transaction from another unit behind the same gateway.
    Unit(u8),
}

/// What [`decode`] made of the bytes at the front of a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// Not a whole frame yet: read more, then call again with all of it.
    NeedMore,
    /// The answer to the outstanding request, and how many bytes it took.
    Reply(Response, usize),
    /// A whole frame that is not the answer; drop this many bytes and go on.
    Discarded(usize, Discard),
}

/// Take one frame off the front of `buffer` and match it to `sent`, the
/// request that is outstanding.
///
/// A TCP read is not a message boundary: a gateway may split a reply or
/// coalesce two, so the caller keeps whatever follows the bytes consumed.
///
/// # Errors
/// [`FrameError::NotModbus`] or [`FrameError::BadLength`] when the stream is
/// no longer framed and has to be dropped; [`FrameError::Protocol`] when the
/// answer to `sent` breaks the protocol.
pub fn decode(buffer: &[u8], sent: Option<&Request>) -> Result<Decoded, FrameError> {
    let (header, pdu, consumed) = match tcp::decode(buffer) {
        tcp::Frame::NeedMore => return Ok(Decoded::NeedMore),
        tcp::Frame::Broken { length } => return Err(FrameError::BadLength(length)),
        tcp::Frame::Frame {
            header,
            pdu,
            consumed,
        } => (header, pdu, consumed),
    };
    if header.protocol != 0 {
        return Err(FrameError::NotModbus(header.protocol));
    }
    let Some(sent) = sent else {
        return Ok(Decoded::Discarded(consumed, Discard::NotAwaiting));
    };
    if header.transaction != sent.transaction {
        return Ok(Decoded::Discarded(
            consumed,
            Discard::Transaction(header.transaction),
        ));
    }
    if header.unit.0 != sent.unit {
        return Ok(Decoded::Discarded(consumed, Discard::Unit(header.unit.0)));
    }
    let request = sent.body.kit().map_err(FrameError::Invalid)?;
    let function = request.function().0;
    let body = match modbus_kit::Response::decode(pdu, &request) {
        Err(error) => return Err(FrameError::Protocol(error)),
        Ok(Err(exception)) => ResponseBody::Exception {
            function,
            code: exception.code(),
        },
        Ok(Ok(response)) => match response {
            modbus_kit::Response::WriteMultipleRegisters { address, count } => {
                ResponseBody::WriteAccepted { address, count }
            }
            other => match other.registers() {
                Some(words) => ResponseBody::Registers(words.iter().collect()),
                None => return Err(FrameError::Malformed("a reply this driver never asks for")),
            },
        },
    };
    Ok(Decoded::Reply(
        Response {
            unit: sent.unit,
            function,
            transaction: sent.transaction,
            body,
        },
        consumed,
    ))
}

/// One driver's side of a Modbus TCP stream: the bytes not yet framed and the
/// requests on the wire.
///
/// A reply is matched to the request that was **sent** with its transaction,
/// not to the one most recently queued: a driver may queue its next read while
/// an answer is still arriving, and the register driver may have a write and a
/// read out at once. At most [`Wire::OUTSTANDING`] are remembered; an older one
/// is forgotten, and a reply to it is discarded like any other stale answer.
#[derive(Debug, Default)]
pub(crate) struct Wire {
    inbox: Vec<u8>,
    in_flight: Vec<Request>,
}

impl Wire {
    /// How many sent requests a reply can still be matched to.
    pub(crate) const OUTSTANDING: usize = 4;

    /// The bytes for `request`, which a reply may now answer.
    pub(crate) fn send(&mut self, request: Request) -> Vec<u8> {
        let bytes = request.encode();
        if self.in_flight.len() == Self::OUTSTANDING {
            self.in_flight.remove(0);
        }
        self.in_flight.push(request);
        bytes
    }

    /// Every answer `bytes` completes, in order. Frames that answer nothing
    /// sent are dropped.
    ///
    /// # Errors
    /// The stream is no longer framed, or an answer broke the protocol. The
    /// inbox is cleared: keeping the rest would decode rubbish at an offset.
    pub(crate) fn receive(&mut self, bytes: &[u8]) -> Result<Vec<Response>, FrameError> {
        self.inbox.extend_from_slice(bytes);
        let mut answers = Vec::new();
        loop {
            let sent = match tcp::decode(&self.inbox) {
                tcp::Frame::Frame { header, .. } => self
                    .in_flight
                    .iter()
                    .position(|r| r.transaction == header.transaction),
                _ => None,
            };
            match decode(&self.inbox, sent.and_then(|i| self.in_flight.get(i))) {
                Ok(Decoded::NeedMore) => return Ok(answers),
                Ok(Decoded::Discarded(used, _)) => {
                    self.inbox.drain(..used);
                }
                Ok(Decoded::Reply(response, used)) => {
                    self.inbox.drain(..used);
                    if let Some(i) = sent {
                        self.in_flight.remove(i);
                    }
                    answers.push(response);
                }
                Err(error) => {
                    self.reset();
                    return Err(error);
                }
            }
        }
    }

    /// Forget the stream: a new connection starts at a frame boundary.
    pub(crate) fn reset(&mut self) {
        self.inbox.clear();
        self.in_flight.clear();
    }
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.body {
            RequestBody::Read {
                space,
                address,
                count,
            } => {
                let space = match space {
                    Space::Holding => "holding",
                    Space::Input => "input",
                };
                write!(f, "read {count} {space} registers from {address}")
            }
            RequestBody::Write { address, values } => {
                write!(f, "write {} registers at {address}", values.len())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(transaction: u16, count: u16) -> Request {
        Request::read(transaction, 1, Space::Holding, 40_000, count).unwrap()
    }

    fn reply(decoded: Result<Decoded, FrameError>) -> (Response, usize) {
        match decoded {
            Ok(Decoded::Reply(response, used)) => (response, used),
            other => panic!("expected a reply, got {other:?}"),
        }
    }

    #[test]
    fn a_read_round_trips_through_the_wire() {
        let request = Request::read(7, 1, Space::Holding, 40_000, 2).unwrap();
        assert_eq!(
            request.encode(),
            vec![0, 7, 0, 0, 0, 6, 1, 0x03, 0x9c, 0x40, 0x00, 0x02]
        );

        let answer = [0, 7, 0, 0, 0, 7, 1, 0x03, 4, 0x53, 0x75, 0x6e, 0x53];
        let (response, used) = reply(decode(&answer, Some(&request)));
        assert_eq!(used, answer.len());
        assert_eq!(response.transaction, 7);
        assert_eq!(
            response.body,
            ResponseBody::Registers(vec![0x5375, 0x6e53]),
            "\"SunS\", which is how a SunSpec device says hello"
        );
    }

    // SR-202: a request the wire cannot carry unaltered is never built.
    #[test]
    fn a_count_outside_the_specification_is_refused_rather_than_shortened() {
        for count in [0, MAX_REGISTERS_PER_READ + 1, u16::MAX] {
            let error = Request::read(1, 1, Space::Holding, 0, count).unwrap_err();
            assert!(matches!(error, FrameError::Invalid(_)), "{count}: {error}");
        }
        assert_eq!(
            Request::read(1, 1, Space::Input, 0, 126)
                .unwrap_err()
                .to_string(),
            "read input registers (0x04): count 126 exceeds the maximum of 125"
        );
        for len in [0, usize::from(MAX_REGISTERS_PER_WRITE) + 1, 128, 300] {
            let values = vec![7; len];
            assert!(
                matches!(
                    Request::write(1, 1, 0, &values),
                    Err(FrameError::Invalid(_))
                ),
                "a write of {len}"
            );
        }
        // Past the end of the address space is refused for both directions.
        assert!(Request::read(1, 1, Space::Holding, u16::MAX, 2).is_err());
        assert!(Request::write(1, 1, u16::MAX, &[1, 2]).is_err());
    }

    // SR-202: at the limit, the frame carries exactly what was asked.
    #[test]
    fn at_the_limit_the_frame_carries_exactly_the_count_asked_for() {
        let full = read(1, MAX_REGISTERS_PER_READ);
        assert_eq!(&full.bytes()[10..12], &125u16.to_be_bytes());

        let values: Vec<u16> = (0..MAX_REGISTERS_PER_WRITE).collect();
        let write = Request::write(2, 1, 100, &values).unwrap();
        let bytes = write.bytes();
        assert_eq!(&bytes[10..12], &123u16.to_be_bytes(), "register count");
        assert_eq!(bytes[12], 246, "byte count");
        assert_eq!(bytes.len(), 7 + 6 + 246);
    }

    #[test]
    fn a_partial_frame_is_not_an_error() {
        // A TCP read is not a message boundary. Treating a short buffer as a
        // fault is how a driver works on a desk and fails on a busy gateway.
        let request = read(7, 2);
        let whole = [0, 7, 0, 0, 0, 7, 1, 0x03, 4, 0x53, 0x75, 0x6e, 0x53];
        for cut in 0..whole.len() {
            assert_eq!(
                decode(&whole[..cut], Some(&request)),
                Ok(Decoded::NeedMore),
                "{cut} bytes is not yet a frame, and not yet an error either"
            );
        }
        reply(decode(&whole, Some(&request)));
    }

    #[test]
    fn two_answers_in_one_segment_are_both_read() {
        let one = [0, 1, 0, 0, 0, 5, 1, 0x03, 2, 0x00, 0x2a];
        let two = [0, 2, 0, 0, 0, 5, 1, 0x03, 2, 0x00, 0x2b];
        let mut buffer = one.to_vec();
        buffer.extend_from_slice(&two);

        let (first, used) = reply(decode(&buffer, Some(&read(1, 1))));
        assert_eq!(first.transaction, 1);
        let (second, _) = reply(decode(&buffer[used..], Some(&read(2, 1))));
        assert_eq!(second.body, ResponseBody::Registers(vec![0x2b]));
    }

    // SR-203: a late answer to an abandoned request is not the answer.
    #[test]
    fn a_stale_or_foreign_reply_is_discarded_and_the_real_one_still_counts() {
        let late = [0, 6, 0, 0, 0, 5, 1, 0x03, 2, 0x00, 0x01];
        let foreign = [0, 7, 0, 0, 0, 5, 9, 0x03, 2, 0x00, 0x02];
        let ours = [0, 7, 0, 0, 0, 5, 1, 0x03, 2, 0x00, 0x03];
        let mut buffer = [late, foreign, ours].concat();
        let request = read(7, 1);

        assert_eq!(
            decode(&buffer, Some(&request)),
            Ok(Decoded::Discarded(late.len(), Discard::Transaction(6)))
        );
        buffer.drain(..late.len());
        assert_eq!(
            decode(&buffer, Some(&request)),
            Ok(Decoded::Discarded(foreign.len(), Discard::Unit(9)))
        );
        buffer.drain(..foreign.len());
        let (response, _) = reply(decode(&buffer, Some(&request)));
        assert_eq!(response.body, ResponseBody::Registers(vec![3]));

        assert_eq!(
            decode(&ours, None),
            Ok(Decoded::Discarded(ours.len(), Discard::NotAwaiting))
        );
    }

    // SR-203: the byte count must fit the quantity asked for.
    #[test]
    fn a_reply_with_more_registers_than_asked_for_is_refused() {
        let request = read(1, 2);
        let four = [0, 1, 0, 0, 0, 11, 1, 0x03, 8, 0, 1, 0, 2, 0, 3, 0, 4];
        assert!(matches!(
            decode(&four, Some(&request)),
            Err(FrameError::Protocol(_))
        ));
        let disagrees = [0, 1, 0, 0, 0, 5, 1, 0x03, 4, 0x00, 0x2a];
        assert!(decode(&disagrees, Some(&request)).is_err());
    }

    #[test]
    fn an_exception_is_an_answer_rather_than_a_broken_frame() {
        let request = read(9, 2);
        let answer = [0, 9, 0, 0, 0, 3, 1, 0x83, 0x02];
        let (response, _) = reply(decode(&answer, Some(&request)));
        assert_eq!(
            response.body,
            ResponseBody::Exception {
                function: 0x03,
                code: 0x02
            }
        );
    }

    #[test]
    fn a_write_is_encoded_with_its_byte_count_and_acknowledged() {
        let request = Request::write(3, 2, 40_100, &[0x0064, 0x0001]).unwrap();
        assert_eq!(
            request.encode(),
            vec![
                0, 3, 0, 0, 0, 11, 2, 0x10, 0x9c, 0xa4, 0x00, 0x02, 4, 0x00, 0x64, 0x00, 0x01
            ]
        );
        let ack = [0, 3, 0, 0, 0, 6, 2, 0x10, 0x9c, 0xa4, 0x00, 0x02];
        let (response, _) = reply(decode(&ack, Some(&request)));
        assert_eq!(
            response.body,
            ResponseBody::WriteAccepted {
                address: 40_100,
                count: 2
            }
        );
        // An acknowledgement for another address is not this write's.
        let wrong = [0, 3, 0, 0, 0, 6, 2, 0x10, 0x9c, 0xa5, 0x00, 0x02];
        assert!(matches!(
            decode(&wrong, Some(&request)),
            Err(FrameError::Protocol(_))
        ));
    }

    #[test]
    fn something_that_is_not_modbus_says_so() {
        let answer = [0, 1, 0, 7, 0, 3, 1, 0x03, 0x00];
        assert_eq!(
            decode(&answer, Some(&read(1, 1))),
            Err(FrameError::NotModbus(7))
        );
        let broken = [0, 1, 0, 0, 0xff, 0xff, 1, 0x03];
        assert_eq!(
            decode(&broken, Some(&read(1, 1))),
            Err(FrameError::BadLength(0xffff))
        );
    }

    // SR-204: hostile bytes are an error or a wait, never a panic and never a
    // measurement from a changed reply.
    #[test]
    fn every_prefix_and_every_single_byte_change_is_survived() {
        let request = read(5, 2);
        let good = [0, 5, 0, 0, 0, 7, 1, 0x03, 4, 0x12, 0x34, 0x56, 0x78];
        for cut in 0..=good.len() {
            let _ = decode(&good[..cut], Some(&request));
        }
        for i in 0..good.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut changed = good;
                changed[i] ^= flip;
                if let Ok(Decoded::Reply(response, _)) = decode(&changed, Some(&request)) {
                    // Only the register payload may change and still be a reply.
                    assert!(i >= 9, "byte {i} changed and was still taken: {response:?}");
                }
            }
        }
    }
}
