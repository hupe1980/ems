//! Which device answers at an address, and what it can be read as.
//!
//! Asked during commissioning and by `hemsd device read`, and asked again
//! before a confirmed installation is started. Only reads, only on a private
//! network, only on [`MODBUS_PORTS`], and only for `PROBE_TIMEOUT`.
//!
//! Where the port or the unit is not given, the ones the device profiles name
//! are tried, then those SunSpec devices use. A profile is tried first: a
//! device that has one also says which registers mean what on this model, which
//! its SunSpec block often leaves out.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use ems_drv::modbus::frame::{self, Request, ResponseBody};
use ems_drv::modbus::map::{Answers, Read};
use ems_drv::modbus::probe::{self, Probe};
use ems_drv::modbus::profile::{Evidence, Profile, kind_name};
use ems_drv::modbus::{Cadence, Kind, SunSpec};
use ems_drv::{AssetId, Driver, DriverEvent, LinkState, Measurement};
use serde::Serialize;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The ports a probe may dial: Modbus TCP's own, and the 1502 that KOSTAL and
/// many SolarEdge installations use. These two and no other.
pub const MODBUS_PORTS: [u16; 2] = [502, 1502];

/// How long one host has to answer everything a probe asks.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// How long one request waits. A device that does not know a unit often says
/// nothing at all, and the next one has to get its turn.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(600);

/// The units a SunSpec device is looked for at on each port: 1 everywhere, and
/// 71, where KOSTAL inverters without a profile answer.
const SUNSPEC_UNITS: [(u16, &[u8]); 2] = [(502, &[1]), (1502, &[1, 71])];

/// What a device says it is, and what this box can read it as.
///
/// Everything here came off the wire from a device nobody has authenticated —
/// Modbus has no way to — so it is a claim to show an installer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct DeviceIdentity {
    /// Who made it.
    pub manufacturer: String,
    /// Its model.
    pub model: String,
    /// Its firmware version; empty where it states none.
    pub version: String,
    /// Its serial number; empty where it states none.
    pub serial: String,
    /// What it can be read as: `meter`, `pv`, `battery`.
    pub reads: Vec<&'static str>,
    /// The device profile that knows it. `None` for a device read over SunSpec.
    pub profile: Option<&'static str>,
    /// What the profile was checked against: `manual` for the manufacturer's
    /// document, `recorded` where a real device was recorded as well.
    pub evidence: Option<&'static str>,
    /// The SunSpec model its output is read from, where it is read over SunSpec.
    pub inverter_model: Option<u16>,
    /// Whether this box can limit its production.
    pub can_limit: bool,
}

impl DeviceIdentity {
    /// Whether the device can be read as `kind`.
    #[must_use]
    pub fn serves(&self, kind: Kind) -> bool {
        self.reads.contains(&kind_name(kind))
    }

    /// The profile that knows it.
    #[must_use]
    pub fn profile(&self) -> Option<&'static Profile> {
        self.profile.and_then(Profile::find)
    }

    /// Manufacturer, model and serial number on one line.
    #[must_use]
    pub fn label(&self) -> String {
        let serial = if self.serial.is_empty() {
            String::new()
        } else {
            format!(" · {}", self.serial)
        };
        format!("{} {}{serial}", self.manufacturer, self.model)
    }
}

impl From<&probe::Identity> for DeviceIdentity {
    fn from(id: &probe::Identity) -> Self {
        let reads = [
            (id.connection_meter, Kind::Meter),
            (id.inverter_model.is_some(), Kind::Inverter),
            (id.storage_meter, Kind::Battery),
        ];
        Self {
            manufacturer: id.manufacturer.clone(),
            model: id.model.clone(),
            version: id.version.clone(),
            serial: id.serial.clone(),
            reads: reads
                .into_iter()
                .filter(|(can, _)| *can)
                .map(|(_, kind)| kind_name(kind))
                .collect(),
            profile: None,
            evidence: None,
            inverter_model: id.inverter_model,
            can_limit: id.supports_pv_driver(),
        }
    }
}

/// How an [`Evidence`] is written.
#[must_use]
pub const fn evidence_name(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::Manual => "manual",
        Evidence::Recorded => "recorded",
    }
}

/// A device that was recognised, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where it answered.
    pub address: SocketAddr,
    /// The Modbus unit it answered as.
    pub unit: u8,
    /// What it says it is.
    pub identity: DeviceIdentity,
}

/// Whether `ip` is on a network a household owns: RFC 1918, link-local,
/// loopback, or IPv6 unique-local.
#[must_use]
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Which device answers at `ip`. `port` and `unit` are tried where given, and
/// the usual ones where not.
pub async fn recognise(ip: IpAddr, port: Option<u16>, unit: Option<u8>) -> Option<Found> {
    if !is_private(ip) {
        return None;
    }
    // The two ports at once, each on its own connection: a port nobody listens
    // on may take the whole time to say nothing.
    let [plain, other] = MODBUS_PORTS.map(|p| async move {
        if port.is_some_and(|wanted| wanted != p) {
            return None;
        }
        tokio::time::timeout(
            PROBE_TIMEOUT,
            at_port(SocketAddr::new(ip, p), port.is_some(), unit),
        )
        .await
        .ok()
        .flatten()
    });
    let (plain, other) = tokio::join!(plain, other);
    plain.or(other)
}

/// What answers at a place a device was recognised at, asked the same way it
/// was then: by its profile, or over SunSpec where it has none.
pub(super) async fn again(
    address: SocketAddr,
    unit: u8,
    profile: Option<&str>,
) -> Option<DeviceIdentity> {
    let ask = async {
        let mut device = Connection::open(address).await?;
        device.unit = unit;
        match profile {
            Some(id) => device.profiled(Profile::find(id)?).await,
            None => device.sunspec().await.map(|id| DeviceIdentity::from(&id)),
        }
    };
    if !is_private(address.ip()) {
        return None;
    }
    tokio::time::timeout(PROBE_TIMEOUT, ask)
        .await
        .ok()
        .flatten()
}

pub(crate) async fn at_port(
    address: SocketAddr,
    port_given: bool,
    unit: Option<u8>,
) -> Option<Found> {
    let mut device = Connection::open(address).await?;
    for profile in Profile::all() {
        // A port somebody named may be one the owner set, so every profile is
        // tried there.
        if !port_given && profile.port() != address.port() {
            continue;
        }
        device.unit = unit.unwrap_or_else(|| profile.unit());
        if let Some(identity) = device.profiled(profile).await {
            return Some(Found {
                address,
                unit: device.unit,
                identity,
            });
        }
    }
    let usual = SUNSPEC_UNITS
        .iter()
        .find(|(port, _)| *port == address.port())
        .map_or(&[1][..], |(_, units)| units);
    let given = unit.map(|u| [u]);
    for unit in given.as_ref().map_or(usual, |u| &u[..]) {
        device.unit = *unit;
        if let Some(identity) = device.sunspec().await {
            return Some(Found {
                address,
                unit: *unit,
                identity: DeviceIdentity::from(&identity),
            });
        }
    }
    None
}

/// One connection that asks one thing at a time.
pub(crate) struct Connection {
    stream: TcpStream,
    buffer: Vec<u8>,
    transaction: u16,
    unit: u8,
}

impl Connection {
    async fn open(address: SocketAddr) -> Option<Self> {
        Some(Self {
            stream: TcpStream::connect(address).await.ok()?,
            buffer: Vec::with_capacity(260),
            transaction: 0,
            unit: 1,
        })
    }

    /// The same for a device that was recognised.
    pub(crate) async fn to(found: &Found) -> Option<Self> {
        let mut device = tokio::time::timeout(PROBE_TIMEOUT, Self::open(found.address))
            .await
            .ok()??;
        device.unit = found.unit;
        Some(device)
    }

    /// The next transaction identifier, never zero.
    fn next(&mut self) -> u16 {
        self.transaction = self.transaction.wrapping_add(1).max(1);
        self.transaction
    }

    /// Send `request` and wait for its answer. `None` where none came in time.
    async fn ask(&mut self, request: &Request) -> Option<ResponseBody> {
        tokio::time::timeout(ANSWER_TIMEOUT, self.exchange(request))
            .await
            .ok()
            .flatten()
    }

    async fn exchange(&mut self, request: &Request) -> Option<ResponseBody> {
        self.stream.write_all(request.bytes()).await.ok()?;
        loop {
            match frame::decode(&self.buffer, Some(request)) {
                Ok(frame::Decoded::Reply(response, used)) => {
                    self.buffer.drain(..used);
                    return Some(response.body);
                }
                // The late answer to a request that was given up on.
                Ok(frame::Decoded::Discarded(used, _)) => {
                    self.buffer.drain(..used);
                    continue;
                }
                Ok(frame::Decoded::NeedMore) => {}
                Err(_) => {
                    self.buffer.clear();
                    return None;
                }
            }
            let mut chunk = [0u8; 260];
            let read = self.stream.read(&mut chunk).await.ok()?;
            // Bounded: a Modbus TCP frame is at most 260 bytes, and whatever is
            // on the other end chose how much to send.
            if read == 0 || self.buffer.len() + read > 4 * 260 {
                return None;
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    /// Ask for each of `reads` and note what was answered.
    pub(crate) async fn read(&mut self, reads: &[Read], into: &mut Answers) {
        for read in reads {
            if into.contains_key(read) {
                continue;
            }
            let transaction = self.next();
            let Ok(request) =
                Request::read(transaction, self.unit, read.space, read.address, read.count)
            else {
                continue;
            };
            if let Some(ResponseBody::Registers(words)) = self.ask(&request).await {
                into.insert(*read, words);
            }
        }
    }

    /// Whether `profile` knows this device.
    async fn profiled(&mut self, profile: &'static Profile) -> Option<DeviceIdentity> {
        let [model, serial] = profile.identity_reads().ok()?;
        let mut answers = Answers::new();
        self.read(&[model], &mut answers).await;
        profile.recognise(&answers)?;
        // A serial number that did not arrive is not an empty one: it is what
        // the device is recognised by after the restart.
        let mut heard = false;
        for _ in 0..3 {
            let transaction = self.next();
            let request = Request::read(
                transaction,
                self.unit,
                serial.space,
                serial.address,
                serial.count,
            )
            .ok()?;
            if let Some(body) = self.ask(&request).await {
                if let ResponseBody::Registers(words) = body {
                    answers.insert(serial, words);
                }
                heard = true;
                break;
            }
        }
        if !heard {
            return None;
        }
        let known = profile.recognise(&answers)?;
        Some(DeviceIdentity {
            manufacturer: profile.manufacturer.clone(),
            model: known.model,
            version: String::new(),
            serial: known.serial,
            reads: profile.kinds().map(kind_name).collect(),
            profile: Some(&profile.id),
            evidence: Some(evidence_name(profile.evidence())),
            inverter_model: None,
            can_limit: false,
        })
    }

    /// Whether a SunSpec device answers as this unit.
    async fn sunspec(&mut self) -> Option<probe::Identity> {
        let mut probe = Probe::new(self.unit);
        loop {
            let transaction = self.next();
            let Some(request) = probe.request(transaction) else {
                break;
            };
            let answer = self.ask(&request).await?;
            probe.answer(&answer);
        }
        probe.found().cloned()
    }

    /// What the device measures as `kind`, read over SunSpec by the driver a
    /// running box would use.
    pub(crate) async fn sunspec_reading(&mut self, kind: Kind) -> Option<Measurement> {
        let asset = AssetId::new("device").ok()?;
        let mut driver = SunSpec::new(asset, self.unit, Cadence::default())
            .reading_as(kind)
            .listening_only();
        let now = OffsetDateTime::now_utc;
        driver.on_link(LinkState::Up, now());
        let whole = async {
            let mut chunk = [0u8; 260];
            loop {
                while let Some(bytes) = driver.poll_transmit() {
                    self.stream.write_all(&bytes).await.ok()?;
                }
                let read = self.stream.read(&mut chunk).await.ok()?;
                if read == 0 || driver.on_bytes(&chunk[..read], now()).is_err() {
                    return None;
                }
                while let Some(event) = driver.poll_event() {
                    if let DriverEvent::Measured(m) = event {
                        return Some(m);
                    }
                }
            }
        };
        tokio::time::timeout(PROBE_TIMEOUT, whole).await.ok()?
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ems_drv::modbus::map::Order;
    use ems_drv::testing::{FakeRegisters, FakeSunSpec, zeroed};

    /// A device that answers with `respond` on a port of its own, one request
    /// at a time.
    pub(crate) async fn serve(
        mut respond: impl FnMut(&[u8]) -> Vec<u8> + Send + 'static,
    ) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("its address");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 12];
                while stream.read_exact(&mut request).await.is_ok() {
                    let answer = respond(&request);
                    if stream.write_all(&answer).await.is_err() {
                        break;
                    }
                }
            }
        });
        address
    }

    #[tokio::test]
    async fn a_profiled_device_is_recognised_at_its_own_unit() {
        for (mut device, profile, unit, serial) in [
            (FakeRegisters::sungrow_sh(), "sungrow-sh", 1, "A2290100001"),
            (
                FakeRegisters::kostal_plenticore(Order::Little),
                "kostal-plenticore",
                71,
                "90212ABC00012",
            ),
        ] {
            let address = serve(move |r| device.respond(r)).await;
            let found = at_port(address, true, None).await.expect("recognised");
            assert_eq!(found.unit, unit);
            assert_eq!(found.identity.profile, Some(profile));
            assert_eq!(found.identity.serial, serial);
            assert_eq!(found.identity.reads, ["meter", "pv", "battery"]);
            assert!(!found.identity.can_limit, "a profile only reads");
        }
    }

    #[tokio::test]
    async fn a_device_without_a_profile_is_recognised_over_sunspec() {
        let mut device = FakeSunSpec::new()
            .model(1, vec![0; 66])
            .model(103, zeroed(103))
            .model(123, zeroed(123));
        let address = serve(move |r| device.respond(r)).await;
        let found = at_port(address, true, Some(1)).await.expect("recognised");
        assert_eq!(found.identity.profile, None);
        assert_eq!(found.identity.reads, ["pv"]);
        assert!(found.identity.can_limit);
        let mut device = Connection::to(&found).await.expect("connected");
        let reading = device.sunspec_reading(Kind::Inverter).await;
        assert!(reading.is_some_and(|m| m.power.is_some()));
    }

    /// A device reviewed over SunSpec is asked over SunSpec after the restart,
    /// whatever else it would answer, and one with a profile by that profile.
    #[tokio::test]
    async fn a_reviewed_device_is_asked_the_same_way_again() {
        let mut registers = FakeRegisters::kostal_plenticore(Order::Little);
        let mut sunspec = FakeSunSpec::new()
            .model(1, vec![0; 66])
            .model(203, zeroed(203));
        let address = serve(move |r| {
            // The profile answers as unit 71, SunSpec as unit 1.
            if r[6] == 71 {
                registers.respond(r)
            } else {
                sunspec.respond(r)
            }
        })
        .await;
        let profiled = again(address, 71, Some("kostal-plenticore")).await;
        assert_eq!(profiled.and_then(|d| d.profile), Some("kostal-plenticore"));
        let plain = again(address, 1, None).await.expect("it answers");
        assert_eq!((plain.profile, plain.reads), (None, vec!["meter"]));
    }

    /// The serial number is what a device is recognised by after the restart,
    /// so one lost answer must not read as a device without one.
    #[tokio::test]
    async fn a_serial_number_that_was_lost_once_is_asked_for_again() {
        let mut device = FakeRegisters::sungrow_sh();
        let mut lost = false;
        let address = serve(move |r| {
            if u16::from_be_bytes([r[10], r[11]]) == 10 && !lost {
                lost = true;
                return Vec::new();
            }
            device.respond(r)
        })
        .await;
        let found = at_port(address, true, None).await.expect("recognised");
        assert_eq!(found.identity.serial, "A2290100001");
    }

    /// SR-223: whatever accepts and says nothing does not hold the box.
    #[tokio::test]
    async fn a_host_that_never_answers_is_left_after_a_fixed_time() {
        let address = serve(|_| Vec::new()).await;
        let begun = std::time::Instant::now();
        let found = tokio::time::timeout(PROBE_TIMEOUT, at_port(address, true, None)).await;
        assert!(found.ok().flatten().is_none());
        assert!(begun.elapsed() <= PROBE_TIMEOUT + Duration::from_millis(500));
    }

    /// SR-223: no socket is opened off the household's own network.
    #[tokio::test]
    async fn a_public_address_or_another_port_is_never_dialled() {
        let public = "192.0.2.1".parse().expect("an address");
        assert_eq!(recognise(public, None, None).await, None);
        let mut device = FakeRegisters::sungrow_sh();
        let address = serve(move |r| device.respond(r)).await;
        assert_eq!(
            recognise(address.ip(), Some(address.port()), None).await,
            None
        );
    }
}
