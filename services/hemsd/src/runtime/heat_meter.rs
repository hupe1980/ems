//! Local, read-only heat-meter observations on a dedicated wired M-Bus converter.
use std::{io, time::Duration};

use ems_drv::mbus::{Baud, Event, HeatMeter, Outcome, ReadError, frame_of};
use ems_service::Shutdown;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_serial::{ClearBuffer, SerialPort, SerialStream};

use crate::config::{HeatMeterSettings, SerialBus, SerialParity};

/// Upper bound on one readout: the reset and four telegrams of 261 bytes at 2400 Bd,
/// each request sent up to three times. A converter that never falls silent ends here.
const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// Added to every response window for a USB converter's latency.
const SLACK: Duration = Duration::from_millis(50);

/// How long the line must stay quiet before a reply is over: a USB converter delivers
/// in chunks (an FTDI latency timer is 16 ms), and a second meter answering the same
/// address must have time to show itself.
const IDLE: Duration = Duration::from_millis(40);

/// The most bytes kept for one reply; more is noise.
const MAX_REPLY: usize = 512;

/// Result of the most recent readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// First poll in progress.
    Waiting,
    /// Current qualified register available.
    Live,
    /// Converter missing, timed out, or observation expired.
    Unavailable,
    /// A different meter answered.
    WrongMeter,
    /// The wire data or heat register could not be qualified.
    InvalidReply,
}

impl State {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Waiting => "awaiting first reading",
            Self::Live => "live",
            Self::Unavailable => "unavailable · check converter and wiring",
            Self::WrongMeter => "unexpected meter · check address, manufacturer and ID",
            Self::InvalidReply => {
                "invalid reply · check meter status and supported register profile"
            }
        }
    }
}

/// Installer diagnostics. The decimal counter is carried as a string on the wire.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Reading {
    /// Commissioned M-Bus primary address.
    pub address: u8,
    /// Commissioned FLAG code.
    pub manufacturer: String,
    /// Commissioned eight-digit meter ID.
    pub meter_id: String,
    /// Readout status.
    pub state: State,
    /// Current cumulative delivered thermal energy in exact Wh.
    pub delivered_heat_wh: Option<String>,
    /// Gateway receipt time of the last successful read in Unix seconds.
    pub last_read_at: Option<i64>,
}

/// Handle to the latest reading.
#[derive(Clone)]
pub struct Observer(watch::Receiver<(Reading, Instant)>);

impl Observer {
    /// Start polling a dedicated local converter.
    ///
    /// # Errors
    /// Returns an error for an invalid converter, polling interval or meter identity.
    pub fn start(point: &HeatMeterSettings, shutdown: Shutdown) -> anyhow::Result<Self> {
        let meter = point.binding().map_err(anyhow::Error::msg)?;
        let period = Duration::from_secs(point.poll_s);
        let initial = Reading {
            address: point.address,
            manufacturer: point.manufacturer.clone(),
            meter_id: point.meter_id.clone(),
            state: State::Waiting,
            delivered_heat_wh: None,
            last_read_at: None,
        };
        let (tx, rx) = watch::channel((initial, Instant::now()));
        // `binding` admits only 2400 and 9600, both of which mbus-kit knows.
        let baud = Baud::try_from(point.baud).unwrap_or(Baud::B2400);
        let bus = SerialBus {
            path: point.path.clone(),
            baud: point.baud,
            parity: SerialParity::Even,
            stop_bits: 1,
        };
        tokio::spawn(ems_service::shutdown::until(shutdown, async move {
            let mut port = None;
            loop {
                let result = timeout(READ_TIMEOUT, async {
                    if port.is_none() {
                        port = Some(super::serial::open(&bus).map_err(|_| State::Unavailable)?);
                    }
                    let tty = port.as_mut().ok_or(State::Unavailable)?;
                    read(tty, meter, baud).await
                })
                .await
                .unwrap_or(Err(State::Unavailable));
                if result.is_err() {
                    port = None;
                }
                tx.send_modify(|(reading, expiry)| match result {
                    Ok(wh) => {
                        reading.state = State::Live;
                        reading.delivered_heat_wh = Some(wh);
                        reading.last_read_at =
                            Some(time::OffsetDateTime::now_utc().unix_timestamp());
                        *expiry = Instant::now() + period + READ_TIMEOUT;
                    }
                    Err(state) => {
                        reading.state = state;
                        reading.delivered_heat_wh = None;
                    }
                });
                sleep(period).await;
            }
        }));
        Ok(Self(rx))
    }

    /// Return only values qualified within the configured freshness window.
    #[must_use]
    pub fn reading(&self) -> Reading {
        let (mut reading, expiry) = self.0.borrow().clone();
        if reading.state == State::Live
            && (Instant::now() >= expiry || self.0.has_changed().is_err())
        {
            reading.state = State::Unavailable;
            reading.delivered_heat_wh = None;
        }
        reading
    }
}

/// One readout, driven by mbus-kit's state machine.
async fn read(tty: &mut SerialStream, meter: HeatMeter, baud: Baud) -> Result<String, State> {
    let mut readout = meter.readout();
    let mut telegrams = Vec::new();
    while let Some(request) = readout.next_request() {
        tty.clear(ClearBuffer::Input)
            .map_err(|_| State::Unavailable)?;
        tty.write_all(request.bytes())
            .await
            .map_err(|_| State::Unavailable)?;
        if !request.expects_reply() {
            readout.timeout(&[]);
            continue;
        }
        let window = transfer(request.bytes().len(), baud)
            + Duration::from_millis(u64::from(request.timeout_ms(baud)))
            + SLACK;
        let reply = receive(tty, request.bytes(), window, baud)
            .await
            .map_err(|_| State::Unavailable)?;
        let frame = frame_of(&reply);
        let event = match frame {
            Some(frame) => readout.reply(frame),
            None => readout.timeout(&reply),
        };
        if let Event::Telegram(_) = event {
            telegrams.push(frame.unwrap_or_default().to_vec());
        }
    }
    let result = match readout.outcome() {
        Some(Outcome::Complete) => meter.delivered_wh(telegrams.iter().map(Vec::as_slice)),
        outcome => Err(meter.explain(outcome)),
    };
    result
        .map(|wh| wh.to_string())
        .map_err(|error| match error {
            ReadError::Silent => State::Unavailable,
            ReadError::Identity => State::WrongMeter,
            ReadError::Frame | ReadError::Register => State::InvalidReply,
        })
}

/// Everything that arrives for one request until the line falls quiet, without the
/// converter's echo of the request.
///
/// The first byte must come within `window`; after that the reply is over once the line
/// has been quiet for [`IDLE`] plus three characters. Reading on past the first frame is
/// the point: bytes behind it are a second meter on the same address.
async fn receive(
    tty: &mut SerialStream,
    sent: &[u8],
    window: Duration,
    baud: Baud,
) -> io::Result<Vec<u8>> {
    let idle = IDLE + transfer(3, baud);
    let mut first = Instant::now() + window;
    let hard = first + transfer(MAX_REPLY, baud) + idle;
    let mut rx = Vec::new();
    let mut echo = true;
    let mut chunk = [0; 256];
    loop {
        let until = if rx.is_empty() {
            first
        } else {
            Instant::now() + idle
        }
        .min(hard);
        let n = match timeout_at(until, tty.read(&mut chunk)).await {
            Err(_) | Ok(Ok(0)) => return Ok(rx),
            Ok(Ok(n)) => n,
            Ok(Err(error)) => return Err(error),
        };
        rx.extend_from_slice(&chunk[..n]);
        // Some level converters echo the request before the response.
        if echo {
            if rx.starts_with(sent) {
                rx.drain(..sent.len());
                echo = false;
                first = first.max(Instant::now() + idle);
            } else if !sent.starts_with(&rx) {
                echo = false;
            }
        }
        if rx.len() >= MAX_REPLY || Instant::now() >= hard {
            return Ok(rx);
        }
    }
}

/// How long `bytes` take on the line at `baud`: 11 bits each for 8E1.
fn transfer(bytes: usize, baud: Baud) -> Duration {
    let bits = u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(11);
    Duration::from_millis(bits.saturating_mul(1000) / u64::from(baud.bits_per_second()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_or_stopped_observer_withholds_the_last_total() {
        // SR-169. The API's freshness bound also holds if the worker stops scheduling polls.
        let live = Reading {
            address: 17,
            manufacturer: "KAM".into(),
            meter_id: "06855817".into(),
            state: State::Live,
            delivered_heat_wh: Some("0".into()),
            last_read_at: Some(123),
        };
        let (sender, receiver) = watch::channel((live, Instant::now() + READ_TIMEOUT));
        let observer = Observer(receiver);
        assert_eq!(observer.reading().delivered_heat_wh.as_deref(), Some("0"));
        sender.send_modify(|(_, expiry)| *expiry = Instant::now());
        let stale = observer.reading();
        assert_eq!(stale.state, State::Unavailable);
        assert_eq!(stale.delivered_heat_wh, None);
        assert_eq!(stale.last_read_at, Some(123));
        sender.send_modify(|(_, expiry)| *expiry = Instant::now() + READ_TIMEOUT);
        drop(sender);
        assert_eq!(observer.reading().state, State::Unavailable);
    }
}
