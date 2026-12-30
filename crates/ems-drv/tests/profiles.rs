//! Each profile against a device built from the manufacturer's document.

use ems_drv::modbus::frame::Space;
use ems_drv::modbus::map::{Answers, Order, Read};
use ems_drv::modbus::profile::{Evidence, Profile, Recording, Values};
use ems_drv::modbus::{Cadence, Kind, registers::Registers};
use ems_drv::testing::FakeRegisters;
use ems_drv::{AssetId, Driver, DriverEvent, LinkState, Now};
use time::{Duration, OffsetDateTime};

const T: Now = Now::simulated(OffsetDateTime::UNIX_EPOCH);

fn driver(profile: &str, kind: Kind) -> Registers {
    let profile = Profile::find(profile).expect("a profile");
    let asset = AssetId::new("asset").expect("an id");
    let unit = profile.unit();
    let mut driver = profile
        .driver(asset, kind, unit, Cadence::default())
        .expect("the profile serves this asset");
    driver.on_link(LinkState::Up, T);
    driver
}

fn measured(driver: &mut Registers) -> Option<Values> {
    std::iter::from_fn(|| driver.poll_event())
        .filter_map(|e| match e {
            DriverEvent::Measured(m) => Some(Values::from(&m)),
            _ => None,
        })
        .last()
}

fn read(device: &mut FakeRegisters, profile: &str, kind: Kind) -> Result<Values, String> {
    let mut driver = driver(profile, kind);
    let errors = device.serve(&mut driver, T, 40);
    assert!(
        device.function_codes().iter().all(|f| matches!(f, 3 | 4)),
        "a profile only reads"
    );
    measured(&mut driver).ok_or_else(|| format!("{errors:?}"))
}

#[test]
fn a_sungrow_reads_as_roof_battery_and_grid() {
    let mut device = FakeRegisters::sungrow_sh();
    assert_eq!(
        read(&mut device, "sungrow-sh", Kind::Inverter),
        Ok(Values {
            power_w: Some(-4_000.0),
            energy_out_wh: Some(12_345_600.0),
            ..Values::default()
        })
    );
    assert_eq!(
        read(&mut device, "sungrow-sh", Kind::Battery),
        Ok(Values {
            power_w: Some(1_500.0),
            soc_percent: Some(55.5),
            energy_in_wh: Some(2_200_000.0),
            energy_out_wh: Some(2_000_000.0),
            temperature_c: Some(21.5),
            ..Values::default()
        })
    );
    assert_eq!(
        read(&mut device, "sungrow-sh", Kind::Meter),
        Ok(Values {
            power_w: Some(-900.0),
            energy_in_wh: Some(5_000_000.0),
            energy_out_wh: Some(7_000_000.0),
            frequency_hz: Some(50.01),
            ..Values::default()
        })
    );
}

#[test]
fn a_sungrow_battery_follows_the_direction_the_device_states() {
    let mut device = FakeRegisters::sungrow_sh();
    for (flags, raw, expected) in [
        (0b010, 1_500, Some(1_500.0)),
        (0b100, 1_500, Some(-1_500.0)),
        (0b100, -1_500, Some(-1_500.0)),
        (0b000, 4, Some(0.0)),
        (0b110, 1_500, None),
    ] {
        device.set(Space::Input, 13000, &[flags]);
        device.set_wide(Space::Input, 5213, i32::cast_unsigned(raw), Order::Little);
        let power = read(&mut device, "sungrow-sh", Kind::Battery).map(|v| v.power_w);
        assert_eq!(power, Ok(expected), "{flags:#b}, {raw}");
    }
}

#[test]
fn a_sungrow_without_the_newer_registers_is_read_from_the_older_ones() {
    let mut device = FakeRegisters::sungrow_sh();
    device.remove(Space::Input, 5213, 2);
    device.set_wide(Space::Input, 5600, 0x7FFF_FFFF, Order::Little);
    let battery = read(&mut device, "sungrow-sh", Kind::Battery).expect("a reading");
    assert_eq!(battery.power_w, Some(1_500.0));
    let grid = read(&mut device, "sungrow-sh", Kind::Meter).expect("a reading");
    assert_eq!(grid.power_w, Some(-900.0), "13010 counts what is delivered");
}

#[test]
fn a_plenticore_reads_the_same_in_either_byte_order() {
    for order in [Order::Little, Order::Big] {
        let mut device = FakeRegisters::kostal_plenticore(order);
        assert_eq!(
            read(&mut device, "kostal-plenticore", Kind::Inverter),
            Ok(Values {
                power_w: Some(-4_000.0),
                energy_out_wh: Some(12_345_600.0),
                ..Values::default()
            }),
            "{order:?}"
        );
        assert_eq!(
            read(&mut device, "kostal-plenticore", Kind::Battery),
            Ok(Values {
                power_w: Some(-800.0),
                soc_percent: Some(55.0),
                energy_in_wh: Some(2_200_000.0),
                energy_out_wh: Some(2_000_000.0),
                temperature_c: Some(24.5),
                ..Values::default()
            }),
            "{order:?}"
        );
        let grid = read(&mut device, "kostal-plenticore", Kind::Meter).expect("a reading");
        assert_eq!(
            (grid.power_w, grid.frequency_hz),
            (Some(2_500.0), Some(50.01))
        );
    }
}

/// The owner switches register 5 in the web interface while the gateway runs.
#[test]
fn a_byte_order_changed_while_running_changes_no_value() {
    let mut device = FakeRegisters::kostal_plenticore(Order::Little);
    let mut driver = driver("kostal-plenticore", Kind::Inverter);
    device.serve(&mut driver, T, 40);
    assert_eq!(
        measured(&mut driver).and_then(|v| v.power_w),
        Some(-4_000.0)
    );
    let mut device = FakeRegisters::kostal_plenticore(Order::Big);
    device.serve(&mut driver, T + Duration::seconds(1), 40);
    assert_eq!(
        measured(&mut driver).and_then(|v| v.power_w),
        Some(-4_000.0)
    );
}

/// SR-220: whoever else is at the address is named and not measured.
#[test]
fn another_device_at_the_address_is_never_measured() {
    let mut device = FakeRegisters::sungrow_sh();
    // An SH50CX, whose document states other units.
    device.set(Space::Input, 4999, &[0xE51]);
    let refused = read(&mut device, "sungrow-sh", Kind::Inverter).expect_err("another model");
    assert!(
        refused.contains("0x0e51") && refused.contains("Sungrow"),
        "{refused}"
    );

    let mut device = FakeRegisters::kostal_plenticore(Order::Big);
    device.set_text(Space::Holding, 768, 32, "PIKO IQ");
    let refused = read(&mut device, "kostal-plenticore", Kind::Meter).expect_err("another model");
    assert!(refused.contains("PIKO IQ"), "{refused}");
}

#[test]
fn a_device_swapped_behind_a_running_gateway_stops_being_measured() {
    let mut device = FakeRegisters::sungrow_sh();
    let mut driver = driver("sungrow-sh", Kind::Inverter);
    device.serve(&mut driver, T, 40);
    assert!(measured(&mut driver).is_some());
    driver.on_link(LinkState::Down, T);
    driver.on_link(LinkState::Up, T);
    device.set(Space::Input, 4999, &[0x123]);
    assert_eq!(device.serve(&mut driver, T, 40).len(), 1);
    assert!(measured(&mut driver).is_none());
}

#[test]
fn an_asset_the_device_does_not_have_is_named_and_not_measured() {
    for order in [Order::Little, Order::Big] {
        let mut device = FakeRegisters::kostal_plenticore(order);
        device.set(Space::Holding, 588, &[0, 0]);
        let refused = read(&mut device, "kostal-plenticore", Kind::Battery).expect_err("none");
        assert!(refused.contains("no battery"), "{refused}");
        device.set(Space::Holding, 1082, &[0xFF]);
        let refused = read(&mut device, "kostal-plenticore", Kind::Meter).expect_err("none");
        assert!(refused.contains("no energy meter"), "{refused}");
        assert!(read(&mut device, "kostal-plenticore", Kind::Inverter).is_ok());
    }
}

/// Ask a device everything a profile reads, as `hemsd device read` does.
fn everything(device: &mut FakeRegisters, profile: &Profile) -> Answers {
    let mut reads: Vec<Read> = profile.identity_reads().expect("reads").to_vec();
    for kind in profile.kinds() {
        reads.extend(profile.check(kind).expect("a check").reads());
        reads.extend(profile.map(kind).expect("a map").reads());
    }
    let mut answers = Answers::new();
    for read in reads {
        let function = read.space.function();
        let mut request = vec![0, 1, 0, 0, 0, 6, profile.unit(), function];
        request.extend(read.address.to_be_bytes());
        request.extend(read.count.to_be_bytes());
        let answer = device.respond(&request);
        if answer[7] == function {
            let words = answer[9..]
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            answers.insert(read, words);
        }
    }
    answers
}

/// SR-224: what an owner hands in does not say whose device it is.
#[test]
fn a_recording_replays_and_holds_no_serial_number() {
    for (id, mut device, serial) in [
        ("sungrow-sh", FakeRegisters::sungrow_sh(), "A2290100001"),
        (
            "kostal-plenticore",
            FakeRegisters::kostal_plenticore(Order::Little),
            "90212ABC00012",
        ),
    ] {
        let profile = Profile::find(id).expect("a profile");
        let answers = everything(&mut device, profile);
        let who = profile.recognise(&answers).expect("recognised");
        assert_eq!(who.serial, serial);
        let mut recording =
            Recording::take(profile, &who.model, T.wall.date(), &answers).expect("a recording");
        assert_eq!(recording.readings.len(), 3);
        recording.replay().expect("it reads the same again");

        let serial_at = profile.identity_reads().expect("reads")[1];
        assert!(
            recording.registers.iter().all(|w| {
                let end = usize::from(w.address) + w.words.len();
                usize::from(serial_at.address) >= end
                    || w.address >= serial_at.address + serial_at.count
            }),
            "{id}: the serial number's registers are left out"
        );
        assert_eq!(recording.taken, "1970-01-01");

        // A register read another way is noticed.
        recording.registers.last_mut().expect("registers").words[0] ^= 0x40;
        assert!(recording.replay().is_err(), "{id}");
    }
}

#[test]
fn a_profile_without_a_recording_rests_on_the_manual() {
    for profile in Profile::all() {
        let recorded = Recording::all().iter().any(|r| r.profile == profile.id);
        assert_eq!(profile.evidence() == Evidence::Recorded, recorded);
    }
}

/// The names of the TOML files in a directory of this crate.
fn files(directory: &str) -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(directory);
    let mut names: Vec<String> = std::fs::read_dir(path)
        .expect("the directory")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
        .collect();
    names.sort();
    names
}

/// A file somebody adds and does not list would otherwise be dead weight that
/// looks like support.
#[test]
fn every_file_is_in_the_catalogue() {
    let listed: Vec<_> = Profile::all().iter().map(|p| p.id.clone()).collect();
    assert_eq!(files("profiles"), listed);
    assert_eq!(files("profiles/recordings").len(), Recording::all().len());
}
