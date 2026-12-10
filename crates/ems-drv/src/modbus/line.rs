//! One Modbus TCP connection for every driver behind it.
//!
//! A hybrid inverter is several assets and so several drivers, and its
//! communication module takes few connections: some serve one client and drop
//! the rest. The drivers therefore share a [`Line`]. It keeps one request in
//! flight, because a gateway to a serial bus answers one at a time anyway, and
//! gives each request a transaction identifier of its own, because every driver
//! counts from one.
//!
//! # A unit that says nothing does not silence the others
//!
//! A driver waits seconds for an answer. If the line waited as long, two dead
//! units would use up a third one's patience. A request therefore holds the line
//! for [`HOLD`] at most, and for [`HOLD_SILENT`] where its unit left the last
//! one unanswered. Its answer is still delivered if it comes later.

use std::collections::{BTreeSet, VecDeque};

use time::{Duration, OffsetDateTime};

use super::frame::{FrameError, function};
use modbus_kit::tcp;

/// How long one request may keep the next from going out.
pub const HOLD: Duration = Duration::seconds(2);

/// The same for a unit that did not answer its last request.
pub const HOLD_SILENT: Duration = Duration::milliseconds(300);

/// How many requests a late answer can still be matched to.
const REMEMBERED: usize = 16;

/// Where the function code is in a Modbus TCP frame.
const FUNCTION: usize = 7;

/// Where the unit is.
const UNIT: usize = 6;

/// The requests of several drivers on one connection.
///
/// `K` says whose a request is.
#[derive(Debug)]
pub struct Line<K> {
    queue: VecDeque<(K, Vec<u8>)>,
    sent: VecDeque<Sent<K>>,
    /// The line waits for the last of `sent` until then.
    held: Option<(OffsetDateTime, Duration)>,
    /// Units that left their last request unanswered.
    silent: BTreeSet<u8>,
    inbox: Vec<u8>,
    next: u16,
}

#[derive(Debug)]
struct Sent<K> {
    whose: K,
    /// The identifier on the line.
    line: u16,
    /// The identifier the driver gave it.
    own: [u8; 2],
    unit: u8,
}

impl<K: Copy + PartialEq> Default for Line<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + PartialEq> Line<K> {
    /// A line for a connection that has just opened.
    #[must_use]
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            sent: VecDeque::new(),
            held: None,
            silent: BTreeSet::new(),
            inbox: Vec::new(),
            next: 0,
        }
    }

    /// Queue one request frame of a driver.
    ///
    /// A write goes before every waiting read: it is a limit or a setpoint. A
    /// driver has one read out at a time, so a second one says it gave up on
    /// the first, which then need not go out any more.
    pub fn push(&mut self, whose: K, frame: Vec<u8>) {
        let is_read = |f: &[u8]| {
            matches!(
                f.get(FUNCTION),
                Some(&(function::READ_HOLDING | function::READ_INPUT))
            )
        };
        if is_read(&frame) {
            self.queue.retain(|(k, f)| *k != whose || !is_read(f));
            self.queue.push_back((whose, frame));
        } else {
            let at = self
                .queue
                .iter()
                .position(|(_, f)| is_read(f))
                .unwrap_or(self.queue.len());
            self.queue.insert(at, (whose, frame));
        }
    }

    /// The next frame to send, where the line is free.
    pub fn transmit(&mut self, now: OffsetDateTime) -> Option<Vec<u8>> {
        if let Some((since, hold)) = self.held {
            // A clock that stepped back would hold the line until it caught up.
            if since <= now && now - since < hold {
                return None;
            }
            self.held = None;
            if let Some(last) = self.sent.back() {
                self.silent.insert(last.unit);
            }
        }
        let (whose, mut frame) = self.queue.pop_front()?;
        let (own, unit) = match (frame.get(..2), frame.get(UNIT)) {
            (Some(&[a, b]), Some(unit)) => ([a, b], *unit),
            _ => return None,
        };
        self.next = self.next.wrapping_add(1).max(1);
        if let Some(head) = frame.get_mut(..2) {
            head.copy_from_slice(&self.next.to_be_bytes());
        }
        if self.sent.len() == REMEMBERED {
            self.sent.pop_front();
        }
        self.sent.push_back(Sent {
            whose,
            line: self.next,
            own,
            unit,
        });
        let hold = if self.silent.contains(&unit) {
            HOLD_SILENT
        } else {
            HOLD
        };
        self.held = Some((now, hold));
        Some(frame)
    }

    /// The answers `bytes` complete, each with whose it is and the transaction
    /// identifier that driver gave its request. Anything nobody asked for is
    /// dropped.
    ///
    /// # Errors
    /// The stream is no longer framed. Nothing after it can be trusted, for any
    /// driver: the connection has to be dropped.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<(K, Vec<u8>)>, FrameError> {
        self.inbox.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let (transaction, used) = match tcp::decode(&self.inbox) {
                tcp::Frame::NeedMore => return Ok(out),
                tcp::Frame::Broken { length } => return Err(FrameError::BadLength(length)),
                tcp::Frame::Frame { header, .. } if header.protocol != 0 => {
                    return Err(FrameError::NotModbus(header.protocol));
                }
                tcp::Frame::Frame {
                    header, consumed, ..
                } => (header.transaction, consumed),
            };
            let mut frame: Vec<u8> = self.inbox.drain(..used).collect();
            let Some(at) = self.sent.iter().position(|s| s.line == transaction) else {
                continue;
            };
            let newest = at + 1 == self.sent.len();
            let Some(sent) = self.sent.remove(at) else {
                continue;
            };
            if newest {
                self.held = None;
            }
            self.silent.remove(&sent.unit);
            if let Some(head) = frame.get_mut(..2) {
                head.copy_from_slice(&sent.own);
            }
            out.push((sent.whose, frame));
        }
    }

    /// When the line is free again without an answer, where something waits.
    #[must_use]
    pub fn deadline(&self) -> Option<OffsetDateTime> {
        let (since, hold) = self.held?;
        (!self.queue.is_empty()).then(|| since + hold)
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame::{Request, Space};
    use super::*;

    const T: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn read(transaction: u16, unit: u8, address: u16) -> Vec<u8> {
        Request::read(transaction, unit, Space::Holding, address, 1)
            .unwrap()
            .encode()
    }

    fn answer(request: &[u8], value: u8) -> Vec<u8> {
        vec![
            request[0], request[1], 0, 0, 0, 5, request[6], 3, 2, 0, value,
        ]
    }

    /// SR-222: every driver counts its transactions from one.
    #[test]
    fn an_answer_reaches_the_driver_that_asked_under_its_own_number() {
        let mut line = Line::new();
        line.push('a', read(1, 1, 10));
        line.push('b', read(1, 1, 20));
        let first = line.transmit(T).expect("the line is free");
        assert_eq!(line.transmit(T), None, "one request at a time");
        let got = line.receive(&answer(&first, 7)).unwrap();
        assert_eq!(got, vec![('a', vec![0, 1, 0, 0, 0, 5, 1, 3, 2, 0, 7])]);
        let second = line.transmit(T).expect("free again");
        assert_ne!(first[..2], second[..2]);
        assert_eq!(line.receive(&answer(&second, 8)).unwrap()[0].0, 'b');
    }

    /// SR-222: a dead unit gives the line back long before a driver gives up.
    #[test]
    fn a_silent_unit_holds_the_line_once_and_then_only_briefly() {
        let mut line = Line::new();
        line.push('d', read(1, 9, 10));
        line.push('a', read(1, 1, 10));
        line.transmit(T).expect("the dead unit is asked");
        assert_eq!(line.deadline(), Some(T + HOLD));
        assert_eq!(line.transmit(T + HOLD / 2), None);
        let alive = line.transmit(T + HOLD).expect("the line is given back");
        line.receive(&answer(&alive, 1)).unwrap();

        let later = T + Duration::seconds(10);
        line.push('d', read(2, 9, 10));
        line.push('a', read(2, 1, 10));
        line.transmit(later).expect("it is asked again");
        assert!(line.transmit(later + HOLD_SILENT).is_some());
    }

    #[test]
    fn a_late_answer_is_still_delivered_and_the_unit_trusted_again() {
        let mut line = Line::new();
        line.push('d', read(5, 9, 10));
        let slow = line.transmit(T).unwrap();
        line.push('a', read(1, 1, 10));
        line.transmit(T + HOLD).unwrap();
        assert_eq!(line.receive(&answer(&slow, 3)).unwrap()[0].0, 'd');
        assert!(line.silent.is_empty());
        line.push('d', read(6, 9, 10));
        assert_eq!(line.transmit(T + HOLD), None, "the other is still out");
    }

    #[test]
    fn a_write_goes_before_the_reads_and_writes_keep_their_order() {
        let write = |v: u16| Request::write(v, 1, 40, &[v]).unwrap().encode();
        let mut line = Line::new();
        line.push('a', read(1, 1, 10));
        line.push('b', write(1));
        line.push('b', write(2));
        let mut order = Vec::new();
        while let Some(frame) = line.transmit(T) {
            order.push((frame[7], frame[frame.len() - 1]));
            let mut echo = frame[..12].to_vec();
            echo[5] = 6;
            line.receive(&echo).unwrap();
        }
        assert_eq!(order, vec![(16, 1), (16, 2), (3, 1)]);
    }

    #[test]
    fn a_read_its_driver_gave_up_on_is_not_sent_any_more() {
        let mut line = Line::new();
        line.push('a', read(1, 1, 10));
        line.push('a', read(2, 1, 20));
        line.push('b', read(1, 1, 30));
        assert_eq!(line.transmit(T).unwrap()[9], 20);
    }

    #[test]
    fn a_clock_that_steps_back_does_not_hold_the_line() {
        let mut line = Line::new();
        line.push('a', read(1, 1, 10));
        line.transmit(T).unwrap();
        line.push('b', read(1, 1, 10));
        assert!(line.transmit(T - Duration::hours(1)).is_some());
    }

    #[test]
    fn half_a_frame_waits_and_a_broken_stream_is_an_error() {
        let mut line = Line::new();
        line.push('a', read(1, 1, 10));
        let sent = line.transmit(T).unwrap();
        let whole = answer(&sent, 7);
        assert_eq!(line.receive(&whole[..4]).unwrap(), []);
        assert_eq!(line.receive(&whole[4..]).unwrap().len(), 1);
        assert!(line.receive(&[0, 1, 9, 9, 0, 5, 1, 3, 2, 0, 1]).is_err());
    }
}
