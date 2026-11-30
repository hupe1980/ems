//! Storage over SunSpec, against the device double consumers are given.
//!
//! Model 802 is the battery model proper. Model 124 is the older storage
//! block, and plenty of batteries in the field still publish only that, so a
//! state of charge must come from either.

use ems_drv::modbus::{Cadence, Kind, SunSpec};
use ems_drv::testing::FakeSunSpec;
use ems_drv::{AssetId, Driver, DriverEvent, LinkState, Measurement, OffsetDateTime};
use sunspec::Group as _;
use sunspec::models::model124::Model124;
use sunspec::models::model802::Model802;

const T0: OffsetDateTime = time::macros::datetime!(2026-05-15 12:00:00 UTC);

fn driver() -> SunSpec {
    SunSpec::new(AssetId::new("battery").unwrap(), 1, Cadence::default()).listening_only()
}

/// A model 124 body with `ChaState` and its scale factor.
fn model_124(state: u16, sf: i16) -> Vec<u16> {
    let mut body = vec![0; usize::from(Model124::LEN)];
    body[usize::from(Model124::CHA_STATE.offset)] = state;
    body[usize::from(Model124::CHA_STATE_SF.offset)] = sf as u16;
    body
}

/// A model 802 body with `SoC` and its scale factor.
fn model_802(soc: u16, sf: i16) -> Vec<u16> {
    let mut body = vec![0; usize::from(Model802::LEN)];
    body[usize::from(Model802::SOC.offset)] = soc;
    body[usize::from(Model802::SOC_SF.offset)] = sf as u16;
    body
}

fn read(device: &mut FakeSunSpec) -> (SunSpec, Option<Measurement>) {
    let mut d = driver();
    d.on_link(LinkState::Up, T0);
    device.serve(&mut d, T0, 60);
    // A second round at the next poll, once discovery has finished.
    device.serve(&mut d, T0 + time::Duration::seconds(2), 60);
    let last = std::iter::from_fn(|| d.poll_event())
        .filter_map(|e| match e {
            DriverEvent::Measured(m) => Some(m),
            _ => None,
        })
        .last();
    (d, last)
}

#[test]
fn a_battery_that_publishes_only_model_124_reports_its_state_of_charge() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(124, model_124(6150, -2));
    let (d, measured) = read(&mut device);
    assert_eq!(d.kind(), Some(Kind::Battery));
    let soc = measured.and_then(|m| m.soc).expect("a state of charge");
    assert!((soc.fraction() - 0.615).abs() < 1e-9, "{soc:?}");
}

#[test]
fn an_unimplemented_cha_state_is_no_state_of_charge() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(124, model_124(0xFFFF, -2));
    let (_, measured) = read(&mut device);
    assert_eq!(measured.and_then(|m| m.soc), None);
}

#[test]
fn a_scale_factor_outside_the_specification_is_no_state_of_charge() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(124, model_124(61, 40));
    let (_, measured) = read(&mut device);
    assert_eq!(measured.and_then(|m| m.soc), None);
}

#[test]
fn where_both_models_speak_model_802_is_believed() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(124, model_124(60, 0))
        .model(802, model_802(40, 0));
    let (d, measured) = read(&mut device);
    assert_eq!(d.kind(), Some(Kind::Battery));
    let soc = measured.and_then(|m| m.soc).expect("a state of charge");
    assert!((soc.fraction() - 0.40).abs() < 1e-9, "{soc:?}");
}

#[test]
fn a_hybrid_inverter_with_model_124_stays_an_inverter() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(103, vec![0; 50])
        .model(124, model_124(55, 0));
    let (d, _) = read(&mut device);
    assert_eq!(d.kind(), Some(Kind::Inverter));
}

#[test]
fn a_listening_only_driver_only_ever_reads() {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(124, model_124(50, 0));
    let mut d = driver();
    d.on_link(LinkState::Up, T0);
    for second in 0..10 {
        device.serve(&mut d, T0 + time::Duration::seconds(2 * second), 60);
    }
    assert!(
        device.function_codes().len() > 10,
        "{:?}",
        device.function_codes()
    );
    assert!(
        device.function_codes().iter().all(|f| *f == 0x03),
        "{:?}",
        device.function_codes()
    );
}
