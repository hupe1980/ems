//! A wall clock that steps back must not stall a driver.
//!
//! A gateway that boots before it has network time has its clock corrected by
//! a step, and NTP steps rather than slews an offset that large. Every instant
//! a driver stored is then in the future. Before this was handled, `now >= due`
//! stayed false and a request in flight never expired, so a silent device kept
//! its link Up for as long as the step was long.

use ems_drv::modbus::{Cadence, Meter, SunSpec};
use ems_drv::testing::FakeSunSpec;
use ems_drv::{AssetId, Driver, DriverEvent, Duration, LinkState, OffsetDateTime};
use sunspec::Group as _;
use sunspec::models::model203::Model203;

const T0: OffsetDateTime = time::macros::datetime!(2026-05-15 12:00:00 UTC);
const STEP: Duration = Duration::hours(1);

fn device() -> FakeSunSpec {
    FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(203, vec![0; usize::from(Model203::LEN)])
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
