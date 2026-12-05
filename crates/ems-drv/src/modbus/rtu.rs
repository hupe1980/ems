//! Unicast register reads on a Modbus RTU bus, bridged from the drivers'
//! Modbus TCP frames.
//!
//! The bus owner delimits frames by silence and keeps only one request
//! outstanding. The drivers speak Modbus TCP, so the bridge carries their
//! transaction across the serial line: a read goes out as RTU, and the reply
//! comes back as the TCP frame the driver is waiting for.
//!
//! Framing and the CRC are `modbus-kit`'s RTU client: a reply is found by
//! content (unit, function, byte count, CRC), so noise before it and a reply
//! from another unit are never taken for the answer.

use modbus_kit::client::{Client, Received};
use modbus_kit::pdu::MAX_PDU;
use modbus_kit::{MAX_ADU, UnitId, tcp};

use super::frame::{FrameError, function};

/// A validated register read and the driver transaction that issued it.
#[derive(Debug, Clone)]
pub struct ReadRequest {
    transaction: u16,
    unit: u8,
    function: u8,
    adu: Vec<u8>,
    /// Armed with the request, so it knows the reply it waits for.
    client: Client,
}

impl ReadRequest {
    /// Adapt a driver's unicast holding- or input-register read.
    ///
    /// # Errors
    /// The frame is not exactly one Modbus TCP register read for a unit in
    /// 1–247 with 1–125 registers inside the address space.
    pub fn from_tcp(frame: &[u8]) -> Result<Self, FrameError> {
        let tcp::Frame::Frame {
            header,
            pdu,
            consumed,
        } = tcp::decode(frame)
        else {
            return Err(FrameError::Malformed("register read header"));
        };
        if consumed != frame.len() || header.protocol != 0 {
            return Err(FrameError::Malformed("register read header"));
        }
        let unit = header.unit.0;
        if !(1..=247).contains(&unit) {
            return Err(FrameError::Malformed("RTU unit outside 1..=247"));
        }
        let request = modbus_kit::Request::decode(pdu)
            .map_err(|_| FrameError::Malformed("RTU request is not a register read"))?;
        let function = request.function().0;
        if !matches!(function, function::READ_HOLDING | function::READ_INPUT) {
            return Err(FrameError::Malformed("RTU request is not a register read"));
        }
        request.validate().map_err(FrameError::Invalid)?;
        let mut client = Client::rtu();
        let mut out = [0; MAX_ADU];
        let n = client
            .send(unit, &request, &mut out)
            .map_err(|_| FrameError::Malformed("RTU register range"))?;
        Ok(Self {
            transaction: header.transaction,
            unit,
            function,
            adu: out.get(..n).unwrap_or(&[]).to_vec(),
            client,
        })
    }

    /// Server address for this transaction.
    #[must_use]
    pub fn unit(&self) -> u8 {
        self.unit
    }

    /// Unit, register read and CRC, ready for the serial port.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.adu.clone()
    }

    /// The length of the reply, CRC included, once `prefix` holds all of it.
    ///
    /// `Ok(None)` until a whole reply has arrived; an error as soon as the
    /// bytes cannot be this unit's answer (another unit, another function, a
    /// register count other than the one asked for, a bad CRC).
    ///
    /// # Errors
    /// The bytes are not the answer to this request.
    pub fn response_len(&self, prefix: &[u8]) -> Result<Option<usize>, FrameError> {
        match self.client.clone().receive(prefix) {
            Received::NeedMore => Ok(None),
            Received::Reply { consumed, .. } => Ok(Some(consumed)),
            Received::Invalid { error, .. } => Err(FrameError::Protocol(error)),
            Received::Discarded { why, .. } => Err(FrameError::NotTheAnswer(why)),
            Received::Broken { .. } => Err(FrameError::Malformed("RTU answer")),
        }
    }

    /// Validate a complete reply and hand it to the driver as the Modbus TCP
    /// frame its transaction is waiting for.
    ///
    /// # Errors
    /// The bytes are not exactly one intact answer to this request.
    pub fn decode_response(&self, adu: &[u8]) -> Result<Vec<u8>, FrameError> {
        let Received::Reply { reply, consumed } = self.client.clone().receive(adu) else {
            return Err(FrameError::Malformed("RTU response"));
        };
        if consumed != adu.len() {
            return Err(FrameError::Malformed("RTU response length"));
        }
        let mut pdu = [0; MAX_PDU];
        let len = match reply.result() {
            Ok(response) => response
                .encode(&mut pdu)
                .map_err(|_| FrameError::Malformed("RTU response"))?,
            Err(exception) => {
                pdu[0] = self.function | 0x80;
                pdu[1] = exception.code();
                2
            }
        };
        let mut out = [0; tcp::MAX_ADU];
        let n = tcp::encode(
            self.transaction,
            UnitId(self.unit),
            pdu.get(..len).unwrap_or(&[]),
            &mut out,
        )
        .map_err(|_| FrameError::Malformed("RTU response"))?;
        Ok(out.get(..n).unwrap_or(&[]).to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modbus::frame::{Decoded, Request, ResponseBody, Space, decode};

    const READ: [u8; 12] = [0xab, 0xcd, 0, 0, 0, 6, 0x11, 3, 0, 0x6b, 0, 3];
    const REPLY: [u8; 11] = [0x11, 3, 6, 0xae, 0x41, 0x56, 0x52, 0x43, 0x40, 0x49, 0xad];

    fn sent() -> Request {
        Request::read(0xabcd, 0x11, Space::Holding, 0x6b, 3).unwrap()
    }

    #[test]
    fn rtu_register_exchange_preserves_the_driver_transaction() {
        assert_eq!(sent().encode(), READ);
        let req = ReadRequest::from_tcp(&READ).unwrap();
        // Modbus over Serial Line V1.02, the specification's own example.
        assert_eq!(req.encode(), [0x11, 3, 0, 0x6b, 0, 3, 0x76, 0x87]);
        let tcp = req.decode_response(&REPLY).unwrap();
        let Ok(Decoded::Reply(reply, used)) = decode(&tcp, Some(&sent())) else {
            panic!("a reply")
        };
        assert_eq!(used, tcp.len());
        assert_eq!(reply.unit, 0x11);
        assert_eq!(reply.transaction, 0xabcd);
        assert_eq!(
            reply.body,
            ResponseBody::Registers(vec![0xae41, 0x5652, 0x4340])
        );

        let exception = [0x11, 0x83, 2, 0xc1, 0x34];
        assert_eq!(req.response_len(&exception), Ok(Some(5)));
        let tcp = req.decode_response(&exception).unwrap();
        let Ok(Decoded::Reply(reply, _)) = decode(&tcp, Some(&sent())) else {
            panic!("an exception is an answer")
        };
        assert_eq!(
            reply.body,
            ResponseBody::Exception {
                function: 3,
                code: 2
            }
        );
    }

    // SR-204: every prefix waits or fails, every damaged byte fails.
    #[test]
    fn incomplete_damaged_or_unrelated_rtu_replies_yield_no_frame() {
        let req = ReadRequest::from_tcp(&READ).unwrap();
        for cut in 0..REPLY.len() {
            assert!(req.decode_response(&REPLY[..cut]).is_err());
            assert_eq!(req.response_len(&REPLY[..cut]), Ok(None), "{cut} bytes");
        }
        assert_eq!(req.response_len(&REPLY), Ok(Some(REPLY.len())));
        for i in 0..REPLY.len() {
            let mut changed = REPLY;
            changed[i] ^= 1;
            assert!(req.decode_response(&changed).is_err(), "byte {i}");
        }
        let mut extra = REPLY.to_vec();
        extra.push(0);
        assert!(req.decode_response(&extra).is_err());
        assert!(req.response_len(&[0x12]).is_err(), "another unit");
        assert!(req.response_len(&[0x11, 4]).is_err(), "another function");
        // A whole, intact reply with more registers than were asked for.
        let mut four = vec![0x11, 3, 8, 0, 1, 0, 2, 0, 3, 0, 4];
        four.extend_from_slice(&modbus_kit::crc16(&four).to_le_bytes());
        assert!(req.response_len(&four).is_err(), "another count");
        assert!(req.decode_response(&four).is_err(), "another count");
    }

    #[test]
    fn serial_gateway_only_admits_well_formed_unicast_reads() {
        for (i, value) in [
            (3, 1),
            (5, 5),
            (6, 0),
            (6, 248),
            (6, 255),
            (7, 16),
            (11, 0),
            (11, 126),
        ] {
            let mut bad = READ;
            bad[i] = value;
            assert!(ReadRequest::from_tcp(&bad).is_err(), "byte {i} = {value}");
        }
        let mut end = READ;
        end[8..10].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(ReadRequest::from_tcp(&end).is_err());
        end[11] = 1;
        end[7] = function::READ_INPUT;
        assert_eq!(ReadRequest::from_tcp(&end).unwrap().unit(), 0x11);
    }
}
