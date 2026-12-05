//! The Modbus far end of the virtual house: `modbus-kit`'s sans-I/O server
//! over the register images, driven by a tokio connection loop.
//!
//! Deliberately not `ems-drv`'s client turned round: the server side is
//! `modbus-kit`'s, which checks every request in the specification's order
//! before the house sees it. What is ours here is only which registers exist.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use modbus_kit::server::{Handler, Served, Server};
use modbus_kit::{Exception, MAX_ADU, Span, UnitId, pdu::Words};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

use super::appliance_map::Access;
use super::registers::Refusal;
use super::{Physics, UNIT_BATTERY, UNIT_INVERTER, UNIT_METER};

/// The house's units, for the length of one request.
struct Units<'a>(&'a mut Physics);

impl Units<'_> {
    fn access(&mut self, unit: UnitId, access: Access<'_>) -> Result<Vec<u16>, Exception> {
        let physics = &mut *self.0;
        // What a gateway answers for a unit it does not front: 0x0B.
        let absent = Exception::GatewayTargetDeviceFailedToRespond;
        match unit.0 {
            super::UNIT_EV => physics.ev.as_mut().ok_or(absent)?.request(access),
            super::UNIT_ROOM => physics.room.as_mut().ok_or(absent)?.request(access),
            super::UNIT_TANK => physics.tank.as_mut().ok_or(absent)?.request(access),
            unit => {
                let image = match unit {
                    UNIT_INVERTER => &mut physics.inverter,
                    UNIT_METER => &mut physics.meter,
                    UNIT_BATTERY if physics.pack.is_some() => &mut physics.battery,
                    _ => return Err(absent),
                };
                match access {
                    Access::Read(address, count) => image.read(address, count),
                    Access::Write(address, values) => {
                        image.write(address, values).map(|()| Vec::new())
                    }
                }
                .map_err(|refusal| match refusal {
                    Refusal::Address => Exception::IllegalDataAddress,
                    Refusal::Value => Exception::IllegalDataValue,
                })
            }
        }
    }
}

impl Handler for Units<'_> {
    fn read_holding_registers(
        &mut self,
        unit: UnitId,
        span: Span,
        out: &mut [u16],
    ) -> Result<(), Exception> {
        let words = self.access(unit, Access::Read(span.address(), span.count()))?;
        if words.len() != out.len() {
            return Err(Exception::ServerDeviceFailure);
        }
        out.copy_from_slice(&words);
        Ok(())
    }

    fn write_registers(
        &mut self,
        unit: UnitId,
        address: u16,
        values: Words<'_>,
    ) -> Result<(), Exception> {
        self.0.write_requests += 1;
        let values: Vec<u16> = values.iter().collect();
        self.access(unit, Access::Write(address, &values)).map(drop)
    }
}

/// Serve every unit of the house on `listener` until the task is dropped.
pub(super) async fn serve(listener: TcpListener, physics: Arc<Mutex<Physics>>) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::error!(%error, "the house's Modbus server stopped");
                return;
            }
        };
        let physics = Arc::clone(&physics);
        tokio::spawn(async move {
            let mut server = Server::tcp();
            let result = serve_connection(stream, |buf, _idle, out| {
                let mut physics = physics.lock().unwrap_or_else(PoisonError::into_inner);
                server.receive(buf, &mut Units(&mut physics), out)
            })
            .await;
            if let Err(error) = result {
                tracing::debug!(%error, %peer, "a Modbus connection ended");
            }
        });
    }
}

/// The silence after which buffered RTU bytes are all there is (t3.5 at the
/// slowest bus the simulators run, rounded up).
const QUIET: Duration = Duration::from_millis(20);

/// One connection or serial line: read, let `serve` answer, write the reply.
///
/// `serve(buffer, idle, out)` is a sans-I/O server's `receive` (`idle` false)
/// or `idle` (true, after 20 ms without bytes, which RTU needs to drop a
/// frame that will never complete).
///
/// # Errors
/// The stream failed, or a TCP length field broke the framing.
pub async fn serve_connection<S>(
    mut stream: S,
    mut serve: impl FnMut(&[u8], bool, &mut [u8; MAX_ADU]) -> Served,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buffer = Vec::with_capacity(2 * MAX_ADU);
    let mut out = [0; MAX_ADU];
    let mut idle = false;
    loop {
        loop {
            let served = serve(&buffer, idle, &mut out);
            idle = false;
            match served {
                Served::NeedMore => break,
                Served::Reply { consumed, len } => {
                    buffer.drain(..consumed.min(buffer.len()));
                    stream.write_all(out.get(..len).unwrap_or_default()).await?;
                }
                Served::NoReply { consumed, .. } => {
                    buffer.drain(..consumed.min(buffer.len()));
                }
                Served::Broken { length } => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Modbus TCP length {length} breaks the framing"),
                    ));
                }
            }
        }
        let mut chunk = [0; 512];
        match tokio::time::timeout(QUIET, stream.read(&mut chunk)).await {
            Err(_) => idle = !buffer.is_empty(),
            Ok(read) => match read? {
                0 => return Ok(()),
                n => buffer.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            },
        }
    }
}

/// A Modbus TCP client for the house's own trials and tests: `modbus-kit`'s
/// sans-I/O client on a tokio stream, one request at a time.
///
/// The outer `Result` is the connection, the inner one the device's answer, so
/// a refusal can be asserted as the exception it is.
pub struct Client {
    stream: tokio::net::TcpStream,
    unit: u8,
    session: modbus_kit::client::Client,
    buffer: Vec<u8>,
}

impl Client {
    /// Connect to `address` and address `unit` behind it.
    ///
    /// # Errors
    /// The connection could not be opened.
    pub async fn connect(address: std::net::SocketAddr, unit: u8) -> io::Result<Self> {
        let stream = tokio::net::TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            unit,
            session: modbus_kit::client::Client::tcp().with_first_transaction(1),
            buffer: Vec::new(),
        })
    }

    /// Function 03.
    ///
    /// # Errors
    /// The connection failed or the reply broke the protocol.
    pub async fn read_holding_registers(
        &mut self,
        address: u16,
        count: u16,
    ) -> io::Result<Result<Vec<u16>, Exception>> {
        let request = modbus_kit::Request::read_holding_registers(address, count)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        self.exchange(&request).await
    }

    /// Function 16.
    ///
    /// # Errors
    /// The connection failed or the reply broke the protocol.
    pub async fn write_multiple_registers(
        &mut self,
        address: u16,
        values: &[u16],
    ) -> io::Result<Result<(), Exception>> {
        let request = modbus_kit::Request::write_multiple_registers(address, values)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        Ok(self.exchange(&request).await?.map(drop))
    }

    /// Function 06.
    ///
    /// # Errors
    /// The connection failed or the reply broke the protocol.
    pub async fn write_single_register(
        &mut self,
        address: u16,
        value: u16,
    ) -> io::Result<Result<(), Exception>> {
        let request = modbus_kit::Request::write_single_register(address, value);
        Ok(self.exchange(&request).await?.map(drop))
    }

    async fn exchange(
        &mut self,
        request: &modbus_kit::Request<'_>,
    ) -> io::Result<Result<Vec<u16>, Exception>> {
        use modbus_kit::client::Received;
        let invalid = |e: String| io::Error::new(io::ErrorKind::InvalidData, e);
        let mut out = [0; MAX_ADU];
        let n = self
            .session
            .send(self.unit, request, &mut out)
            .map_err(|e| invalid(e.to_string()))?;
        self.stream
            .write_all(out.get(..n).unwrap_or_default())
            .await?;
        loop {
            match self.session.receive(&self.buffer) {
                Received::NeedMore => {
                    let mut chunk = [0; 512];
                    match self.stream.read(&mut chunk).await? {
                        0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                        n => self
                            .buffer
                            .extend_from_slice(chunk.get(..n).unwrap_or_default()),
                    }
                }
                Received::Reply { reply, consumed } => {
                    let answer = reply.result().map(|r| {
                        r.registers()
                            .map(|w| w.iter().collect())
                            .unwrap_or_default()
                    });
                    self.buffer.drain(..consumed);
                    return Ok(answer);
                }
                Received::Discarded { consumed, .. } => {
                    self.buffer.drain(..consumed);
                }
                Received::Invalid { error, consumed } => {
                    self.buffer.drain(..consumed);
                    return Err(invalid(error.to_string()));
                }
                Received::Broken { length } => {
                    return Err(invalid(format!("Modbus TCP length {length}")));
                }
            }
        }
    }
}
