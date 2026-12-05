//! A declared read window and one writable control word at address 2.
use modbus_kit::Exception;

/// What a client asks of a simulated appliance, as the Modbus server hands it
/// over: a holding-register read, or a write of one or more registers (06 and
/// 16 alike).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access<'a> {
    /// Read `count` holding registers from `start`.
    Read(u16, u16),
    /// Write `values` from `address`.
    Write(u16, &'a [u16]),
}

/// The registers read, or nothing for an accepted write, and the control word
/// that write set.
pub(super) fn request<const N: usize>(
    access: Access<'_>,
    words: [u16; N],
    accepted: std::ops::RangeInclusive<u16>,
) -> Result<(Vec<u16>, Option<u16>), Exception> {
    match access {
        Access::Read(start, count) => {
            if !(1..=125).contains(&count) {
                return Err(Exception::IllegalDataValue);
            }
            let start = usize::from(start);
            words
                .get(start..start + usize::from(count))
                .map(|s| (s.to_vec(), None))
                .ok_or(Exception::IllegalDataAddress)
        }
        Access::Write(_, values) if !(1..=123).contains(&values.len()) => {
            Err(Exception::IllegalDataValue)
        }
        Access::Write(2, &[value]) => {
            if !accepted.contains(&value) {
                return Err(Exception::IllegalDataValue);
            }
            Ok((Vec::new(), Some(value)))
        }
        Access::Write(..) => Err(Exception::IllegalDataAddress),
    }
}

/// Whole Wh, high word first, on a simulator energy register.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn watt_hours(energy: ems_core::prelude::Energy) -> [u16; 2] {
    let bytes = (energy.get().round().clamp(0.0, f64::from(u32::MAX)) as u32).to_be_bytes();
    [
        u16::from_be_bytes([bytes[0], bytes[1]]),
        u16::from_be_bytes([bytes[2], bytes[3]]),
    ]
}
