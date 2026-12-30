//! The household on the wire: `modbus-kit`'s sans-I/O server over the
//! household's units, one task per connection.
//!
//! The server checks every request in the specification's order before the
//! household sees it, so a malformed frame is answered or dropped there. What
//! this file adds is the socket: a cap on connections, and a connection that
//! breaks the framing being closed without touching the others.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};

use modbus_kit::server::{Handler, Served, Server};
use modbus_kit::{Exception, MAX_ADU, Span, UnitId, pdu::Words};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::household::{Household, Outcome};

/// Connections served at once. A gateway opens one or two; a test that
/// leaks them should not be able to take the household down for the next.
pub const MAX_CONNECTIONS: usize = 16;

/// Whether `host` may be bound without the caller saying they mean it.
///
/// The devices take writes without authentication, as real ones do, so
/// anything beyond this machine is an explicit choice.
#[must_use]
pub fn is_loopback(host: &IpAddr) -> bool {
    host.is_loopback()
}

/// Bind the household's port.
///
/// # Errors
/// The port is taken or the address is not this machine's; the message says
/// which and what to do.
pub async fn bind(address: SocketAddr) -> io::Result<TcpListener> {
    TcpListener::bind(address).await.map_err(|error| {
        let remedy = match error.kind() {
            io::ErrorKind::AddrInUse => format!(
                "port {} is taken — stop whatever holds it, or pass port=0 for a free one",
                address.port()
            ),
            io::ErrorKind::PermissionDenied => format!(
                "port {} needs privileges — use a port above 1023 (1502 is Modbus's)",
                address.port()
            ),
            _ => format!("cannot listen on {address}"),
        };
        io::Error::new(error.kind(), format!("{remedy}: {error}"))
    })
}

/// The household's units for the length of one request.
struct Units<'a>(&'a mut Household);

fn exception(outcome: Outcome) -> Exception {
    match outcome {
        Outcome::Accepted => Exception::ServerDeviceFailure,
        Outcome::IllegalAddress => Exception::IllegalDataAddress,
        Outcome::IllegalValue => Exception::IllegalDataValue,
        // What a gateway answers for a unit it does not front or cannot reach.
        Outcome::NoSuchUnit => Exception::GatewayTargetDeviceFailedToRespond,
    }
}

impl Handler for Units<'_> {
    fn read_holding_registers(
        &mut self,
        unit: UnitId,
        span: Span,
        out: &mut [u16],
    ) -> Result<(), Exception> {
        let words = self
            .0
            .read(unit.0, span.address(), span.count())
            .map_err(exception)?;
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
        let values: Vec<u16> = values.iter().collect();
        self.0.write(unit.0, address, &values).map_err(exception)
    }
}

/// Serve `listener` until the task is aborted.
pub async fn serve(listener: TcpListener, household: Arc<Mutex<Household>>) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok((stream, _peer)) = listener.accept().await else {
            // A transient accept error (descriptors exhausted) is not the
            // household's end; the next accept may succeed.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            // Over the cap: closed at once, which a gateway sees as a refused
            // connection rather than one that hangs.
            drop(stream);
            continue;
        };
        let household = Arc::clone(&household);
        tokio::spawn(async move {
            let _slot = slot;
            let _ = connection(stream, &household).await;
        });
    }
}

/// One connection: read, let the server answer, write the reply.
async fn connection(mut stream: TcpStream, household: &Mutex<Household>) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut server = Server::tcp();
    // At most one frame plus one read: the loop below parses everything it
    // holds before it reads again.
    let mut buffer = Vec::with_capacity(2 * MAX_ADU);
    let mut out = [0; MAX_ADU];
    loop {
        loop {
            let outcome = {
                let mut household = household.lock().unwrap_or_else(PoisonError::into_inner);
                server.receive(&buffer, &mut Units(&mut household), &mut out)
            };
            match outcome {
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
        match stream.read(&mut chunk).await? {
            0 => return Ok(()),
            n => buffer.extend_from_slice(chunk.get(..n).unwrap_or_default()),
        }
    }
}
