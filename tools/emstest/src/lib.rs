//! The native core of `emstest`.
//!
//! Python owns the API, the waits and the messages; this owns time, sockets and
//! protocols. Every call that waits releases the interpreter and is bounded,
//! so a test's own timeout and Ctrl-C still work while it waits for a HEMS.
//! Outcomes cross as plain tuples; `emstest`'s Python turns them into typed
//! results and into `AssertionError` (the system under test) or `ValueError`
//! (the test).

// A Python extension exports its init symbol, which PyO3's macros emit with
// their own scoped `allow`; this crate writes no `unsafe` of its own.
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![warn(clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::doc_markdown,
    clippy::cast_precision_loss
)]

pub mod household;
pub mod identity;
pub mod peer;
pub mod server;
pub mod steuerbox;

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr as _;
use std::sync::{Arc, Mutex, PoisonError};

use eebus::ship::Ski;
use eebus::usecases::limitation::{Failsafe, FailsafeValue, FailsafeValues, Hold, LimitWrite};
use pyo3::exceptions::{PyOSError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use time::{Duration, OffsetDateTime};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use household::{Config, Household, Reading, Write};

/// One runtime per native object: small, and a test that drops one cannot
/// stall another's sockets.
fn runtime() -> PyResult<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| PyOSError::new_err(format!("cannot start the kit's runtime: {e}")))
}

fn unix(at: OffsetDateTime) -> f64 {
    at.unix_timestamp_nanos() as f64 / 1e9
}

/// Where to listen, refused off this machine without `exposed` [SR-001].
fn address(host: &str, port: u16, exposed: bool) -> PyResult<SocketAddr> {
    let ip = IpAddr::from_str(host)
        .map_err(|_| PyValueError::new_err(format!("host must be an IP address, not {host:?}")))?;
    if !exposed && !server::is_loopback(&ip) {
        return Err(PyValueError::new_err(format!(
            "{host} is reachable from other machines, and the simulated devices take \
             writes without authentication; pass exposed=True if that is what you mean"
        )));
    }
    Ok(SocketAddr::new(ip, port))
}

type ReadingTuple = (
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
    Option<f64>,
    Option<f64>,
    u32,
    u32,
    u32,
);

fn reading(r: &Reading) -> ReadingTuple {
    (
        unix(r.at),
        r.grid_w,
        r.pv_w,
        r.available_w,
        r.battery_w,
        r.soc,
        r.load_w,
        r.curtailment,
        r.setpoint_w,
        r.imported_wh,
        r.exported_wh,
        r.produced_wh,
    )
}

type WriteTuple = (f64, u8, u16, Vec<u16>, &'static str, Option<(u16, u16)>);

fn write(household: &mut Household, w: &Write) -> WriteTuple {
    (
        unix(w.at),
        w.unit,
        w.address,
        w.values.clone(),
        w.outcome.name(),
        household.locate(w.unit, w.address),
    )
}

/// The household's native half.
#[pyclass(module = "emstest._native")]
struct NativeHouse {
    /// Held, not read: the server and the ticker run on it.
    _runtime: Runtime,
    household: Arc<Mutex<Household>>,
    address: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
    wall: bool,
}

impl NativeHouse {
    fn lock(&self) -> std::sync::MutexGuard<'_, Household> {
        self.household
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[pymethods]
impl NativeHouse {
    #[new]
    #[pyo3(signature = (*, pv_kw, battery_kwh, battery_kw, soc, sun_kw, load_kw, wall, speed, host, port, exposed, start))]
    #[expect(
        clippy::too_many_arguments,
        reason = "keyword-only, named by the Python layer"
    )]
    fn new(
        py: Python<'_>,
        pv_kw: f64,
        battery_kwh: f64,
        battery_kw: f64,
        soc: f64,
        sun_kw: f64,
        load_kw: f64,
        wall: bool,
        speed: f64,
        host: &str,
        port: u16,
        exposed: bool,
        start: f64,
    ) -> PyResult<Self> {
        if !(speed.is_finite() && speed >= 1.0) {
            return Err(PyValueError::new_err(format!(
                "speed must be ≥ 1, not {speed}"
            )));
        }
        if !start.is_finite() {
            return Err(PyValueError::new_err(format!(
                "start must be a time, not {start}"
            )));
        }
        // A finite f64 of seconds, scaled to nanoseconds, fits i128 with room to
        // spare; out-of-range instants are refused by `time` below.
        #[allow(clippy::cast_possible_truncation)]
        let start = OffsetDateTime::from_unix_timestamp_nanos((start * 1e9) as i128)
            .map_err(|e| PyValueError::new_err(format!("start: {e}")))?;
        let household = Household::new(Config {
            pv_kw,
            battery_kwh,
            battery_kw,
            soc,
            sun_kw,
            load_kw,
            start,
        })
        .map_err(PyValueError::new_err)?;
        let listen = address(host, port, exposed)?;
        let runtime = runtime()?;
        let household = Arc::new(Mutex::new(household));
        let listener = py
            .detach(|| runtime.block_on(server::bind(listen)))
            .map_err(|e| PyOSError::new_err(e.to_string()))?;
        let bound = listener
            .local_addr()
            .map_err(|e| PyOSError::new_err(e.to_string()))?;
        let mut tasks = vec![runtime.spawn(server::serve(listener, Arc::clone(&household)))];
        if wall {
            let shared = Arc::clone(&household);
            tasks.push(runtime.spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut last = tokio::time::Instant::now();
                loop {
                    tick.tick().await;
                    let now = tokio::time::Instant::now();
                    let elapsed = Duration::try_from(now - last).unwrap_or(Duration::ZERO);
                    last = now;
                    shared
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .advance(elapsed * speed);
                }
            }));
        }
        Ok(Self {
            _runtime: runtime,
            household,
            address: bound,
            tasks,
            wall,
        })
    }

    /// `host:port` the household answers on.
    #[getter]
    fn address(&self) -> String {
        self.address.to_string()
    }

    /// The port bound.
    #[getter]
    fn port(&self) -> u16 {
        self.address.port()
    }

    /// Whether unit 3 has a battery.
    #[getter]
    fn has_battery(&self) -> bool {
        self.lock().has_battery()
    }

    /// The household's clock, Unix seconds.
    #[getter]
    fn now(&self) -> f64 {
        unix(self.lock().now())
    }

    /// Move the manual clock on.
    fn step(&self, py: Python<'_>, seconds: f64) -> PyResult<()> {
        if self.wall {
            return Err(PyValueError::new_err(
                "a wall-clock household moves with time; wait instead, or use clock=\"manual\"",
            ));
        }
        if !(seconds.is_finite() && seconds >= 0.0) {
            return Err(PyValueError::new_err(format!(
                "seconds must be a finite number ≥ 0, not {seconds}"
            )));
        }
        let household = Arc::clone(&self.household);
        py.detach(move || {
            household
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .advance(Duration::seconds_f64(seconds));
        });
        Ok(())
    }

    fn set_sun(&self, kw: f64) -> PyResult<()> {
        self.lock().set_sun(kw).map_err(PyValueError::new_err)
    }

    fn set_load(&self, kw: f64) -> PyResult<()> {
        self.lock().set_load(kw).map_err(PyValueError::new_err)
    }

    /// Whether the device on `unit` answers.
    fn set_silent(&self, unit: u8, silent: bool) {
        self.lock().set_silent(unit, silent);
    }

    fn reading(&self) -> ReadingTuple {
        reading(&self.lock().reading())
    }

    /// The feed-in cap watched from now on, kW; `None` stops watching.
    fn set_feed_in_cap(&self, kw: Option<f64>) -> PyResult<()> {
        let cap = kw
            .map(|kw| {
                if kw.is_finite() && kw >= 0.0 {
                    Ok(ems_core::prelude::Power::from_kw(kw))
                } else {
                    Err(PyValueError::new_err(format!(
                        "a feed-in cap is a finite power ≥ 0 kW, not {kw}"
                    )))
                }
            })
            .transpose()?;
        self.lock().set_feed_in_cap(cap);
        Ok(())
    }

    #[getter]
    fn feed_in_cap(&self) -> Option<f64> {
        self.lock().feed_in_cap().map(ems_core::prelude::Power::kw)
    }

    /// `(steps, [(from, to, worst_w, worst_at)])`, times in Unix seconds.
    fn breaches(&self) -> (u64, Vec<(f64, f64, f64, f64)>) {
        let household = self.lock();
        let runs = household
            .breaches()
            .iter()
            .map(|b| (unix(b.from), unix(b.to), b.worst_w, unix(b.worst_at)))
            .collect();
        (household.breach_steps(), runs)
    }

    /// Readings at or after `since` (Unix seconds), oldest first.
    #[pyo3(signature = (since = None))]
    fn history(&self, since: Option<f64>) -> Vec<ReadingTuple> {
        let household = self.lock();
        household
            .history()
            .filter(|r| since.is_none_or(|s| unix(r.at) >= s))
            .map(reading)
            .collect()
    }

    fn writes(&self) -> Vec<WriteTuple> {
        let mut household = self.lock();
        let all: Vec<Write> = household.writes().cloned().collect();
        all.iter().map(|w| write(&mut household, w)).collect()
    }

    /// Stop serving. Idempotent.
    fn stop(&mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

impl Drop for NativeHouse {
    fn drop(&mut self) {
        self.stop();
    }
}

fn ski(text: &str) -> PyResult<Ski> {
    Ski::from_str(text).map_err(|e| {
        PyValueError::new_err(format!(
            "{text:?} is not a SKI: 40 hexadecimal digits, spaces and colons allowed ({e})"
        ))
    })
}

fn identity(path: Option<&str>, ship_id: &str) -> PyResult<eebus::cert::Identity> {
    let result = match path {
        Some(path) => identity::kept(std::path::Path::new(path), ship_id),
        None => identity::fresh(ship_id),
    };
    result.map_err(|e| match e {
        identity::IdentityError::Unfit(why) => PyValueError::new_err(why),
        identity::IdentityError::Io(e) => PyOSError::new_err(e.to_string()),
    })
}

/// The box's native half.
#[pyclass(module = "emstest._native")]
struct NativeSteuerbox {
    runtime: Runtime,
    handle: steuerbox::Steuerbox,
    first: bool,
}

/// Wait for `reply` at most `timeout` seconds, without the interpreter.
fn answer<T: Send>(
    py: Python<'_>,
    runtime: &Runtime,
    reply: oneshot::Receiver<T>,
    timeout: f64,
) -> PyResult<Option<T>> {
    let timeout = bounded(timeout)?;
    Ok(py.detach(|| {
        runtime.block_on(async {
            match tokio::time::timeout(timeout, reply).await {
                Ok(Ok(answer)) => Some(answer),
                _ => None,
            }
        })
    }))
}

/// A limit's answer for Python: kind, active, watts (or seconds held), the
/// limit's duration, the SPINE error, and what holds it.
type LimitAnswer = (
    &'static str,
    bool,
    f64,
    Option<f64>,
    u32,
    Option<&'static str>,
);

/// What holds a limit write, for Python.
fn hold(by: Hold) -> &'static str {
    match by {
        Hold::SubscriptionGrace => "subscription-grace",
        Hold::RefusalBackoff => "refusal-backoff",
        Hold::RateLimit => "rate-limit",
        _ => "held",
    }
}

fn bounded(seconds: f64) -> PyResult<std::time::Duration> {
    if seconds.is_finite() && seconds > 0.0 && seconds <= 86_400.0 {
        Ok(std::time::Duration::from_secs_f64(seconds))
    } else {
        Err(PyValueError::new_err(format!(
            "timeout must be between 0 and 86 400 seconds, not {seconds}"
        )))
    }
}

#[pymethods]
impl NativeSteuerbox {
    #[new]
    #[pyo3(signature = (*, identity, trust, accept_first, feed_in))]
    fn new(
        identity: Option<&str>,
        trust: Option<&str>,
        accept_first: bool,
        feed_in: bool,
    ) -> PyResult<Self> {
        let trust = match (trust, accept_first) {
            (Some(t), false) => steuerbox::Trust::Only(ski(t)?),
            (None, true) => steuerbox::Trust::First,
            (Some(_), true) => {
                return Err(PyValueError::new_err(
                    "trust= and accept_first=True contradict each other; give one",
                ));
            }
            (None, false) => {
                return Err(PyValueError::new_err(
                    "the box needs to know whom to trust: pass trust=\"<the HEMS's SKI>\", \
                     or accept_first=True to take whoever connects first on this machine",
                ));
            }
        };
        let identity = self::identity(identity, steuerbox::SHIP_ID)?;
        let runtime = runtime()?;
        let handle = {
            let _guard = runtime.enter();
            steuerbox::Steuerbox::start(identity, trust, feed_in)
        };
        Ok(Self {
            runtime,
            handle,
            first: matches!(trust, steuerbox::Trust::First),
        })
    }

    #[getter]
    fn ski(&self) -> String {
        self.handle.ski.to_string()
    }

    fn dial(&self, address: &str) -> PyResult<()> {
        let address = SocketAddr::from_str(address).map_err(|_| {
            PyValueError::new_err(format!("{address:?} is not HOST:PORT with an IP address"))
        })?;
        self.send(steuerbox::Command::Dial(address))
    }

    #[pyo3(signature = (host, port, exposed))]
    fn listen(&self, py: Python<'_>, host: &str, port: u16, exposed: bool) -> PyResult<String> {
        let at = self::address(host, port, exposed)?;
        if self.first && !at.ip().is_loopback() {
            // [SR-002] The first peer on a network is whoever gets there first.
            return Err(PyValueError::new_err(
                "accept_first=True only on loopback; give trust=\"<the HEMS's SKI>\" to listen on a network",
            ));
        }
        let (reply, answer) = oneshot::channel();
        self.send(steuerbox::Command::Listen(at, reply))?;
        match self::answer(py, &self.runtime, answer, 10.0)? {
            Some(Ok(bound)) => Ok(bound.to_string()),
            Some(Err(e)) => Err(PyOSError::new_err(format!("cannot listen on {at}: {e}"))),
            None => Err(PyRuntimeError::new_err("the box did not start listening")),
        }
    }

    /// Wait until the Controllable System is bound; whether it is.
    fn wait_ready(&self, py: Python<'_>, timeout: f64) -> PyResult<bool> {
        let timeout = bounded(timeout)?;
        let mut status = self.handle.status.clone();
        Ok(py.detach(|| {
            self.runtime.block_on(async {
                tokio::time::timeout(timeout, status.wait_for(|s| s.ready))
                    .await
                    .is_ok_and(|r| r.is_ok())
            })
        }))
    }

    /// `(connected, ready, peer, failure, silenced)`.
    fn status(&self) -> (bool, bool, Option<String>, Option<String>, bool) {
        let s = self.handle.status.borrow();
        (
            s.connected,
            s.ready,
            s.peer.clone(),
            s.failure.clone(),
            s.silenced,
        )
    }

    /// Write a limit; `watts = None` clears it. Returns `("accepted", active,
    /// watts, seconds)`, `("refused", error)`, `("held", seconds, reason)`,
    /// `("unresponsive",)`, `("not-ready",)` or `("timeout",)`, padded to one
    /// shape.
    #[pyo3(signature = (watts, duration, timeout))]
    fn limit(
        &self,
        py: Python<'_>,
        watts: Option<f64>,
        duration: Option<f64>,
        timeout: f64,
    ) -> PyResult<LimitAnswer> {
        let write = match (watts, duration) {
            (None, _) => LimitWrite::deactivated(),
            (Some(w), _) if !(w.is_finite() && w >= 0.0) => {
                return Err(PyValueError::new_err(format!(
                    "a limit is a finite number of kW ≥ 0, not {}",
                    w / 1000.0
                )));
            }
            (Some(w), None) => LimitWrite::active(w),
            (Some(w), Some(d)) => LimitWrite::active_for(w, bounded(d)?),
        };
        let (reply, answer) = oneshot::channel();
        self.send(steuerbox::Command::Limit(write, bounded(timeout)?, reply))?;
        Ok(match self::answer(py, &self.runtime, answer, timeout)? {
            Some(steuerbox::Answer::Accepted(w)) => (
                "accepted",
                w.is_active,
                w.watts(),
                w.duration.map(|d| d.as_secs_f64()),
                0,
                None,
            ),
            Some(steuerbox::Answer::Refused(e)) => ("refused", false, 0.0, None, e, None),
            Some(steuerbox::Answer::Held(seconds, by)) => {
                ("held", false, seconds, None, 0, Some(hold(by)))
            }
            Some(steuerbox::Answer::Unresponsive) => ("unresponsive", false, 0.0, None, 0, None),
            Some(steuerbox::Answer::NotReady) => ("not-ready", false, 0.0, None, 0, None),
            None => ("timeout", false, 0.0, None, 0, None),
        })
    }

    /// Require the failsafe limit and duration minimum, and wait until both
    /// are in force. Returns `(kind, value, error)`: `"in-force"`,
    /// `"refused"` with the value refused and its SPINE error,
    /// `"unavailable"`, `"unresponsive"`, `"awaiting-limit"`, `"not-ready"`
    /// or `"timeout"`.
    fn failsafe(
        &self,
        py: Python<'_>,
        watts: f64,
        duration: f64,
        timeout: f64,
    ) -> PyResult<(&'static str, Option<&'static str>, u32, f64)> {
        if !(watts.is_finite() && duration.is_finite() && duration >= 0.0) {
            return Err(PyValueError::new_err(
                "the failsafe limit and duration are finite numbers",
            ));
        }
        // `eebus` states the rule (a limit ≥ 0, two to twenty-four hours) and
        // its reason; it is refused here, before anything is sent.
        let wanted = Failsafe::new(watts, std::time::Duration::from_secs_f64(duration));
        FailsafeValues::new(wanted.duration_minimum)
            .consumption(wanted.limit)
            .check()
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let (reply, answer) = oneshot::channel();
        let deadline = bounded(timeout)?;
        self.send(steuerbox::Command::Failsafe(wanted, deadline, reply))?;
        Ok(match self::answer(py, &self.runtime, answer, timeout)? {
            Some(steuerbox::FailsafeAnswer::InForce) => ("in-force", None, 0, 0.0),
            Some(steuerbox::FailsafeAnswer::Refused(value, error)) => {
                let which = match value {
                    FailsafeValue::Limit(_) => "limit",
                    FailsafeValue::DurationMinimum(_) => "duration",
                    _ => "value",
                };
                ("refused", Some(which), error, 0.0)
            }
            Some(steuerbox::FailsafeAnswer::Unavailable) => ("unavailable", None, 0, 0.0),
            Some(steuerbox::FailsafeAnswer::Unresponsive) => ("unresponsive", None, 0, 0.0),
            Some(steuerbox::FailsafeAnswer::AwaitingLimit) => ("awaiting-limit", None, 0, 0.0),
            Some(steuerbox::FailsafeAnswer::Held(seconds, by)) => {
                ("held", Some(hold(by)), 0, seconds)
            }
            Some(steuerbox::FailsafeAnswer::NotReady) => ("not-ready", None, 0, 0.0),
            None => ("timeout", None, 0, 0.0),
        })
    }

    /// When the limit last required goes out, as `eebus`'s guard decides it:
    /// `(seconds, reason)`, or `None` when nothing holds it.
    fn next_write(&self, py: Python<'_>) -> PyResult<Option<(f64, &'static str)>> {
        let (reply, answer) = oneshot::channel();
        self.send(steuerbox::Command::NextWrite(reply))?;
        Ok(self::answer(py, &self.runtime, answer, 5.0)?
            .flatten()
            .map(|(seconds, by)| (seconds, hold(by))))
    }

    #[pyo3(signature = (close = true))]
    fn silence(&self, close: bool) -> PyResult<()> {
        self.send(steuerbox::Command::Silence { close })
    }

    fn events(&self) -> Vec<(f64, &'static str, String)> {
        self.handle
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|e| (unix(e.at), e.kind, e.detail.clone()))
            .collect()
    }
}

impl NativeSteuerbox {
    fn send(&self, command: steuerbox::Command) -> PyResult<()> {
        self.handle
            .commands
            .send(command)
            .map_err(|_| PyRuntimeError::new_err("the box has stopped (silenced or failed)"))
    }
}

/// The kit's own Controllable System, for its tests.
#[pyclass(module = "emstest._native")]
struct ControllableSystem {
    runtime: Runtime,
    peer: peer::Peer,
}

#[pymethods]
impl ControllableSystem {
    #[new]
    #[pyo3(signature = (*, trust = None, refuse_below_kw = 0.0))]
    fn new(py: Python<'_>, trust: Option<&str>, refuse_below_kw: f64) -> PyResult<Self> {
        let trust = trust.map(ski).transpose()?;
        let identity = identity(None, "n:emstest-peer_HEMS-1")?;
        let runtime = runtime()?;
        let peer = py
            .detach(|| {
                runtime.block_on(peer::start(
                    identity,
                    SocketAddr::from(([127, 0, 0, 1], 0)),
                    trust,
                    refuse_below_kw * 1000.0,
                ))
            })
            .map_err(PyOSError::new_err)?;
        Ok(Self { runtime, peer })
    }

    #[getter]
    fn ski(&self) -> String {
        self.peer.ski.to_string()
    }

    #[getter]
    fn address(&self) -> String {
        self.peer.address.to_string()
    }

    fn dial(&self, address: &str) -> PyResult<()> {
        let address = SocketAddr::from_str(address)
            .map_err(|_| PyValueError::new_err(format!("{address:?} is not HOST:PORT")))?;
        let _ = self.peer.commands.send(peer::Command::Dial(address));
        Ok(())
    }

    /// `(connected, limit, refused)`.
    fn seen(&self) -> (bool, Option<(bool, f64)>, u32) {
        let seen = self
            .peer
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (seen.connected, seen.limit, seen.refused)
    }

    fn stop(&self) {
        let _ = self.peer.commands.send(peer::Command::Stop);
        let _ = &self.runtime;
    }
}

/// Where SunSpec model `model` keeps `point`, counted from its body's first
/// register.
#[pyfunction]
fn sunspec_offset(model: u16, point: &str) -> PyResult<u16> {
    ems_drv::testing::point_offset(model, point).ok_or_else(|| {
        PyValueError::new_err(format!("SunSpec model {model} has no point {point:?}"))
    })
}

/// The SKI of the box identity kept at `path`, made there if absent.
#[pyfunction]
fn identity_ski(path: &str) -> PyResult<String> {
    Ok(identity(Some(path), steuerbox::SHIP_ID)?.ski.to_string())
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("UNIT_INVERTER", household::UNIT_INVERTER)?;
    m.add("UNIT_METER", household::UNIT_METER)?;
    m.add("UNIT_BATTERY", household::UNIT_BATTERY)?;
    m.add("MAX_CONNECTIONS", server::MAX_CONNECTIONS)?;
    m.add_class::<NativeHouse>()?;
    m.add_class::<NativeSteuerbox>()?;
    m.add_class::<ControllableSystem>()?;
    m.add_function(wrap_pyfunction!(identity_ski, m)?)?;
    m.add_function(wrap_pyfunction!(sunspec_offset, m)?)?;
    Ok(())
}
