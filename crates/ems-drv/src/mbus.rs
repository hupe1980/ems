//! Read-only wired M-Bus heat meters (EN 13757).
//!
//! The link layer is mbus-kit's [`Readout`]: link reset, `REQ_UD2` with the frame
//! count bit toggled for every further telegram, repeats of an unanswered request, and
//! the meter's identity checked on every telegram. This module adds what a heat meter
//! owes a household on top: the medium, a clean status, and exactly one current
//! delivered-heat register in exact Wh across every telegram the meter sent.
use mbus_kit::{
    Application, Function, Header, Kind, Manufacturer, Medium, Unit,
    master::{SecondaryAddress, Target},
    wired::{self, Frame, Scan},
};
use rust_decimal::Decimal;

/// The link-layer types a transport needs to drive [`HeatMeter::readout`].
pub use mbus_kit::master::{Baud, Event, Heard, Outcome, Readout, Request};

/// Largest EN 13757 wired frame, including its envelope.
pub const MAX_FRAME: usize = 261;

/// The most telegrams one readout follows.
///
/// Heat meters that page at all put their current register in the first two or three;
/// a meter still sending after four is answering something else, and every telegram
/// is more than a second on the line at 2400 Bd.
pub const MAX_TELEGRAMS: u8 = 4;

/// A primary address bound to the manufacturer and eight digits on the meter.
#[derive(Clone, Copy, Debug)]
pub struct HeatMeter {
    address: u8,
    manufacturer: Manufacturer,
    id: u32,
}

/// Why a readout cannot supply a current delivered-heat register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// Nothing arrived, every time the request was sent.
    #[error("the heat meter does not answer")]
    Silent,
    /// Something arrived, but never a valid reply: a broken frame, line noise, or two
    /// meters answering at once.
    #[error("invalid M-Bus frame")]
    Frame,
    /// A different address, identity or medium answered.
    #[error("unexpected heat meter")]
    Identity,
    /// A device status, unsupported profile or ambiguous register prevents use.
    #[error("unusable heat register")]
    Register,
}

impl HeatMeter {
    /// Bind a unicast address, three-letter FLAG code and eight decimal digits.
    #[must_use]
    pub fn new(address: u8, manufacturer: &str, id: &str) -> Option<Self> {
        if address > 250 || id.len() != 8 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            address,
            manufacturer: Manufacturer::from_letters(manufacturer.as_bytes().try_into().ok()?)?,
            id: id.parse().ok()?,
        })
    }

    /// The readout of this meter: its primary address, and only telegrams that carry the
    /// manufacturer and number printed on it.
    ///
    /// Drive it with any transport: send [`Readout::next_request`], hand each reply to
    /// [`Readout::reply`] (exactly one frame, see [`frame_of`]) or report silence with
    /// [`Readout::timeout`], keep the frame of every `Telegram` event, and finish with
    /// [`HeatMeter::delivered_wh`] or [`HeatMeter::explain`]. Hand a failed reply to
    /// [`Readout::timeout`], which classifies what it heard.
    #[must_use]
    pub fn readout(self) -> Readout {
        let meter = SecondaryAddress {
            manufacturer: Some(self.manufacturer),
            ..SecondaryAddress::id(self.id).unwrap_or(SecondaryAddress::ANY)
        };
        Readout::new(Target::Primary(self.address))
            .max_telegrams(MAX_TELEGRAMS)
            .expect_meter(meter)
    }

    /// The exact cumulative thermal Wh in the telegrams of a **complete** readout.
    ///
    /// # Errors
    /// Rejects foreign telegrams, device errors, a readout that did not end, and a
    /// register that is missing, duplicated or not exact Wh.
    pub fn delivered_wh<'a>(
        self,
        telegrams: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Decimal, ReadError> {
        let mut total = None;
        let mut more = true;
        for bytes in telegrams {
            more = self.telegram(bytes, &mut total)?;
        }
        if more {
            return Err(ReadError::Register);
        }
        total.ok_or(ReadError::Register)
    }

    /// Why a readout that did not complete gave no reading.
    ///
    /// mbus-kit says what the line did on the last request's tries; an installer
    /// needs to know whether to check the wiring, look for a second meter, or fix
    /// the address.
    #[must_use]
    pub fn explain(self, outcome: Option<Outcome>) -> ReadError {
        match outcome {
            Some(
                Outcome::WrongMeter(_)
                | Outcome::NoReply {
                    heard: Heard::OtherAddress(_),
                },
            ) => ReadError::Identity,
            Some(
                Outcome::Invalid(_)
                | Outcome::NoReply {
                    heard: Heard::Garbled | Heard::Unexpected,
                },
            ) => ReadError::Frame,
            Some(Outcome::LimitReached | Outcome::Complete) => ReadError::Register,
            Some(Outcome::NoReply {
                heard: Heard::Nothing,
            })
            | None => ReadError::Silent,
        }
    }

    /// Qualify one telegram, adding its register to `total`. Returns whether more follow.
    fn telegram(self, bytes: &[u8], total: &mut Option<Decimal>) -> Result<bool, ReadError> {
        let Some((Frame::Long { c, a, ci, data }, used)) =
            Frame::parse(bytes).map_err(|_| ReadError::Frame)?
        else {
            return Err(ReadError::Frame);
        };
        if used != bytes.len() || !wired::control::is_response(c) || ci != 0x72 {
            return Err(ReadError::Frame);
        }
        let app = Application::parse(ci, data).map_err(|_| ReadError::Frame)?;
        let Header::Long(header) = app.header else {
            return Err(ReadError::Identity);
        };
        if a != self.address
            || header.address.manufacturer != self.manufacturer
            || header.address.id_number() != Some(self.id)
            || !matches!(header.address.medium, Medium::HEAT | Medium::HEAT_INLET)
        {
            return Err(ReadError::Identity);
        }
        if header.short.status != 0 || header.short.security().mode != 0 {
            return Err(ReadError::Register);
        }
        let mut records = app.records().ok_or(ReadError::Register)?;
        for record in records.by_ref() {
            let r = record.map_err(|_| ReadError::Frame)?;
            if r.dib.function != Function::Instantaneous
                || r.dib.storage != 0
                || r.dib.tariff != 0
                || r.dib.subunit != 0
                || r.description().kind != Kind::Energy
                || r.vib.modifiers().next().is_some()
            {
                continue;
            }
            let q = r.quantity().ok_or(ReadError::Register)?;
            if q.unit != Some(Unit::Wh) || q.mantissa < 0 || total.is_some() {
                return Err(ReadError::Register);
            }
            let (value, scale) = if q.exponent >= 0 {
                (q.to_scale(0).ok_or(ReadError::Register)?, 0)
            } else {
                (q.mantissa, u32::from(q.exponent.unsigned_abs()))
            };
            *total = Some(
                Decimal::try_from_i128_with_scale(value, scale).map_err(|_| ReadError::Register)?,
            );
        }
        Ok(records.more_follows())
    }
}

/// The one frame in a reply that is over, after any line noise in front of it.
///
/// `None` when there is no valid frame, or when bytes follow it: two meters that answer
/// the same address at once overlap on the line, and the first of them is no more the
/// reply than the second.
#[must_use]
pub fn frame_of(reply: &[u8]) -> Option<&[u8]> {
    match wired::scan_ended(reply) {
        Scan::Frame { skip, len, .. } if skip + len == reply.len() => Some(&reply[skip..]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter() -> HeatMeter {
        HeatMeter::new(17, "KAM", "06855817").unwrap()
    }

    fn captured() -> Vec<u8> {
        include_str!("../tests/fixtures/mbus/kamstrup-601.hex")
            .trim()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect()
    }

    fn frame(records: &[u8]) -> Vec<u8> {
        let mut data = captured()[7..19].to_vec();
        data.extend(records);
        let mut out = [0; MAX_FRAME];
        let len = Frame::Long {
            c: 8,
            a: 17,
            ci: 0x72,
            data: &data,
        }
        .encode(&mut out)
        .unwrap();
        out[..len].to_vec()
    }

    #[test]
    fn commissioned_identity_and_capture() {
        // SR-167, SR-168. Independent libmbus MULTICAL 601 reference XML.
        let bytes = captured();
        assert_eq!(
            meter()
                .delivered_wh([bytes.as_slice()])
                .unwrap()
                .to_string(),
            "37351000"
        );
        for (address, manufacturer, id) in [
            (16, "KAM", "06855817"),
            (17, "KAM", "06855818"),
            (17, "ABB", "06855817"),
        ] {
            assert_eq!(
                HeatMeter::new(address, manufacturer, id)
                    .unwrap()
                    .delivered_wh([bytes.as_slice()]),
                Err(ReadError::Identity)
            );
        }
        let changed = |index: usize, value| {
            let mut reply = bytes.clone();
            reply[index] = value;
            let n = reply.len();
            reply[n - 2] = reply[4..n - 2]
                .iter()
                .fold(0u8, |acc, b| acc.wrapping_add(*b));
            reply
        };
        for control in [0x08, 0x18, 0x28, 0x38] {
            assert_eq!(
                meter().delivered_wh([changed(4, control).as_slice()]),
                Ok(Decimal::from(37_351_000))
            );
        }
        for (index, value) in [(4, 0x48), (4, 0x88), (4, 0x53), (6, 0x78), (14, 7), (16, 4)] {
            assert!(
                meter()
                    .delivered_wh([changed(index, value).as_slice()])
                    .is_err()
            );
        }
        assert_eq!(
            meter().delivered_wh([[bytes.as_slice(), &bytes].concat().as_slice()]),
            Err(ReadError::Frame)
        );
        for len in 0..bytes.len() {
            assert!(meter().delivered_wh([&bytes[..len]]).is_err());
        }
    }

    #[test]
    fn current_exact_and_unambiguous() {
        // SR-168. Zero and fractional Wh, duplicate, archive, continuation and invalid tail.
        for (records, want) in [(&[1, 3, 0][..], "0"), (&[1, 0, 7], "0.007")] {
            assert_eq!(
                meter()
                    .delivered_wh([frame(records).as_slice()])
                    .unwrap()
                    .to_string(),
                want
            );
        }
        for records in [
            &[1, 3, 1, 1, 3, 2][..],
            &[1, 3, 1, 0x1f],
            &[0x41, 3, 0],
            &[1, 3, 1, 4],
            &[1, 3, 255],
            &[1, 0x83, 0x3c, 1],
        ] {
            assert!(meter().delivered_wh([frame(records).as_slice()]).is_err());
        }
    }

    /// Drive the readout against a meter that answers each request with `answer`, the
    /// way a transport would, and finish it the way hemsd does.
    fn read(
        meter: HeatMeter,
        mut answer: impl FnMut(&[u8]) -> Vec<u8>,
    ) -> Result<Decimal, ReadError> {
        use mbus_kit::master::Event;

        let mut readout = meter.readout();
        let mut telegrams = Vec::new();
        while let Some(request) = readout.next_request() {
            let reply = answer(request.bytes());
            let event = match frame_of(&reply) {
                Some(frame) => readout.reply(frame),
                None => readout.timeout(&reply),
            };
            if let Event::Telegram(_) = event {
                telegrams.push(frame_of(&reply).unwrap().to_vec());
            }
        }
        match readout.outcome() {
            Some(Outcome::Complete) => meter.delivered_wh(telegrams.iter().map(Vec::as_slice)),
            outcome => Err(meter.explain(outcome)),
        }
    }

    /// A meter that acknowledges the reset and answers every read with `reply(n)`.
    fn meter_answering(mut reply: impl FnMut(usize) -> Vec<u8>) -> impl FnMut(&[u8]) -> Vec<u8> {
        let mut reads = 0;
        move |request| {
            if request[1] == 0x40 {
                vec![0xe5]
            } else {
                reads += 1;
                reply(reads)
            }
        }
    }

    #[test]
    fn a_readout_of_the_captured_meter_gives_its_register() {
        assert_eq!(
            read(meter(), meter_answering(|_| captured())),
            Ok(Decimal::from(37_351_000))
        );
    }

    #[test]
    fn a_register_on_the_second_telegram_is_read() {
        // The first telegram names the meter and says more follows; the second has it.
        let paged = |n| {
            if n == 1 {
                frame(&[0x1f])
            } else {
                frame(&[1, 3, 42])
            }
        };
        assert_eq!(read(meter(), meter_answering(paged)), Ok(Decimal::from(42)));

        // The same register on both pages is two registers, not one.
        let twice = |n| {
            if n == 1 {
                frame(&[1, 3, 42, 0x1f])
            } else {
                frame(&[1, 3, 42])
            }
        };
        assert_eq!(
            read(meter(), meter_answering(twice)),
            Err(ReadError::Register)
        );

        // A meter that never stops paging is cut off rather than followed for ever.
        let endless = |_| frame(&[0x1f]);
        assert_eq!(
            read(meter(), meter_answering(endless)),
            Err(ReadError::Register)
        );
    }

    #[test]
    fn a_failed_readout_says_what_the_line_did() {
        let silent = |_: &[u8]| Vec::new();
        assert_eq!(read(meter(), silent), Err(ReadError::Silent));

        // Another meter at another address: a valid frame, just not ours.
        let elsewhere = meter_answering(|_| {
            let mut reply = captured();
            reply[5] = 18;
            let n = reply.len();
            reply[n - 2] = reply[4..n - 2].iter().fold(0u8, |a, b| a.wrapping_add(*b));
            reply
        });
        assert_eq!(read(meter(), elsewhere), Err(ReadError::Identity));

        // Our address, another number: the readout refuses it on the identity.
        let other = HeatMeter::new(17, "KAM", "06855818").unwrap();
        assert_eq!(
            read(other, meter_answering(|_| captured())),
            Err(ReadError::Identity)
        );

        // Two meters answering at once, and a frame whose checksum is broken.
        let collided = meter_answering(|_| [captured(), captured()].concat());
        assert_eq!(read(meter(), collided), Err(ReadError::Frame));
        let corrupt = meter_answering(|_| {
            let mut reply = captured();
            let n = reply.len();
            reply[n - 2] ^= 1;
            reply
        });
        assert_eq!(read(meter(), corrupt), Err(ReadError::Frame));
    }

    #[test]
    fn a_request_that_got_noise_is_sent_again() {
        // One garbled reply is a retry, not a failed poll.
        let mut first = true;
        let flaky = meter_answering(move |_| {
            if std::mem::take(&mut first) {
                vec![0x68, 0x00]
            } else {
                captured()
            }
        });
        assert_eq!(read(meter(), flaky), Ok(Decimal::from(37_351_000)));
    }
}
