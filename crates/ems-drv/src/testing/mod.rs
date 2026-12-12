//! SunSpec devices that answer, for proving a driver against.
//!
//! [`FakeSunSpec`] and [`FakeRegisters`] are frame-level doubles a driver test
//! steps by hand. [`Unit`] is a device's register image with its controls: the
//! inverter, connection meter and battery that `hemsd house` and the `emstest`
//! kit serve over Modbus TCP, so a gateway is tested against the same registers
//! wherever it is tested.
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

mod storage;
mod unit;

pub use unit::{Refusal, Unit, signed};

use std::collections::BTreeMap;

use time::OffsetDateTime;

use crate::Driver;
use crate::modbus::frame::Space;
use crate::modbus::map::Order;

/// Where the model chain starts. SunSpec allows 0, 40 000 and 50 000; a device
/// answers on one of them, and 40 000 is the one most devices use.
pub const BASE: u16 = 40_000;

/// The `SunS` marker that opens a model chain.
const MARKER: [u16; 2] = [0x5375, 0x6e53];

/// The most registers one read can return.
const MAX_READ: u16 = 125;

/// Where a model keeps a point, counted from the first register of its body.
///
/// # Panics
/// When SunSpec defines no such model or point.
#[must_use]
pub fn offset(model: u16, point: &str) -> u16 {
    crate::modbus::offset(model, point)
        .unwrap_or_else(|| panic!("SunSpec model {model} has no point {point}"))
}

/// Where a model keeps a point, or `None` where SunSpec defines no such model
/// or point: [`offset`] for a caller that takes names from its own user.
#[must_use]
pub fn point_offset(model: u16, point: &str) -> Option<u16> {
    crate::modbus::offset(model, point)
}

/// A body of this model with every register zero, its groups included once.
///
/// # Panics
/// When SunSpec defines no such model.
#[must_use]
pub fn zeroed(model: u16) -> Vec<u16> {
    let blank = sunspec_kit::Model::blank(model, 0)
        .unwrap_or_else(|| panic!("SunSpec defines no model {model}"));
    vec![0; usize::from(blank.len())]
}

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

/// A vendor's register map behind Modbus TCP framing.
///
/// Holds single registers in either space and answers reads only. A read that
/// touches a register it does not hold answers exception 2, and a request for
/// another unit gets no answer, as from a gateway with nobody there.
#[derive(Debug, Clone)]
pub struct FakeRegisters {
    unit: u8,
    map: BTreeMap<(Space, u16), u16>,
    function_codes: Vec<u8>,
}

impl FakeRegisters {
    /// A device without registers at `unit`.
    #[must_use]
    pub fn new(unit: u8) -> Self {
        Self {
            unit,
            map: BTreeMap::new(),
            function_codes: Vec::new(),
        }
    }

    /// Put `words` at `address`, the address on the wire.
    ///
    /// # Panics
    /// Where they run past the last register.
    pub fn set(&mut self, space: Space, address: u16, words: &[u16]) {
        for (i, word) in (0u16..).zip(words) {
            let at = address.checked_add(i).expect("a register address");
            self.map.insert((space, at), *word);
        }
    }

    /// Put a 32-bit value at `address`, in `order`.
    pub fn set_wide(&mut self, space: Space, address: u16, bits: u32, order: Order) {
        let (high, low) = ((bits >> 16) as u16, (bits & 0xFFFF) as u16);
        let words = match order {
            Order::Big => [high, low],
            Order::Little => [low, high],
        };
        self.set(space, address, &words);
    }

    /// Put a text of `length` registers at `address`, NUL-padded.
    pub fn set_text(&mut self, space: Space, address: u16, length: u16, text: &str) {
        let mut bytes = text.as_bytes().to_vec();
        bytes.resize(usize::from(length) * 2, 0);
        let words: Vec<u16> = bytes
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        self.set(space, address, &words);
    }

    /// Take registers away, as on a firmware that does not have them.
    pub fn remove(&mut self, space: Space, address: u16, count: u16) {
        for at in address..address.saturating_add(count) {
            self.map.remove(&(space, at));
        }
    }

    /// Every function code received, in order.
    #[must_use]
    pub fn function_codes(&self) -> &[u8] {
        &self.function_codes
    }

    /// A Sungrow SH10RT as its protocol document describes it: the roof makes
    /// 4 000 W, the battery charges with 1 500 W at 55.5 %, 900 W are exported.
    #[must_use]
    pub fn sungrow_sh() -> Self {
        let mut d = Self::new(1);
        let input = Space::Input;
        // The document's number less one.
        d.set_text(input, 4989, 10, "A2290100001");
        d.set(input, 4999, &[0xE03]);
        for (number, value) in [
            (5017, 4_000),
            (5214, 1_500),
            (5601, (-900_i32).cast_unsigned()),
            (13003, 123_456),
            (13010, 900),
            (13027, 20_000),
            (13037, 50_000),
            (13041, 22_000),
            (13046, 70_000),
        ] {
            d.set_wide(input, number - 1, value, Order::Little);
        }
        d.set(input, 13000, &[0b0001_0011]);
        d.set(input, 13021, &[1_500, 555, 1000, 215]);
        d.set(input, 5241, &[5_001]);
        d
    }

    /// A KOSTAL PLENTICORE as its interface description describes it, with the
    /// float registers set to `order`: the roof makes 4 000 W, the battery
    /// discharges with 800 W at 55 %, 2 500 W are bought.
    #[must_use]
    pub fn kostal_plenticore(order: Order) -> Self {
        let mut d = Self::new(71);
        let holding = Space::Holding;
        d.set(holding, 5, &[u16::from(order == Order::Big)]);
        d.set_text(holding, 559, 16, "90212ABC00012");
        d.set_text(holding, 768, 32, "PLENTICORE plus");
        for (register, value) in [
            (214, 24.5_f32),
            (220, 50.01),
            (252, 2_500.0),
            (1046, 2_200_000.0),
            (1048, 2_000_000.0),
            (1056, 12_345_600.0),
            (1066, 4_000.0),
        ] {
            d.set_wide(holding, register, value.to_bits(), order);
        }
        d.set(holding, 514, &[55]);
        d.set(holding, 582, &[800]);
        d.set_wide(holding, 588, 4, order);
        d.set(holding, 1082, &[3]);
        d
    }

    /// Answer one Modbus TCP request frame. Empty where nobody answers.
    pub fn respond(&mut self, request: &[u8]) -> Vec<u8> {
        if request.len() < 12 || request[6] != self.unit {
            return Vec::new();
        }
        let function = request[7];
        self.function_codes.push(function);
        let address = u16::from_be_bytes([request[8], request[9]]);
        let count = u16::from_be_bytes([request[10], request[11]]);
        let space = match function {
            0x03 => Some(Space::Holding),
            0x04 => Some(Space::Input),
            _ => None,
        };
        let pdu = match space {
            None => vec![function | 0x80, 0x01],
            Some(_) if count == 0 || count > MAX_READ => vec![function | 0x80, 0x03],
            Some(space) => {
                let words: Option<Vec<u16>> = (0..count)
                    .map(|i| self.map.get(&(space, address.checked_add(i)?)).copied())
                    .collect();
                match words {
                    None => vec![function | 0x80, 0x02],
                    Some(words) => {
                        let mut pdu = vec![function, u8::try_from(count * 2).unwrap_or(u8::MAX)];
                        pdu.extend(words.iter().flat_map(|w| w.to_be_bytes()));
                        pdu
                    }
                }
            }
        };
        let mut out = vec![request[0], request[1], 0, 0];
        let length = u16::try_from(pdu.len() + 1).unwrap_or(u16::MAX);
        out.extend_from_slice(&length.to_be_bytes());
        out.push(self.unit);
        out.extend_from_slice(&pdu);
        out
    }

    /// Exchange up to `rounds` frames with a driver at one instant. Returns
    /// what the driver said about answers it could not use.
    pub fn serve(
        &mut self,
        driver: &mut impl Driver,
        now: OffsetDateTime,
        rounds: usize,
    ) -> Vec<crate::DriverError> {
        driver.on_timeout(now);
        let mut errors = Vec::new();
        for _ in 0..rounds {
            let Some(request) = driver.poll_transmit() else {
                break;
            };
            let answer = self.respond(&request);
            if !answer.is_empty() {
                errors.extend(driver.on_bytes(&answer, now).err());
            }
        }
        errors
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
