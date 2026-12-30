//! A calendar clock that is set must not stall a driver or condemn a device.
//!
//! A gateway that boots without network time has its clock corrected by a jump.
//! The device knows nothing of it: a request in flight, a silent device and the
//! next poll are all timed as if nothing had happened.

use ems_drv::modbus::{Cadence, Meter, SunSpec};
use ems_drv::testing::{FakeSunSpec, zeroed};
use ems_drv::{AssetId, Driver, DriverEvent, Duration, LinkState, Now};

const T0: Now = Now::simulated(time::macros::datetime!(2026-05-15 12:00:00 UTC));

/// `seconds` after the start, on a calendar clock set by `jump` hours.
fn at(seconds: i64, jump: i64) -> Now {
    let now = T0 + Duration::seconds(seconds);
    Now {
        wall: now.wall + Duration::hours(jump),
        ..now
    }
}

fn device() -> FakeSunSpec {
    FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(203, zeroed(203))
}

/// A driver whose device has answered until second 19.
fn settled<D: Driver>(mut driver: D, device: &mut FakeSunSpec) -> D {
    driver.on_link(LinkState::Up, T0);
    for second in 0..20 {
        device.serve(&mut driver, at(second, 0), 60);
    }
    while driver.poll_event().is_some() {}
    driver
}

fn went_stale(driver: &mut impl Driver) -> bool {
    std::iter::from_fn(|| driver.poll_event())
        .any(|e| matches!(e, DriverEvent::Link(LinkState::Stale)))
}

/// The seconds until the driver calls a device silent that answers nothing after
/// second 19, on a clock set by `jump` hours at second 20.
fn found_silent(mut driver: impl Driver, jump: i64) -> Option<i64> {
    driver = settled(driver, &mut device());
    (20..60).find(|&second| {
        driver.on_timeout(at(second, jump));
        while driver.poll_transmit().is_some() {}
        went_stale(&mut driver)
    })
}

/// How often a device that answers is read, on such a clock.
fn reads(mut driver: impl Driver, jump: i64) -> usize {
    let mut device = device();
    driver = settled(driver, &mut device);
    let before = device.reads().len();
    for second in 20..60 {
        device.serve(&mut driver, at(second, jump), 60);
        assert!(!went_stale(&mut driver), "it answers");
    }
    device.reads().len() - before
}

fn sunspec() -> SunSpec {
    SunSpec::new(AssetId::new("meter").unwrap(), 1, Cadence::default()).listening_only()
}

fn meter() -> Meter {
    Meter::new(AssetId::new("meter").unwrap(), 1, Cadence::default())
}

#[test]
fn a_silent_device_is_found_as_soon_as_without_a_jump() {
    for jump in [-3, 3] {
        let undisturbed = found_silent(sunspec(), 0);
        assert!(undisturbed.is_some());
        assert_eq!(found_silent(sunspec(), jump), undisturbed);
        let undisturbed = found_silent(meter(), 0);
        assert!(undisturbed.is_some());
        assert_eq!(found_silent(meter(), jump), undisturbed);
    }
}

#[test]
fn a_device_that_answers_is_read_as_often_as_without_a_jump() {
    for jump in [-3, 3] {
        assert_eq!(reads(sunspec(), jump), reads(sunspec(), 0));
        assert_eq!(reads(meter(), jump), reads(meter(), 0));
    }
}
