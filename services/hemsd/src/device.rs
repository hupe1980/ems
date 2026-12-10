//! Which devices the gateway knows, and what one on the network reads.
//!
//! For whoever stands in front of an inverter: what it is read as, the numbers
//! to hold against its own display, and a recording to send in. Only reads.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::IpAddr;

use anyhow::Context as _;
use ems_drv::modbus::Kind;
use ems_drv::modbus::map::Answers;
use ems_drv::modbus::profile::{Profile, Recording, Values, kind_name};
use time::OffsetDateTime;

use crate::runtime::recognise::{
    Connection, Found, MODBUS_PORTS, evidence_name, is_private, recognise,
};

/// The profiles, each with what it reads, what it rests on and where its
/// registers come from.
#[must_use]
pub fn list() -> String {
    let mut out = String::new();
    for p in Profile::all() {
        let reads: Vec<_> = p.kinds().map(kind_name).collect();
        writeln!(out, "{} · {} {}", p.id, p.manufacturer, p.name).expect("writing a String");
        writeln!(
            out,
            "  reads     {}\n  default   port {}, unit {}\n  evidence  {}\n  source    {}, {}\n",
            reads.join(", "),
            p.port(),
            p.unit(),
            evidence_name(p.evidence()),
            p.source.title,
            p.source.version,
        )
        .expect("writing a String");
    }
    out.push_str("Any other inverter or meter is read over SunSpec, where it speaks it.\n");
    out
}

/// What one device is and reads right now.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The device and where it answered.
    pub found: Found,
    /// What each asset reads, or why it does not.
    pub assets: BTreeMap<&'static str, Result<Values, String>>,
    /// The same as a recording. `None` for a device without a profile.
    pub recording: Option<Recording>,
}

/// Recognise the device at `ip` and read it once.
///
/// # Errors
/// Where no device this gateway can read answers there.
pub async fn read(ip: IpAddr, port: Option<u16>, unit: Option<u8>) -> anyhow::Result<Report> {
    anyhow::ensure!(
        port.is_none_or(|p| MODBUS_PORTS.contains(&p)),
        "the port is 502 or 1502"
    );
    anyhow::ensure!(
        is_private(ip),
        "{ip} is not an address of a household network"
    );
    let found = recognise(ip, port, unit).await.with_context(|| {
        format!(
            "nothing this gateway can read answered at {ip}. Is Modbus TCP switched on in the \
             device, and is another program connected to it? Some serve one at a time"
        )
    })?;
    report(found).await
}

async fn report(found: Found) -> anyhow::Result<Report> {
    let mut device = Connection::to(&found)
        .await
        .context("the device closed the connection")?;
    let mut assets = BTreeMap::new();
    let Some(profile) = found.identity.profile() else {
        for kind in [Kind::Meter, Kind::Inverter, Kind::Battery] {
            if found.identity.serves(kind) {
                let values = device
                    .sunspec_reading(kind)
                    .await
                    .map(|m| Values::from(&m))
                    .ok_or_else(|| "no reading in time".to_owned());
                assets.insert(kind_name(kind), values);
            }
        }
        return Ok(Report {
            found,
            assets,
            recording: None,
        });
    };
    let mut answers = Answers::new();
    for kind in profile.kinds() {
        let (check, map) = (
            profile.check(kind).map_err(anyhow::Error::msg)?,
            profile.map(kind).map_err(anyhow::Error::msg)?,
        );
        device.read(&check.reads(), &mut answers).await;
        device.read(&map.reads(), &mut answers).await;
    }
    let recording = Recording::take(
        profile,
        &found.identity.model,
        OffsetDateTime::now_utc().date(),
        &answers,
    )
    .map_err(anyhow::Error::msg)?;
    for kind in profile.kinds() {
        let name = kind_name(kind);
        let values = match recording.readings.get(name) {
            Some(values) => Ok(*values),
            None => Err(profile
                .check(kind)
                .and_then(|check| check.judge(&answers))
                .err()
                .unwrap_or_else(|| "the device answered none of its registers".into())),
        };
        assets.insert(name, values);
    }
    Ok(Report {
        found,
        assets,
        recording: Some(recording),
    })
}

impl Report {
    /// As a person reads it.
    #[must_use]
    pub fn text(&self) -> String {
        let id = &self.found.identity;
        let mut out = format!(
            "{}\n{} · unit {} · {}\n\n",
            id.label(),
            self.found.address,
            self.found.unit,
            match (id.profile, id.evidence) {
                (Some(profile), Some(evidence)) => format!("profile {profile} ({evidence})"),
                _ => "SunSpec".into(),
            }
        );
        for (asset, values) in &self.assets {
            let line = match values {
                Ok(v) => quantities(asset, v),
                Err(why) => format!("— {why}"),
            };
            writeln!(out, "{asset:<8} {line}").expect("writing a String");
        }
        if let Some(profile) = id.profile() {
            for question in profile.kinds().filter_map(|k| profile.question(k)) {
                writeln!(out, "\nCheck that {}", question.en).expect("writing a String");
            }
        }
        out.push_str("\nCompare these with the device's own display.\n");
        out
    }
}

/// With the direction in words: a sign is what this is being checked for.
fn quantities(asset: &str, v: &Values) -> String {
    let power = v.power_w.map(|w| {
        let way = match (asset, w) {
            (_, 0.0) => "",
            ("meter", w) if w > 0.0 => " bought",
            ("meter", _) => " fed in",
            ("battery", w) if w > 0.0 => " charging",
            ("battery", _) => " discharging",
            (_, w) if w > 0.0 => " consumed",
            _ => " produced",
        };
        format!("{:.0} W{way}", w.abs())
    });
    let parts: Vec<String> = [
        power,
        v.soc_percent.map(|x| format!("{x:.0} % charged")),
        v.energy_in_wh.map(|x| format!("{:.1} kWh in", x / 1000.0)),
        v.energy_out_wh
            .map(|x| format!("{:.1} kWh out", x / 1000.0)),
        v.temperature_c.map(|x| format!("{x:.1} °C")),
        v.frequency_hz.map(|x| format!("{x:.2} Hz")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "— no reading".into()
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::recognise::{at_port, tests::serve};
    use ems_drv::modbus::map::Order;
    use ems_drv::testing::FakeRegisters;

    async fn reported(mut device: FakeRegisters) -> Report {
        let address = serve(move |r| device.respond(r)).await;
        let found = at_port(address, true, None).await.expect("recognised");
        report(found).await.expect("read")
    }

    #[tokio::test]
    async fn a_device_is_read_in_words_a_person_compares_with_its_display() {
        let text = reported(FakeRegisters::kostal_plenticore(Order::Little))
            .await
            .text();
        assert!(text.contains("2500 W bought"), "{text}");
        assert!(text.contains("4000 W produced"), "{text}");
        assert!(text.contains("800 W discharging · 55 % charged"), "{text}");
        assert!(text.contains("Check that"), "{text}");
    }

    /// SR-224: what is handed in names neither the device nor its owner.
    #[tokio::test]
    async fn a_recording_replays_and_names_no_device() {
        let report = reported(FakeRegisters::sungrow_sh()).await;
        let recording = report.recording.as_ref().expect("it has a profile");
        recording.replay().expect("it reads the same again");
        let text = toml::to_string(recording).expect("it is TOML");
        let serial = &report.found.identity.serial;
        let words: Vec<String> = serial
            .as_bytes()
            .chunks(2)
            .map(|c| (u16::from(c[0]) << 8 | u16::from(*c.get(1).unwrap_or(&0))).to_string())
            .collect();
        assert!(!text.contains(serial.as_str()));
        assert!(!text.contains(&words[0]), "the serial number's registers");
        assert!(!text.contains("127.0.0.1"));
        assert_eq!(recording.taken.len(), "2026-01-01".len());
    }

    #[test]
    fn the_guide_and_the_list_name_every_profile() {
        let guide = include_str!("../../../site/content/docs/devices.md");
        for p in Profile::all() {
            assert!(list().contains(&p.id), "{}", p.id);
            assert!(
                guide.contains(&format!("`{}`", p.id)),
                "the guide leaves out {}",
                p.id
            );
        }
    }
}
