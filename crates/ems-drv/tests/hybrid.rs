//! One hybrid inverter, three assets: the roof, the grid meter and the battery.

use ems_drv::modbus::{Cadence, Kind, SunSpec};
use ems_drv::testing::{FakeSunSpec, offset, zeroed};
use ems_drv::{AssetId, Driver, DriverEvent, LinkState, Measurement, Now, Power};
use time::OffsetDateTime;

const T: Now = Now::simulated(OffsetDateTime::UNIX_EPOCH);

/// A roof at 4 000 W, a house exporting 1 500 W and a battery at 55 %.
fn hybrid(pv_inputs: bool) -> FakeSunSpec {
    let mut device = FakeSunSpec::new()
        .model(1, vec![0; 66])
        .model(103, zeroed(103))
        .model(123, zeroed(123));
    if pv_inputs {
        device = device.model(160, zeroed(160));
    }
    device
        .model(203, zeroed(203))
        .model(802, zeroed(802))
        .point(103, offset(103, "W"), 4_000)
        .point(203, offset(203, "W"), (-1_500_i16).cast_unsigned())
        .point(203, offset(203, "TotWhImp") + 1, 900)
        .point(802, offset(802, "SoC"), 55)
}

fn read(mut device: FakeSunSpec, kind: Kind) -> Measurement {
    let asset = AssetId::new("asset").expect("an id");
    let mut driver = SunSpec::new(asset, 1, Cadence::default()).reading_as(kind);
    driver.on_link(LinkState::Up, T);
    device.serve(&mut driver, T, 40);
    std::iter::from_fn(|| driver.poll_event())
        .find_map(|e| match e {
            DriverEvent::Measured(m) => Some(m),
            _ => None,
        })
        .expect("a measurement")
}

#[test]
fn the_roof_is_the_inverters_figure_and_not_the_meters() {
    let roof = read(hybrid(true), Kind::Inverter);
    assert_eq!(roof.power, Some(Power::new(-4_000.0)));
    assert_eq!((roof.soc, roof.energy_in), (None, None));
}

#[test]
fn the_meter_is_the_meters_figure_and_not_the_inverters() {
    let grid = read(hybrid(true), Kind::Meter);
    assert_eq!(grid.power, Some(Power::new(-1_500.0)));
    assert_eq!(grid.energy_in.map(|e| e.get()), Some(900.0));
    assert_eq!(grid.soc, None);
}

#[test]
fn a_hybrids_output_is_not_its_batterys_power() {
    let battery = read(hybrid(true), Kind::Battery);
    assert_eq!(battery.soc.map(|s| s.percent().round()), Some(55.0));
    assert_eq!(battery.power, None, "it carries the roof as well");
}

#[test]
fn a_battery_inverter_without_a_roof_still_reports_its_power() {
    let battery = read(hybrid(false), Kind::Battery);
    assert_eq!(battery.power, Some(Power::new(-4_000.0)));
    assert!(battery.soc.is_some());
}
