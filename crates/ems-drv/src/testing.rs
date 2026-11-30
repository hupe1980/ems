//! A SunSpec device that answers, for proving a driver against.
//!
//! The drivers are sans-I/O, so the device is too: a register map behind
//! Modbus TCP framing, bytes in and bytes out. Nothing here opens a socket or
//! reads a clock. `ems-drv`'s own tests run on it, and a consumer can prove
//! the same properties against the same double. The commonest one is that an
//! adapter built on [`crate::modbus::SunSpec::listening_only`] only ever reads.
//!
//! ```
//! use ems_drv::modbus::{Cadence, SunSpec};
//! use ems_drv::testing::FakeSunSpec;
//! use ems_drv::{AssetId, Driver, LinkState};
//! # let t0 = time::OffsetDateTime::UNIX_EPOCH;
//!
//! let mut device = FakeSunSpec::new().model(1, vec![0; 66]).model(124, vec![0; 24]);
//! let mut driver = SunSpec::new(AssetId::new("battery")?, 1, Cadence::default()).listening_only();
//! driver.on_link(LinkState::Up, t0);
//! device.serve(&mut driver, t0, 20);
//! assert!(device.function_codes().iter().all(|f| *f == 0x03));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::BTreeMap;

use time::OffsetDateTime;

use crate::Driver;

/// Where the model chain starts. SunSpec allows 0, 40 000 and 50 000; a device
/// answers on one of them, and 40 000 is the one most devices use.
pub const BASE: u16 = 40_000;

/// The `SunS` marker that opens a model chain.
const MARKER: [u16; 2] = [0x5375, 0x6e53];

/// The most registers one read can return.
const MAX_READ: u16 = 125;

/// A SunSpec device behind Modbus TCP framing.
///
/// Built from model blocks in chain order. Each block is `(id, len)` and its
/// body, and the chain is closed by the `0xFFFF` end marker. Writes are stored,
/// so a read-back sees them.
#[derive(Debug, Clone)]
pub struct FakeSunSpec {
    base: u16,
    map: BTreeMap<u16, u16>,
    models: Vec<(u16, u16)>,
    end: u16,
    function_codes: Vec<u8>,
    reads: Vec<(u16, u16)>,
    writes: Vec<(u16, Vec<u16>)>,
}

impl Default for FakeSunSpec {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeSunSpec {
    /// An empty chain at [`BASE`].
    #[must_use]
    pub fn new() -> Self {
        Self::at(BASE)
    }

    /// An empty chain at another base address.
    #[must_use]
    pub fn at(base: u16) -> Self {
        let mut map = BTreeMap::new();
        map.insert(base, MARKER[0]);
        map.insert(base + 1, MARKER[1]);
        let mut fake = Self {
            base,
            map,
            models: Vec::new(),
            end: base + 2,
            function_codes: Vec::new(),
            reads: Vec::new(),
            writes: Vec::new(),
        };
        fake.close_chain();
        fake
    }

    /// Append a model with this body. Its length is the body's.
    ///
    /// # Panics
    /// When the chain would run past the 16-bit address space, which no real
    /// device's does.
    #[must_use]
    pub fn model(mut self, id: u16, body: Vec<u16>) -> Self {
        let len = u16::try_from(body.len()).expect("a model body fits a register count");
        let header = self.end;
        self.map.insert(header, id);
        self.map.insert(header + 1, len);
        for (i, word) in (0..len).zip(body) {
            self.map.insert(header + 2 + i, word);
        }
        self.models.push((id, header + 2));
        self.end = header + 2 + len;
        self.close_chain();
        self
    }

    /// Set a register of the first model with this id, by offset into its body.
    ///
    /// # Panics
    /// When the device publishes no such model.
    #[must_use]
    pub fn point(mut self, id: u16, offset: u16, value: u16) -> Self {
        let at = self.body_of(id).expect("the device publishes this model") + offset;
        self.map.insert(at, value);
        self
    }

    /// Where the body of the first model with this id starts.
    #[must_use]
    pub fn body_of(&self, id: u16) -> Option<u16> {
        self.models
            .iter()
            .find(|(m, _)| *m == id)
            .map(|(_, at)| *at)
    }

    /// The register at an address, as the device holds it now.
    #[must_use]
    pub fn register(&self, address: u16) -> Option<u16> {
        self.map.get(&address).copied()
    }

    /// Change a register, the way the device itself would.
    pub fn set_register(&mut self, address: u16, value: u16) {
        self.map.insert(address, value);
    }

    /// Every function code received, in order.
    #[must_use]
    pub fn function_codes(&self) -> &[u8] {
        &self.function_codes
    }

    /// Every read, as `(address, count)`.
    #[must_use]
    pub fn reads(&self) -> &[(u16, u16)] {
        &self.reads
    }

    /// Every accepted write, as `(address, values)`.
    #[must_use]
    pub fn writes(&self) -> &[(u16, Vec<u16>)] {
        &self.writes
    }

    /// The chain's base address.
    #[must_use]
    pub fn base(&self) -> u16 {
        self.base
    }

    fn close_chain(&mut self) {
        self.map.insert(self.end, 0xFFFF);
        self.map.insert(self.end + 1, 0);
    }

    /// Answer one Modbus TCP request frame.
    ///
    /// - Function 3 reads holding registers.
    /// - Function 6 writes one register.
    /// - Function 16 writes several.
    ///
    /// A read of an address the device does not map answers exception 2,
    /// illegal data address, which is how a real device ends a model walk. A
    /// read of more than 125 registers answers exception 3, and any other
    /// function code answers exception 1. A frame too short to carry its
    /// header gets no answer at all, as from a device that discards it.
    pub fn respond(&mut self, request: &[u8]) -> Vec<u8> {
        if request.len() < 8 {
            return Vec::new();
        }
        let transaction = [request[0], request[1]];
        let unit = request[6];
        let function = request[7];
        self.function_codes.push(function);
        let word = |at: usize| -> Option<u16> {
            Some(u16::from_be_bytes([
                *request.get(at)?,
                *request.get(at + 1)?,
            ]))
        };
        let exception = |code: u8| vec![function | 0x80, code];
        let pdu = match (function, word(8), word(10)) {
            (0x03, Some(address), Some(count)) => {
                self.reads.push((address, count));
                if count == 0 || count > MAX_READ {
                    exception(0x03)
                } else if (0..count).all(|i| self.map.contains_key(&(address.wrapping_add(i)))) {
                    let mut pdu = vec![0x03, u8::try_from(count * 2).unwrap_or(u8::MAX)];
                    for i in 0..count {
                        let v = self.map.get(&(address + i)).copied().unwrap_or(0);
                        pdu.extend_from_slice(&v.to_be_bytes());
                    }
                    pdu
                } else {
                    exception(0x02)
                }
            }
            (0x06, Some(address), Some(value)) => {
                if let Some(register) = self.map.get_mut(&address) {
                    *register = value;
                    self.writes.push((address, vec![value]));
                    request[7..12].to_vec()
                } else {
                    exception(0x02)
                }
            }
            (0x10, Some(address), Some(count)) => {
                let values: Option<Vec<u16>> =
                    (0..usize::from(count)).map(|i| word(13 + 2 * i)).collect();
                match values {
                    Some(values)
                        if (0..count)
                            .all(|i| self.map.contains_key(&(address.wrapping_add(i)))) =>
                    {
                        for (i, v) in (0..count).zip(&values) {
                            self.map.insert(address + i, *v);
                        }
                        self.writes.push((address, values));
                        request[7..12].to_vec()
                    }
                    _ => exception(0x02),
                }
            }
            _ => exception(0x01),
        };
        let mut out = Vec::with_capacity(7 + pdu.len());
        out.extend_from_slice(&transaction);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(
            &u16::try_from(pdu.len() + 1)
                .unwrap_or(u16::MAX)
                .to_be_bytes(),
        );
        out.push(unit);
        out.extend_from_slice(&pdu);
        out
    }

    /// Exchange up to `rounds` frames with a driver at one instant: every frame
    /// it transmits is answered and the answer handed back.
    ///
    /// The driver is woken first, so a poll that is due goes out. Stops early
    /// when the driver has nothing more to send.
    pub fn serve(&mut self, driver: &mut impl Driver, now: OffsetDateTime, rounds: usize) {
        driver.on_timeout(now);
        for _ in 0..rounds {
            let Some(request) = driver.poll_transmit() else {
                break;
            };
            let answer = self.respond(&request);
            if !answer.is_empty() {
                let _ = driver.on_bytes(&answer, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(address: u16, count: u16) -> Vec<u8> {
        let mut f = vec![0, 7, 0, 0, 0, 6, 1, 0x03];
        f.extend_from_slice(&address.to_be_bytes());
        f.extend_from_slice(&count.to_be_bytes());
        f
    }

    #[test]
    fn a_chain_is_marked_walked_and_closed() {
        let d = FakeSunSpec::new()
            .model(1, vec![0; 66])
            .model(124, vec![7; 24]);
        assert_eq!(d.register(BASE), Some(0x5375));
        assert_eq!(d.register(BASE + 2), Some(1));
        assert_eq!(d.register(BASE + 3), Some(66));
        assert_eq!(d.body_of(124), Some(BASE + 2 + 2 + 66 + 2));
        assert_eq!(d.register(BASE + 2 + 68 + 2 + 24), Some(0xFFFF));
    }

    #[test]
    fn an_unmapped_read_is_illegal_data_address() {
        let mut d = FakeSunSpec::new();
        let answer = d.respond(&read(1, 2));
        assert_eq!(&answer[7..], &[0x83, 0x02]);
        assert_eq!(d.function_codes(), &[0x03]);
    }

    #[test]
    fn a_read_returns_the_registers_big_endian() {
        let mut d = FakeSunSpec::new();
        let answer = d.respond(&read(BASE, 2));
        assert_eq!(&answer[..2], &[0, 7]);
        assert_eq!(&answer[7..], &[0x03, 4, 0x53, 0x75, 0x6e, 0x53]);
    }

    #[test]
    fn a_write_is_stored_and_echoed() {
        let mut d = FakeSunSpec::new().model(1, vec![0; 4]);
        let at = d.body_of(1).unwrap();
        let mut f = vec![0, 1, 0, 0, 0, 9, 1, 0x10];
        f.extend_from_slice(&at.to_be_bytes());
        f.extend_from_slice(&[0, 1, 2, 0x12, 0x34]);
        let answer = d.respond(&f);
        assert_eq!(&answer[7..], &f[7..12]);
        assert_eq!(d.register(at), Some(0x1234));
        assert_eq!(d.writes(), &[(at, vec![0x1234])]);
    }
}
