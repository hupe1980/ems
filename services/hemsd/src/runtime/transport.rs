//! One socket and the drivers behind it, for as long as the process lives.
//!
//! The drivers are sans-I/O: bytes and a clock in, events and bytes out. This is
//! the other half — the task that owns a socket, gives each driver the bytes
//! that arrived for it, wakes it when nothing did, writes back whatever it
//! produced, and reconnects when the connection goes.
//!
//! Drivers at the same address share the socket, because a hybrid inverter is
//! several assets and its communication module takes few connections. What keeps
//! their requests apart is [`ems_drv::modbus::line::Line`].
//!
//! # The loop, and the two things that are easy to get wrong
//!
//! ```text
//! loop {
//!     socket = connect().await   // backing off, for ever
//!     for each asset: registry.on_link(asset, Up, now)
//!     loop {
//!         line.push(registry.poll_transmit_of(asset)); socket.write(line.transmit())
//!         select {
//!             n = socket.read()         => registry.on_bytes(line.receive(..), now)
//!             _ = sleep_until(deadline) => registry.on_timeout_of(asset, now)
//!         }
//!     }
//!     for each asset: registry.on_link(asset, Down, now)
//! }
//! ```
//!
//! **A reconnect is told to the driver.** Nothing in a stream of bytes says the
//! socket underneath it is a new one, and the first bytes of a fresh connection
//! look exactly like the continuation of the old one — so a half-frame left over
//! from before the drop makes the whole stream decode at an offset. That is what
//! [`ems_drv::Driver::on_link`] is for, and it is why the transport calls it on
//! both edges rather than only on failure.
//!
//! **A deadline that has already passed is not a sleep.** `poll_deadline` is a
//! wall-clock instant, and a driver whose deadline is in the past wants waking
//! *now*. Computing `deadline − now` as an unsigned duration and sleeping for it
//! is how a timeout becomes a seventy-year wait; this saturates at zero instead.
//!
//! # Why it never gives up
//!
//! A household gateway box is not a request that can fail. An inverter that is
//! off overnight, a wallbox on a switched socket, a Wi-Fi bridge somebody
//! unplugged — all of them come back, and a driver task that exited on the third
//! attempt would leave the guard assuming a nameplate for the rest of the year.
//! So the backoff is bounded and the loop is not.

use std::sync::Arc;

use ems_drv::LinkState;
use ems_drv::modbus::line::Line;
use ems_service::Shutdown;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

use crate::drivers::{Attached, DriverId, Registry};

/// The shared driver set.
pub type Shared = Arc<Mutex<Registry>>;

/// How long to wait between connection attempts.
///
/// The wait doubles after every attempt that came to nothing and goes back to
/// the shortest only after a session in which the device **said something**. A
/// connect that succeeds is not enough: a Modbus gateway whose client slots are
/// all taken accepts the socket and closes it at once, and resetting on the
/// connect would retry it every second for ever.
#[derive(Debug, Clone, Copy)]
struct Backoff {
    /// How long to wait before the first retry.
    min: std::time::Duration,
    /// And the longest.
    max: std::time::Duration,
}

/// A minute rather than an hour at the top: the thing on the other end is on
/// the same household network, and a box that waited an hour to notice an
/// inverter had come back would spend that hour planning around a device it
/// could not hear.
const BACKOFF: Backoff = Backoff {
    min: std::time::Duration::from_secs(1),
    max: std::time::Duration::from_secs(60),
};

/// The longest a connected driver goes unwoken. See `session`.
const MAX_SLEEP: std::time::Duration = std::time::Duration::from_secs(1);

/// How much is read from a socket at a time.
///
/// Modbus TCP frames are at most 260 bytes and SPINE datagrams are a few
/// kilobytes; the driver reassembles whatever arrives, so this is a buffer size
/// rather than a protocol limit.
const READ_BUFFER: usize = 8 * 1024;

/// Connect to the Modbus device at `address`, run its drivers against it, and
/// keep doing so.
///
/// Returns when `shutdown` is triggered, and not before — there is no error
/// path, and that is the design rather than an omission: see the module note on
/// why a household gateway box is not a request that can fail.
pub async fn modbus_tcp(registry: Shared, on: Vec<Attached>, address: String, shutdown: Shutdown) {
    reconnecting(registry, on, address, shutdown, BACKOFF).await;
}

async fn reconnecting(
    registry: Shared,
    on: Vec<Attached>,
    address: String,
    shutdown: Shutdown,
    schedule: Backoff,
) {
    let assets = on
        .iter()
        .map(|a| a.asset.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let mut backoff = schedule.min;
    loop {
        if shutdown.is_triggered() {
            return;
        }
        let stream = tokio::select! {
            biased;
            () = shutdown.clone().wait() => return,
            connected = TcpStream::connect(&address) => connected,
        };
        let stream = match stream {
            Ok(stream) => {
                // Nagle's algorithm holds a small write back waiting for a
                // second one. Every frame here is small and every one of them is
                // a request whose answer the driver is timing, so the delay
                // lands directly on the control loop's latency.
                let _ = stream.set_nodelay(true);
                tracing::info!(%assets, %address, "connected");
                stream
            }
            Err(error) => {
                tracing::warn!(%assets, %address, %error, retry_in_s = backoff.as_secs(), "could not connect");
                tokio::select! {
                    () = shutdown.clone().wait() => return,
                    () = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(schedule.max);
                continue;
            }
        };

        if session(&registry, &on, &assets, stream, &shutdown).await {
            backoff = schedule.min;
        }
        link(&registry, &on, LinkState::Down).await;
        if shutdown.is_triggered() {
            return;
        }
        tracing::warn!(%assets, %address, "the link went down");
        tokio::select! {
            () = shutdown.clone().wait() => return,
            () = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(schedule.max);
    }
}

/// Give a driver its clock, and nothing else.
///
/// For a driver this build has no transport for — today that is the EEBUS
/// Controllable System, whose SHIP session is blocked upstream. It would be
/// tempting to leave such a driver alone until there is a socket for it, and
/// that is exactly what makes its state a lie.
///
/// The LPC machine has five states and every transition out of the first one is
/// a **timer**. A Controllable System nobody ticks stays in `Init` for ever —
/// where `effective_limit` is the failsafe value — so a box would hold the
/// household at its `[A1 4.5.2]` minimum indefinitely on the strength of an
/// implementation accident, and no rule asks for that. Given its clock, the same
/// machine does what the specification says: with no Energy Guard ever in
/// contact it goes `UnlimitedAutonomous` after the heartbeat window
/// (`[LPC-922]` — a limit nobody is maintaining does not last for ever), and it
/// **reports** that, which is what the evidence record and the screen need.
///
/// It is not a substitute for the transport, and nothing here pretends it is:
/// the readiness probe says the box cannot hear a reduction. What it buys is
/// that the state the box reports is the state the machine is actually in.
pub async fn clock_only(registry: Shared, driver: DriverId, shutdown: Shutdown) {
    loop {
        let deadline = registry.lock().await.deadline_of(driver);
        let wait = deadline.map_or(
            // No deadline at all: nothing to wake for, so wait for the shutdown.
            // A driver in this state is inert by its own account.
            std::time::Duration::from_secs(60),
            |at| std::time::Duration::try_from(at - now()).unwrap_or(std::time::Duration::ZERO),
        );
        tokio::select! {
            biased;
            () = shutdown.clone().wait() => return,
            () = tokio::time::sleep(wait) => {
                registry.lock().await.on_timeout_of(driver, now());
            }
        }
    }
}

/// Tell every driver on a connection what became of it.
async fn link(registry: &Shared, on: &[Attached], state: LinkState) {
    let mut registry = registry.lock().await;
    for attached in on {
        registry.on_link(attached.driver, state, now());
    }
}

/// One connection, from the handshake to whatever ends it.
///
/// Returns whether the device sent anything, which is what tells a working
/// device that dropped from one that only accepts and closes.
async fn session(
    registry: &Shared,
    on: &[Attached],
    assets: &str,
    mut stream: TcpStream,
    shutdown: &Shutdown,
) -> bool {
    link(registry, on, LinkState::Up).await;
    let mut line: Line<DriverId> = Line::new();
    let mut buffer = vec![0_u8; READ_BUFFER];
    let mut heard = false;

    loop {
        // Everything the drivers want to say goes out first, so a driver that
        // has just been woken does not have to wait for the next read to be
        // heard. A write that fails ends the session: the socket is gone and the
        // bytes the drivers produced are lost, which the reconnect will notice
        // because they are told the link dropped.
        let mut deadline = None;
        {
            let mut registry = registry.lock().await;
            for attached in on {
                while let Some(bytes) = registry.poll_transmit_of(attached.driver) {
                    line.push(attached.driver, bytes);
                }
                deadline = earlier(deadline, registry.deadline_of(attached.driver));
            }
        }
        while let Some(bytes) = line.transmit(now()) {
            if let Err(error) = stream.write_all(&bytes).await {
                tracing::warn!(%assets, %error, "the write failed");
                return heard;
            }
        }
        let wait = wake_in(earlier(deadline, line.deadline()), now());

        tokio::select! {
            biased;
            () = shutdown.clone().wait() => return heard,
            read = stream.read(&mut buffer) => match read {
                Ok(0) => {
                    tracing::info!(%assets, "the peer closed the connection");
                    return heard;
                }
                Ok(n) => {
                    heard = true;
                    let answers = match line.receive(&buffer[..n]) {
                        Ok(answers) => answers,
                        Err(error) => {
                            // Where one frame ends and the next begins is lost,
                            // and only a new connection starts at a boundary.
                            tracing::warn!(%assets, %error, "the stream is not Modbus TCP any more");
                            return heard;
                        }
                    };
                    let mut registry = registry.lock().await;
                    for (driver, frame) in answers {
                        if let Err(error) = registry.on_bytes(driver, &frame, now()) {
                            // An answer a driver cannot use is a device, not an
                            // outage, and dropping the connection for one would
                            // turn a noisy gateway into a device that is never
                            // read at all.
                            let asset = on.iter().find(|a| a.driver == driver).map(|a| &a.asset);
                            tracing::warn!(asset = asset.map(tracing::field::display), %error, "the answer could not be used");
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(%assets, %error, "the read failed");
                    return heard;
                }
            },
            () = tokio::time::sleep(wait) => {
                let mut registry = registry.lock().await;
                for attached in on {
                    registry.on_timeout_of(attached.driver, now());
                }
            }
        }
    }
}

/// The earlier of two deadlines, either of which may be missing.
fn earlier(
    a: Option<time::OffsetDateTime>,
    b: Option<time::OffsetDateTime>,
) -> Option<time::OffsetDateTime> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// How long a connected driver may sleep before it is woken.
///
/// A deadline already passed means now: an unsigned conversion of a negative
/// duration is a seventy-year wait, so it saturates at zero. And never longer
/// than [`MAX_SLEEP`], whatever the deadline says, because it is wall-clock
/// time: a clock corrected an hour back would otherwise turn the next wake into
/// an hour's sleep. Woken, the driver sees the step and rebases its deadlines.
fn wake_in(
    deadline: Option<time::OffsetDateTime>,
    now: time::OffsetDateTime,
) -> std::time::Duration {
    deadline.map_or(MAX_SLEEP, |at| {
        std::time::Duration::try_from(at - now)
            .unwrap_or(std::time::Duration::ZERO)
            .min(MAX_SLEEP)
    })
}

/// The wall clock, in one place.
///
/// The whole reason the drivers and the control planes take time as a parameter
/// is that this call exists in as few places as possible; `just purity` fails
/// the build if one of them reaches for it.
fn now() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ems_core::prelude::AssetId;

    const T: time::OffsetDateTime = time::macros::datetime!(2026-05-15 12:00:00 UTC);

    #[test]
    fn a_deadline_that_has_passed_wakes_the_driver_at_once() {
        assert_eq!(
            wake_in(Some(T - time::Duration::seconds(5)), T),
            std::time::Duration::ZERO
        );
    }

    #[test]
    fn a_deadline_a_clock_step_put_an_hour_away_is_never_slept_for() {
        assert_eq!(wake_in(Some(T + time::Duration::hours(1)), T), MAX_SLEEP);
    }

    #[test]
    fn a_driver_with_no_deadline_is_still_woken() {
        assert_eq!(wake_in(None, T), MAX_SLEEP);
    }

    /// A grid driver that remembers every link edge it is told about.
    #[derive(Debug)]
    struct Edges {
        asset: AssetId,
        seen: Arc<std::sync::Mutex<Vec<LinkState>>>,
    }

    impl ems_drv::Driver for Edges {
        fn asset(&self) -> &AssetId {
            &self.asset
        }
        fn capabilities(&self) -> ems_drv::DriverCapabilities {
            ems_drv::DriverCapabilities::grid()
        }
        fn on_link(&mut self, state: LinkState, _: time::OffsetDateTime) {
            self.seen.lock().expect("not poisoned").push(state);
        }
        fn on_bytes(
            &mut self,
            _: &[u8],
            _: time::OffsetDateTime,
        ) -> Result<(), ems_drv::DriverError> {
            Ok(())
        }
        fn on_timeout(&mut self, _: time::OffsetDateTime) {}
        fn command(
            &mut self,
            _: &ems_core::setpoint::Command,
            _: time::OffsetDateTime,
        ) -> Result<(), ems_drv::DriverError> {
            Ok(())
        }
        fn poll_event(&mut self) -> Option<ems_drv::DriverEvent> {
            None
        }
        fn poll_transmit(&mut self) -> Option<Vec<u8>> {
            None
        }
        fn poll_deadline(&self) -> Option<time::OffsetDateTime> {
            None
        }
    }

    /// Run the reconnect loop against a device that accepts `n` connections,
    /// sending `greeting` on each before it closes it, and return the gaps
    /// between the connections and the link edges the driver saw.
    async fn against_a_dropping_device(
        n: usize,
        greeting: &'static [u8],
        schedule: Backoff,
    ) -> (Vec<std::time::Duration>, Vec<LinkState>) {
        use tokio::io::AsyncWriteExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("bound").to_string();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let site = crate::site::Household::build(&crate::HouseholdConfig::default())
            .expect("the reference household")
            .site;
        let mut registry = Registry::new();
        let asset = AssetId::new("grid").expect("an id");
        let driver = registry
            .register(
                Box::new(Edges {
                    asset: asset.clone(),
                    seen: seen.clone(),
                }),
                &site,
            )
            .expect("a grid driver needs no asset");
        let (shutdown, trigger) = Shutdown::channel();
        let task = tokio::spawn(reconnecting(
            Arc::new(Mutex::new(registry)),
            vec![Attached { driver, asset }],
            address,
            shutdown,
            schedule,
        ));

        let mut accepted = Vec::new();
        for _ in 0..n {
            let (mut socket, _) = listener.accept().await.expect("a connection");
            accepted.push(tokio::time::Instant::now());
            let _ = socket.write_all(greeting).await;
            // Let the bytes arrive before the close does.
            let _ = socket.shutdown().await;
            drop(socket);
        }
        trigger.trigger();
        task.await.expect("the loop stops on shutdown");

        let gaps = accepted.windows(2).map(|w| w[1] - w[0]).collect();
        let edges = seen.lock().expect("not poisoned").clone();
        (gaps, edges)
    }

    /// `052-driver-edge/SR-182`: a device that accepts and closes is waited for
    /// longer each time, up to the cap, and the driver hears every drop before
    /// the next connection comes up.
    #[tokio::test]
    async fn a_device_that_drops_every_connection_is_retried_ever_more_slowly() {
        let ms = std::time::Duration::from_millis;
        let schedule = Backoff {
            min: ms(20),
            max: ms(80),
        };
        let (gaps, edges) = against_a_dropping_device(6, b"", schedule).await;

        // Each gap is at least the wait; a sleep never ends early.
        for (gap, wait) in gaps.iter().zip([20, 40, 80, 80, 80]) {
            assert!(
                *gap >= ms(wait),
                "waited {gap:?}, expected at least {wait} ms: {gaps:?}"
            );
        }
        // The cap holds: a wait that kept doubling would be 320 ms by now.
        assert!(gaps[4] < ms(300), "the backoff ran past its cap: {gaps:?}");

        // Up, Down, Up, Down, …: the driver is told every drop before the
        // next connection, so no half-frame survives a reconnect.
        for pair in edges.chunks(2) {
            assert_eq!(pair[0], LinkState::Up, "{edges:?}");
            if let Some(down) = pair.get(1) {
                assert_eq!(*down, LinkState::Down, "{edges:?}");
            }
        }
        assert!(edges.len() >= 2 * 5, "{edges:?}");
    }

    /// A device that answered before it dropped was working, so it is retried
    /// at the shortest wait rather than penalised for the drops before it.
    #[tokio::test]
    async fn a_device_that_spoke_before_it_dropped_is_retried_at_once() {
        let ms = std::time::Duration::from_millis;
        let schedule = Backoff {
            min: ms(20),
            max: ms(5_000),
        };
        let (gaps, _) = against_a_dropping_device(6, b"\x01", schedule).await;

        // Without the reset the fifth wait would be 320 ms.
        assert!(gaps.iter().all(|gap| *gap < ms(250)), "{gaps:?}");
    }

    /// SR-222: two units behind one address, one of them dead. They share one
    /// connection, and the living one is never reported silent for the other.
    #[tokio::test]
    async fn a_dead_unit_does_not_silence_its_neighbour_on_one_connection() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("bound");
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&connections);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    // Answers as unit 1 and says nothing to any other.
                    let mut device = ems_drv::testing::FakeRegisters::sungrow_sh();
                    let mut request = [0u8; 12];
                    while socket.read_exact(&mut request).await.is_ok() {
                        let _ = socket.write_all(&device.respond(&request)).await;
                    }
                });
            }
        });
        let driver = |asset: &str, unit: u8| {
            format!(
                "[[drivers]]\nkind = \"profile\"\nprofile = \"sungrow-sh\"\nasset = \"{asset}\"\n\
                 address = \"{address}\"\nunit = {unit}\npoll_ms = 100\ntimeout_ms = 1000\n"
            )
        };
        let settings: crate::Settings = toml::from_str(&format!(
            "mode = \"shadow\"\nexternal_limit_controller = \"Steuerbox\"\n\
             store_path = \"shadow.redb\"\n{}{}",
            driver("netzanschluss-zaehler", 1),
            driver("battery", 9)
        ))
        .expect("a configuration");
        let running = crate::runtime::assemble(&settings, None, time::OffsetDateTime::now_utc())
            .expect("a household");
        let (shutdown, trigger) = Shutdown::channel();
        let mut tasks =
            crate::runtime::start_modbus(&settings, &running, &shutdown).expect("transports");
        let (meter, battery) = (
            AssetId::new("netzanschluss-zaehler").expect("an id"),
            AssetId::new("battery").expect("an id"),
        );
        let power = async |asset: &AssetId| {
            let observed = running
                .registry
                .lock()
                .await
                .observe(None, time::OffsetDateTime::now_utc());
            observed.state.asset(asset).and_then(|m| m.power)
        };
        let begun = tokio::time::Instant::now();
        while power(&meter).await.is_none() {
            assert!(begun.elapsed().as_secs() < 10, "the living unit never read");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Several rounds of the dead one's silence.
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(power(&meter).await.is_some(), "silenced by its neighbour");
        }
        assert!(power(&battery).await.is_none());
        assert_eq!(connections.load(std::sync::atomic::Ordering::SeqCst), 1);
        trigger.trigger();
        while tasks.join_next().await.is_some() {}
    }
}
