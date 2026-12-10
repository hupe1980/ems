//! Which asset a Modbus device is read as, and what one hybrid inverter may be
//! configured as at once.

use std::collections::BTreeMap;

use ems_core::asset::MeterRole;
use ems_core::prelude::{Asset, AssetId, Site};
use ems_drv::modbus::profile::Profile;
use ems_drv::modbus::{Cadence, Kind};

use super::StartError;
use crate::config::{DriverSettings, ProfileSettings};

/// What a Modbus device is read as when it stands for `asset`.
pub(super) fn kind_of(asset: &Asset) -> Option<Kind> {
    match asset {
        Asset::Pv(_) => Some(Kind::Inverter),
        Asset::Battery(_) => Some(Kind::Battery),
        Asset::Meter(_) => Some(Kind::Meter),
        _ => None,
    }
}

fn refuse(asset: &str, detail: String) -> StartError {
    StartError::Driver {
        asset: asset.to_owned(),
        detail,
    }
}

/// A driver that reads a device by its profile.
pub(super) fn profile_driver(
    s: &ProfileSettings,
    site: &Site,
    id: &AssetId,
) -> Result<ems_drv::modbus::registers::Registers, StartError> {
    let refuse = |detail: String| refuse(&s.asset, detail);
    let profile = s.profile().map_err(refuse)?;
    let name = format!("{} {}", profile.manufacturer, profile.name);
    let kind = match site.asset(id) {
        // The meter in a hybrid is the one it regulates its feed-in by.
        Some(Asset::Meter(m)) if m.role != MeterRole::GridConnection => None,
        Some(asset) => kind_of(asset),
        None => return Err(refuse("the site has no such asset".into())),
    }
    .filter(|kind| profile.kinds().any(|k| k == *kind))
    .ok_or_else(|| {
        refuse(format!(
            "`{}` reads the grid connection meter, the roof or the battery of a {name}",
            s.profile
        ))
    })?;
    if let Some(question) = profile.question(kind)
        && !s.confirmed
    {
        return Err(refuse(format!(
            "the {name} does not say how it is wired. Check that {}, and set \
             `confirmed = true`. Otherwise read the grid from another meter",
            question.en
        )));
    }
    let millis = |ms: u64| time::Duration::milliseconds(ms.cast_signed());
    profile
        .driver(
            id.clone(),
            kind,
            s.unit.unwrap_or_else(|| profile.unit()),
            Cadence {
                poll: millis(s.poll_ms),
                timeout: millis(s.timeout_ms),
            },
        )
        .map_err(refuse)
}

/// Refuse a roof and a battery that would both contain the battery.
///
/// Over SunSpec a hybrid inverter states one alternating-current power, which is
/// the roof less what the battery takes. Read as the roof beside a battery of
/// the same device, the battery would count twice in every balance.
pub(super) fn check_hybrids(drivers: &[DriverSettings], site: &Site) -> Result<(), StartError> {
    let kind = |name: &str| {
        let id = AssetId::new(name).ok()?;
        site.asset(&id).and_then(kind_of)
    };
    let mut roofs = BTreeMap::new();
    for driver in drivers {
        if let DriverSettings::Sunspec(s) = driver
            && kind(&s.asset) == Some(Kind::Inverter)
        {
            roofs.insert((endpoint(&s.address), s.unit), &s.asset);
        }
    }
    for driver in drivers {
        let (address, unit) = match driver {
            DriverSettings::Sunspec(s) => (s.address.clone(), s.unit),
            DriverSettings::Profile(s) => (s.endpoint(), s.unit()),
            _ => continue,
        };
        if kind(driver.asset()) == Some(Kind::Battery)
            && let Some(roof) = roofs.get(&(endpoint(&address), unit))
        {
            return Err(refuse(
                driver.asset(),
                format!(
                    "`{roof}` is read over SunSpec from the same inverter, and its power there \
                     already contains the battery. Read both with a device profile \
                     (`hemsd device list`) or leave one out"
                ),
            ));
        }
    }
    Ok(())
}

/// One spelling for an address, so that two of one device are recognised.
pub(super) fn endpoint(address: &str) -> String {
    address.parse::<std::net::SocketAddr>().map_or_else(
        |_| address.trim().to_ascii_lowercase(),
        |socket| socket.to_string(),
    )
}

/// The names of all profiles, for a message.
pub(crate) fn profile_names() -> String {
    Profile::all()
        .iter()
        .map(|p| p.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use crate::config::Settings;

    fn check(drivers: &str) -> Result<(), String> {
        let text = format!(
            "mode = \"shadow\"\nexternal_limit_controller = \"Steuerbox\"\n\
             store_path = \"shadow.redb\"\n{drivers}"
        );
        let settings: Settings = toml::from_str(&text).map_err(|e| e.to_string())?;
        crate::runtime::assemble(&settings, None, time::OffsetDateTime::now_utc())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    const METER: &str = r#"
[[drivers]]
kind = "sunspec"
asset = "netzanschluss-zaehler"
address = "192.0.2.9:502"
listens_only = true
"#;

    fn profile(id: &str, asset: &str, more: &str) -> String {
        format!(
            "[[drivers]]\nkind = \"profile\"\nprofile = \"{id}\"\nasset = \"{asset}\"\n\
             address = \"192.0.2.10\"\n{more}\n"
        )
    }

    #[test]
    fn four_keys_configure_each_asset_of_a_hybrid() {
        let all = ["netzanschluss-zaehler", "pv", "battery"]
            .map(|asset| profile("sungrow-sh", asset, ""))
            .concat();
        assert_eq!(check(&all), Ok(()));
    }

    #[test]
    fn a_cadence_no_clock_can_carry_is_refused() {
        for more in [
            "poll_ms = 9000000000000000000",
            "poll_ms = 0",
            "timeout_ms = 0",
        ] {
            let refused = check(&profile("sungrow-sh", "netzanschluss-zaehler", more));
            assert!(refused.unwrap_err().contains("poll_ms is 1 to"), "{more}");
        }
    }

    #[test]
    fn a_profile_that_does_not_exist_is_answered_with_those_that_do() {
        let refused = check(&format!("{METER}{}", profile("sungrow", "pv", ""))).unwrap_err();
        assert!(
            refused.contains("sungrow-sh") && refused.contains("kostal-plenticore"),
            "{refused}"
        );
    }

    #[test]
    fn a_profile_does_not_stand_for_a_device_it_does_not_read() {
        for asset in ["wallbox", "haushalt"] {
            let refused =
                check(&format!("{METER}{}", profile("sungrow-sh", asset, ""))).unwrap_err();
            assert!(refused.contains(asset), "{refused}");
        }
    }

    /// SR-221: a figure whose sign depends on the wiring is not guessed.
    #[test]
    fn a_question_the_device_cannot_answer_is_put_to_the_owner() {
        let grid = |more| check(&profile("kostal-plenticore", "netzanschluss-zaehler", more));
        let refused = grid("").unwrap_err();
        assert!(
            refused.contains("sensor position 2") && refused.contains("confirmed = true"),
            "{refused}"
        );
        assert_eq!(grid("confirmed = true"), Ok(()));
        let roof = format!("{METER}{}", profile("kostal-plenticore", "pv", ""));
        assert_eq!(check(&roof), Ok(()), "the roof raises no question");
    }

    #[test]
    fn a_hybrids_battery_is_not_counted_twice() {
        let sunspec = |asset: &str, address: &str, unit: u8| {
            format!(
                "[[drivers]]\nkind = \"sunspec\"\nasset = \"{asset}\"\naddress = \"{address}\"\n\
                 unit = {unit}\nlistens_only = true\n"
            )
        };
        let roof = sunspec("pv", "192.0.2.10:1502", 71);
        let refused = check(&format!(
            "{METER}{roof}{}",
            sunspec("battery", "192.0.2.10:1502", 71)
        ))
        .unwrap_err();
        assert!(refused.contains("device profile"), "{refused}");
        let refused = check(&format!(
            "{METER}{roof}{}",
            profile("kostal-plenticore", "battery", "")
        ))
        .unwrap_err();
        assert!(refused.contains("already contains"), "{refused}");
        let apart = sunspec("battery", "192.0.2.10:1502", 72);
        assert_eq!(check(&format!("{METER}{roof}{apart}")), Ok(()));
    }
}
