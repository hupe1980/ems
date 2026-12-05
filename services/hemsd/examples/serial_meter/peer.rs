use super::Unit;
use modbus_kit::server::{Handler, Served, Server};
use modbus_kit::{Exception, MAX_ADU, Span, UnitId};
use std::sync::{Arc, Mutex};

pub(super) struct Meters {
    pub grid: Option<Unit>,
    pub feeder: Unit,
}

impl Meters {
    pub fn new() -> Self {
        let mut feeder = Unit::meter();
        feeder.set_serial_number("feeder-001");
        feeder.set_meter(900., 123_000., 0.);
        Self {
            grid: Some(Self::grid("grid-001")),
            feeder,
        }
    }

    pub fn grid(serial: &str) -> Unit {
        let mut unit = Unit::meter();
        unit.set_serial_number(serial);
        unit.set_meter(-375., 45_000., 12_000.);
        unit
    }
}

impl Handler for Meters {
    fn read_holding_registers(
        &mut self,
        unit: UnitId,
        span: Span,
        out: &mut [u16],
    ) -> Result<(), Exception> {
        let device = match unit.0 {
            1 => self.grid.as_ref(),
            _ => Some(&self.feeder),
        };
        let words = device
            .ok_or(Exception::GatewayTargetDeviceFailedToRespond)?
            .read(span.address(), span.count())
            .map_err(|_| Exception::IllegalDataAddress)?;
        out.copy_from_slice(&words);
        Ok(())
    }
}

/// The two meters on one RTU line: modbus-kit supplies the framing, CRC and
/// dispatch. A meter that is gone is silent, as on a real bus.
pub(super) struct Peer(pub Arc<Mutex<Meters>>);

impl Peer {
    pub fn serve(&self, buffer: &[u8], idle: bool, out: &mut [u8; MAX_ADU]) -> Served {
        let mut meters = self.0.lock().expect("meter image lock");
        let units = if meters.grid.is_some() {
            &[1, 2][..]
        } else {
            &[2]
        };
        let mut server = Server::rtu(2).expect("unit 2").units(units.iter().copied());
        if idle {
            server.idle(buffer, &mut *meters, out)
        } else {
            server.receive(buffer, &mut *meters, out)
        }
    }
}
