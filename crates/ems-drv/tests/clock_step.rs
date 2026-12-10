//! A wall clock that steps must not stall a driver or condemn a device.
//!
//! A gateway that boots before it has network time has its clock corrected by
//! a step, and NTP steps rather than slews an offset that large. Every instant
//! a driver stored is then in the future. Before this was handled, `now >= due`
//! stayed false and a request in flight never expired, so a silent device kept
//! its link Up for as long as the step was long.
//!
//! A step forward makes a request sent a moment ago look an hour overdue. The
//! device gets one fresh deadline before it is called silent.

use ems_drv::modbus::{Cadence, Meter, SunSpec};
use ems_drv::testing::{FakeSunSpec, zeroed};
use ems_drv::{AssetId, Driver, DriverEvent, Duration, LinkState, OffsetDateTime};

const T0: OffsetDateTime = time::macros::datetime!(2026-05-15 12:00:00 UTC);
const STEP: Duration = Duration::hours(1);

fn device() -> FakeSunSpec {
    FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(203, zeroed(203))
}

fn settled<D: Driver>(mut driver: D, device: &mut FakeSunSpec) -> D {
    driver.on_link(LinkState::Up, T0);
    for s in 0..4 {
        device.serve(&mut driver, T0 + Duration::seconds(2 * s), 60);
    }
    while driver.poll_event().is_some() {}
    driver
}

fn went_stale(driver: &mut impl Driver) -> bool {
    std::iter::from_fn(|| driver.poll_event())
        .any(|e| matches!(e, DriverEvent::Link(LinkState::Stale)))
}

fn sunspec() -> SunSpec {
    SunSpec::new(AssetId::new("meter").unwrap(), 1, Cadence::default()).listening_only()
}

fn meter() -> Meter {
    Meter::new(AssetId::new("meter").unwrap(), 1, Cadence::default())
}

/// A request goes out and is never answered; then the clock steps back.
fn in_flight_then_step(mut driver: impl Driver) -> bool {
    let mut device = device();
    driver = settled(driver, &mut device);
    let at = T0 + Duration::seconds(20);
    driver.on_timeout(at);
    assert!(driver.poll_transmit().is_some(), "a poll went out");
    driver.on_timeout(at - STEP);
    went_stale(&mut driver)
}

/// The last poll was answered; then the clock steps back.
fn answered_then_step(mut driver: impl Driver) -> Option<OffsetDateTime> {
    let mut device = device();
    driver = settled(driver, &mut device);
    let at = T0 + Duration::seconds(20);
    device.serve(&mut driver, at, 60);
    driver.on_timeout(at - STEP);
    driver.poll_deadline()
}

#[test]
fn a_sunspec_request_in_flight_expires_when_the_clock_steps_back() {
    assert!(in_flight_then_step(sunspec()));
}

#[test]
fn a_meter_request_in_flight_expires_when_the_clock_steps_back() {
    assert!(in_flight_then_step(meter()));
}

#[test]
fn a_sunspec_poll_is_not_an_hour_away_after_a_step_back() {
    let now = T0 + Duration::seconds(20) - STEP;
    let deadline = answered_then_step(sunspec()).expect("a deadline");
    assert!(
        deadline <= now + Cadence::default().timeout,
        "{deadline} vs {now}"
    );
}

#[test]
fn a_meter_poll_is_not_an_hour_away_after_a_step_back() {
    let now = T0 + Duration::seconds(20) - STEP;
    let deadline = answered_then_step(meter()).expect("a deadline");
    assert!(
        deadline <= now + Cadence::default().timeout,
        "{deadline} vs {now}"
    );
}

#[test]
fn a_step_forward_polls_once_rather_than_in_a_burst() {
    let mut device = device();
    let mut driver = settled(sunspec(), &mut device);
    let before = device.reads().len();
    device.serve(&mut driver, T0 + Duration::seconds(20) + STEP, 60);
    let polls = device.reads().len() - before;
    assert!(
        polls <= 2,
        "one poll round reads at most two blocks here, not {polls}"
    );
}

/// A request goes out, the clock steps forward by an hour, and the device
/// answers a moment later.
fn answered_after_a_step_forward(mut driver: impl Driver) {
    let mut device = device();
    driver = settled(driver, &mut device);
    let at = T0 + Duration::seconds(20);
    driver.on_timeout(at);
    let request = driver.poll_transmit().expect("a poll went out");
    let after = at + STEP;
    driver.on_timeout(after);
    assert!(!went_stale(&mut driver), "the device was not silent");
    let reply = device.respond(&request);
    driver.on_bytes(&reply, after).expect("a good answer");
    driver.on_timeout(after);
    assert!(!went_stale(&mut driver));
}

/// The same step, and a device that never answers.
fn silent_after_a_step_forward(mut driver: impl Driver) {
    let mut device = device();
    driver = settled(driver, &mut device);
    let at = T0 + Duration::seconds(20);
    driver.on_timeout(at);
    driver.poll_transmit().expect("a poll went out");
    let after = at + STEP;
    driver.on_timeout(after);
    let deadline = driver.poll_deadline().expect("a fresh deadline");
    assert!(deadline <= after + Cadence::default().timeout);
    driver.on_timeout(deadline);
    assert!(went_stale(&mut driver), "found within one further timeout");
}

/// A second step during the fresh deadline buys no more time.
fn a_second_step_is_not_forgiven(mut driver: impl Driver) {
    let mut device = device();
    driver = settled(driver, &mut device);
    let at = T0 + Duration::seconds(20);
    driver.on_timeout(at);
    driver.poll_transmit().expect("a poll went out");
    driver.on_timeout(at + STEP);
    driver.on_timeout(at + STEP * 2);
    assert!(went_stale(&mut driver));
}

#[test]
fn a_step_forward_does_not_condemn_a_device_that_answers() {
    answered_after_a_step_forward(sunspec());
    answered_after_a_step_forward(meter());
}

#[test]
fn a_silent_device_is_found_after_a_step_forward() {
    silent_after_a_step_forward(sunspec());
    silent_after_a_step_forward(meter());
}

#[test]
fn a_request_gets_one_fresh_deadline_only() {
    a_second_step_is_not_forgiven(sunspec());
    a_second_step_is_not_forgiven(meter());
}
