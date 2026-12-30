//! Commission a new household from recognised Modbus devices and installation facts.
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use ems_drv::modbus::Kind;
use ems_drv::modbus::profile::Question;

use super::access::LocalAccess;
use super::installation::{Device, DeviceRole, Installer, MeterEndpoint, Receipt};
use super::recognise::{DeviceIdentity, Found, MODBUS_PORTS, is_private, recognise};

#[derive(Clone)]
struct Setup {
    installer: Arc<Installer>,
    ports: ProvisionedPorts,
    probing: Arc<tokio::sync::Mutex<()>>,
    stop: ems_service::shutdown::ShutdownTrigger,
    store_path: String,
}

/// Preconfigured ports retained when commissioning writes the first household configuration.
#[derive(Clone, Serialize)]
struct ProvisionedPorts {
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    serial_buses: std::collections::BTreeMap<String, crate::config::SerialBus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    heat_meter: Option<crate::config::HeatMeterSettings>,
}

/// How long the devices have to report once before the review is shown.
const FIRST_READING: std::time::Duration = std::time::Duration::from_secs(6);

/// One observed asset, identified by its device and installation sheet.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObservedAsset {
    /// Private address of its device. The connection meter's device where
    /// absent: one hybrid inverter is a meter, a roof and a battery.
    pub host: Option<IpAddr>,
    /// Modbus port, 502 or 1502. Found where absent.
    pub port: Option<u16>,
    /// Modbus unit. Found where absent.
    pub unit: Option<u8>,
    /// AC nameplate power in kW.
    pub power_kw: f64,
    /// PV array kWp or usable battery capacity in kWh, as labeled in Setup.
    pub size: f64,
    /// Date on the installer's commissioning sheet.
    pub commissioned: String,
    /// kWp of the solar plants others run on the building, commissioned within
    /// the same twelve months (§ 9 Abs. 3 S. 1 EEG). A roof only; 0 is "none".
    pub others_kwp: Option<f64>,
}

/// Installer-entered facts for the first three-phase meter.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirstMeter {
    /// Private address of the meter, or of the inverter it is connected to.
    pub host: Option<IpAddr>,
    /// Modbus port, 502 or 1502. Found where absent.
    pub port: Option<u16>,
    /// Name of an installer-provisioned serial bus, for an RTU meter.
    pub serial_bus: Option<String>,
    /// Modbus unit. Found where absent; 1 on a serial bus.
    pub unit: Option<u8>,
    /// Household main fuse per phase.
    pub fuse_a: u16,
    /// Number of phases at this connection.
    pub phases: u8,
    /// Contracted net energy rate.
    pub energy_ct: f64,
    /// Net variable network charge.
    pub network_ct: f64,
    /// Total fixed standing charge in euros per year.
    pub standing_eur: f64,
    /// Optional name and telephone number.
    pub support: String,
    /// Optional verified inverter observed in shadow mode.
    pub roof: Option<ObservedAsset>,
    /// Optional verified battery observed in shadow mode.
    pub storage: Option<ObservedAsset>,
    /// Independently commissioned controller retaining authority over observed assets.
    pub external_limit_controller: Option<String>,
}

/// A validated initial site with verified device identities.
#[derive(Serialize, schemars::JsonSchema)]
pub struct MeterReview {
    /// Exact, validated configuration addition.
    pub toml: String,
    /// What each device is and reads right now.
    pub readings: Vec<LiveReading>,
    /// What the devices do not publish and whoever confirms has checked.
    #[schemars(with = "Vec<BTreeMap<String, String>>")]
    pub questions: Vec<Question>,
    /// Server-issued id for confirmation.
    pub proposal: String,
}

/// One asset, the device it is read from, and what that says right now.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LiveReading {
    /// `meter`, `pv` or `battery`.
    pub asset: &'static str,
    /// The device's manufacturer, model and serial number, as it states them.
    pub device: String,
    /// `manual` where the registers come from the manufacturer's document
    /// alone, `recorded` where a real device was recorded as well. `None` for a
    /// device read over SunSpec, or a meter on a serial bus.
    pub evidence: Option<&'static str>,
    /// Power into the asset, watts. For the meter, above 0 is bought and below
    /// 0 is fed in. `None` where the device reported none.
    pub power_w: Option<f64>,
    /// State of charge, per cent.
    pub soc_percent: Option<f64>,
}

/// One asset and the device that was recognised for it.
struct Selected {
    role: DeviceRole,
    kind: Kind,
    endpoint: MeterEndpoint,
    unit: u8,
    identity: DeviceIdentity,
}

impl Selected {
    fn device(&self) -> Device {
        Device::from_identity(self.role, self.endpoint.clone(), self.unit, &self.identity)
    }
}

/// Where a device was asked for, with the port and the unit where given.
type At = (IpAddr, Option<u16>, Option<u8>);

type Refusal = (StatusCode, String);

fn refuse(status: StatusCode, why: &str) -> Refusal {
    (status, why.to_owned())
}

async fn preview(
    State(setup): State<Setup>,
    Json(ask): Json<FirstMeter>,
) -> Result<Json<MeterReview>, Refusal> {
    ask.check_facts()?;
    let _probe = setup
        .probing
        .try_lock()
        .map_err(|_| refuse(StatusCode::CONFLICT, "Device review already in progress."))?;
    let devices = ask.select(&setup.ports).await?;
    let mut block = ask.block(&setup.store_path, &devices);
    block.push_str(&toml::to_string(&setup.ports).map_err(|_| {
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Invalid converter configuration.",
        )
    })?);
    let candidate: crate::Settings = toml::from_str(&block).map_err(|_| {
        refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "This site configuration could not be read.",
        )
    })?;
    let running =
        super::assemble(&candidate, None, time::OffsetDateTime::now_utc()).map_err(|error| {
            match error {
                super::StartError::Driver { .. } | super::StartError::Drivers(_) => {
                    (StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
                }
                _ => refuse(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The gateway refused this configuration.",
                ),
            }
        })?;
    let readings = live_readings(&candidate, &running, &devices).await;
    let questions = devices
        .iter()
        .filter_map(|d| d.identity.profile()?.question(d.kind).cloned())
        .collect();
    let id = setup
        .installer
        .offer_site(&block, devices.iter().map(Selected::device).collect())
        .map_err(|_| {
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Configuration unavailable.",
            )
        })?
        .ok_or_else(|| refuse(StatusCode::CONFLICT, "Configuration changed. Reload Setup."))?;
    Ok(Json(MeterReview {
        toml: block,
        readings,
        questions,
        proposal: id,
    }))
}

/// What the candidate's own drivers read, on the transports it would run them
/// on. Nothing is commanded: the control loop is not started.
async fn live_readings(
    candidate: &crate::Settings,
    running: &super::Running,
    devices: &[Selected],
) -> Vec<LiveReading> {
    let mut out: Vec<LiveReading> = devices
        .iter()
        .map(|d| LiveReading {
            asset: ems_drv::modbus::profile::kind_name(d.kind),
            device: d.identity.label(),
            evidence: d.identity.evidence,
            power_w: None,
            soc_percent: None,
        })
        .collect();
    let (signal, stop) = ems_service::Shutdown::channel();
    let Ok(mut tasks) = super::start_modbus(candidate, running, &signal) else {
        return out;
    };
    let until = tokio::time::Instant::now() + FIRST_READING;
    loop {
        let observed = running
            .registry
            .lock()
            .await
            .observe(None, time::OffsetDateTime::now_utc());
        let mut complete = true;
        for (device, reading) in devices.iter().zip(&mut out) {
            let measured = ems_drv::AssetId::new(device.role.asset())
                .ok()
                .and_then(|id| observed.state.asset(&id).copied());
            if let Some(m) = measured.filter(|m| device.role.measured(m)) {
                reading.power_w = m.power.map(ems_drv::Power::get);
                reading.soc_percent = m.soc.map(ems_drv::Soc::percent);
            } else {
                complete = false;
            }
        }
        if complete || tokio::time::Instant::now() >= until {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop.trigger();
    // The connections are closed before the candidate is started: some of these
    // devices serve one client.
    while tasks.join_next().await.is_some() {}
    out
}

impl FirstMeter {
    /// What needs no device to be wrong.
    fn check_facts(&self) -> Result<(), Refusal> {
        let wrong = |why| Err(refuse(StatusCode::BAD_REQUEST, why));
        if self.phases != 3 || !(1..=400).contains(&self.fuse_a) {
            return wrong("Select a three-phase connection and enter its fuse rating (1–400 A).");
        }
        if ![self.energy_ct, self.network_ct]
            .iter()
            .all(|v| (0.0..=1000.0).contains(v))
            || !(0.0..=100_000.0).contains(&self.standing_eur)
            || self.support.len() > 160
            || self.support.chars().any(char::is_control)
        {
            return wrong("Check the contract rates and contact details.");
        }
        if self.roof.is_none() && self.storage.is_none() {
            return Ok(());
        }
        let controller = self
            .external_limit_controller
            .as_deref()
            .unwrap_or_default()
            .trim();
        if controller.is_empty()
            || controller.len() > 160
            || controller.chars().any(char::is_control)
        {
            return wrong(
                "Name the existing controller that independently enforces this site's limits.",
            );
        }
        for asset in [&self.roof, &self.storage].into_iter().flatten() {
            if ![asset.size, asset.power_kw]
                .into_iter()
                .all(|v| v > 0.0 && v <= 1000.0)
                || asset.commissioned.len() != 10
                || asset
                    .others_kwp
                    .is_some_and(|v| !(0.0..=10_000.0).contains(&v))
            {
                return wrong("Check the commissioning dates and nameplate values.");
            }
        }
        Ok(())
    }

    /// Recognise the device behind each asset. One that serves several is asked
    /// once.
    async fn select(&self, ports: &ProvisionedPorts) -> Result<Vec<Selected>, Refusal> {
        let mut known: Vec<(At, Found)> = Vec::new();
        let mut devices = vec![self.meter(ports, &mut known).await?];
        for (role, kind, asset) in [
            (DeviceRole::ObservedPv, Kind::Inverter, &self.roof),
            (DeviceRole::ObservedBattery, Kind::Battery, &self.storage),
        ] {
            let Some(asset) = asset else { continue };
            let at = match (asset.host, self.host) {
                (Some(host), _) => (host, asset.port, asset.unit),
                // The meter's own device, and so its port and unit.
                (None, Some(host)) => (host, asset.port.or(self.port), asset.unit.or(self.unit)),
                (None, None) => {
                    return Err(refuse(
                        StatusCode::BAD_REQUEST,
                        "Enter the address of the roof and battery devices.",
                    ));
                }
            };
            let found = lookup(at, &mut known).await?;
            let role = if role == DeviceRole::ObservedPv && found.identity.can_limit {
                DeviceRole::Pv
            } else {
                role
            };
            devices.push(accept(role, kind, found)?);
        }
        Ok(devices)
    }

    async fn meter(
        &self,
        ports: &ProvisionedPorts,
        known: &mut Vec<(At, Found)>,
    ) -> Result<Selected, Refusal> {
        let (role, kind) = (DeviceRole::ConnectionMeter, Kind::Meter);
        match (&self.serial_bus, self.host) {
            (None, Some(host)) => accept(
                role,
                kind,
                lookup((host, self.port, self.unit), known).await?,
            ),
            (Some(name), None) => {
                let unit = self.unit.unwrap_or(1);
                if !(1..=247).contains(&unit) {
                    return Err(refuse(
                        StatusCode::BAD_REQUEST,
                        "A unit on a serial bus is 1 to 247.",
                    ));
                }
                let bus = ports.serial_buses.get(name).ok_or_else(|| {
                    refuse(StatusCode::BAD_REQUEST, "Choose a configured serial bus.")
                })?;
                let endpoint = MeterEndpoint::Serial { bus: bus.clone() };
                let identity = endpoint
                    .inspect(unit, None)
                    .await
                    .filter(|id| role.supports(id))
                    .ok_or_else(|| {
                        refuse(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "No supported SunSpec connection meter (model 203) answered on this bus and unit.",
                        )
                    })?;
                Ok(Selected {
                    role,
                    kind,
                    endpoint,
                    unit,
                    identity,
                })
            }
            _ => Err(refuse(
                StatusCode::BAD_REQUEST,
                "Enter the meter's address or choose its serial bus.",
            )),
        }
    }

    fn block(&self, store_path: &str, devices: &[Selected]) -> String {
        let contact = toml::Value::String(self.support.trim().to_owned());
        let store = toml::Value::String(store_path.to_owned());
        let mut block = format!("store_path = {store}\n");
        if !self.support.trim().is_empty() {
            writeln!(&mut block, "support_contact = {contact}").expect("writing a String");
        }
        if let Some(controller) = &self.external_limit_controller
            && (self.roof.is_some() || self.storage.is_some())
        {
            writeln!(
                &mut block,
                "mode = \"shadow\"\nexternal_limit_controller = {}",
                toml::Value::String(controller.trim().to_owned())
            )
            .expect("writing a String");
        }
        let (pv_planes, pv_ac_kw) = self.roof.as_ref().map_or_else(
            || ("[]".to_owned(), 0.0),
            // The wizard asks for the size; the geometry starts as the common
            // German roof and the comment says where to change it.
            |r| {
                (
                    format!(
                        "[{{ kwp = {:?}, tilt_deg = 35.0, azimuth_deg = 180.0 }}]",
                        r.size
                    ),
                    r.power_kw,
                )
            },
        );
        let others = self
            .roof
            .as_ref()
            .and_then(|r| r.others_kwp)
            .map_or_else(String::new, |kwp| format!("others_kwp = {kwp:?}\n"));
        let (battery_kwh, battery_kw) = self
            .storage
            .as_ref()
            .map_or((0.0, 0.0), |r| (r.size, r.power_kw));
        write!(
            &mut block,
            r#"
[api]
tls = true

[site]
fuse_a = {}
pv_ac_kw = {pv_ac_kw:?}
# One entry per plane: azimuth 90 east, 180 south, 270 west; tilt 0 flat.
pv_planes = {pv_planes}
battery_kwh = {battery_kwh:?}
battery_kw = {battery_kw:?}
evse_max_a = 0.0
heat_pump_kw = 0.0
dhw_litres = 0.0
dishwasher_kw_steps = []
[site.para9]
{others}[site.declared]

[tariff]
fixed_ct_per_kwh = {:?}
network_ct_per_kwh = {:?}
standing_charge_eur_per_year = {:?}
modul = "none"
"#,
            self.fuse_a, self.energy_ct, self.network_ct, self.standing_eur
        )
        .expect("writing a String");
        for (id, asset) in [("pv", &self.roof), ("battery", &self.storage)] {
            if let Some(a) = asset {
                let date = toml::Value::String(a.commissioned.clone());
                writeln!(&mut block, "\n[site.declared.{id}]\ncommissioned = {date}")
                    .expect("writing a String");
            }
        }
        for device in devices {
            let rating = self.roof.as_ref().map(|r| r.power_kw);
            block.push_str(&device.driver(self.serial_bus.as_deref(), rating));
        }
        block
    }
}

/// The device at an address, asked once however many assets name it.
async fn lookup(at: At, known: &mut Vec<(At, Found)>) -> Result<Found, Refusal> {
    let (host, port, unit) = at;
    if !is_private(host) || port.is_some_and(|p| !MODBUS_PORTS.contains(&p)) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "Enter a private address. The port is 502 or 1502.",
        ));
    }
    if let Some((_, found)) = known.iter().find(|(k, _)| *k == at) {
        return Ok(found.clone());
    }
    let found = recognise(host, port, unit).await.ok_or_else(|| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "No device this gateway can read answered at {host}. Check that Modbus TCP is \
                 switched on in the device, and enter its port and unit if they were changed."
            ),
        )
    })?;
    known.push((at, found.clone()));
    Ok(found)
}

fn accept(role: DeviceRole, kind: Kind, found: Found) -> Result<Selected, Refusal> {
    if !role.supports(&found.identity) {
        let what = match kind {
            Kind::Meter => "a three-phase connection meter",
            Kind::Inverter => "a solar inverter",
            Kind::Battery => "a battery",
        };
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "The {} at {} does not publish {what}. Where several devices share an \
                 address, enter the Modbus unit of the one you mean.",
                found.identity.label(),
                found.address
            ),
        ));
    }
    Ok(Selected {
        role,
        kind,
        endpoint: MeterEndpoint::Tcp {
            address: found.address,
        },
        unit: found.unit,
        identity: found.identity,
    })
}

impl Selected {
    /// The `[[drivers]]` entry of this asset.
    fn driver(&self, bus: Option<&str>, rating_kw: Option<f64>) -> String {
        let asset = self.role.asset();
        let mut out = String::from("\n[[drivers]]\n");
        let mut line = |key: &str, value: toml::Value| {
            writeln!(&mut out, "{key} = {value}").expect("writing a String");
        };
        let unit = toml::Value::Integer(self.unit.into());
        match (&self.endpoint, self.identity.profile()) {
            (MeterEndpoint::Serial { .. }, _) => {
                line("kind", "serial-sunspec".into());
                line("bus", bus.unwrap_or_default().into());
                line("asset", asset.into());
                line("unit", unit);
            }
            (MeterEndpoint::Tcp { address }, Some(profile)) => {
                line("kind", "profile".into());
                line("profile", profile.id.as_str().into());
                line("asset", asset.into());
                line("address", address_of(*address, profile.port()).into());
                if self.unit != profile.unit() {
                    line("unit", unit);
                }
                if profile.question(self.kind).is_some() {
                    line("confirmed", true.into());
                }
            }
            (MeterEndpoint::Tcp { address }, None) => {
                line("kind", "sunspec".into());
                line("asset", asset.into());
                line("address", address.to_string().into());
                line("unit", unit);
                match rating_kw.filter(|_| self.role == DeviceRole::Pv) {
                    Some(kw) => line("rating_kw", kw.into()),
                    None => line("listens_only", true.into()),
                }
            }
        }
        out
    }
}

/// The address as a profile's configuration states it: without the port where
/// that is the profile's own.
fn address_of(address: SocketAddr, usual: u16) -> String {
    if address.port() == usual {
        address.ip().to_string()
    } else {
        address.to_string()
    }
}

/// Serve first-run commissioning under the permanent gateway credential and TLS identity.
///
/// # Errors
/// Returns an error if the persistent identity or listener cannot be opened.
pub async fn run(
    path: &Path,
    settings: &crate::Settings,
    installer: Arc<Installer>,
) -> anyhow::Result<()> {
    settings.validate_serial().map_err(anyhow::Error::msg)?;
    let store_path = path.canonicalize()?.with_added_extension("redb");
    let store = crate::store::Store::open(&store_path)?;
    let (access, issued) = LocalAccess::resolve(&settings.api, "first-run", Some(&store))?;
    if let Some(line) = issued.announcement() {
        println!("{line}");
    }
    let (signal, stop) = ems_service::Shutdown::channel();
    tokio::spawn(ems_service::shutdown::on_signal(stop.clone()));
    let setup = Setup {
        ports: ProvisionedPorts {
            serial_buses: settings.serial_buses.clone(),
            heat_meter: settings.heat_meter.clone(),
        },
        probing: Arc::default(),
        installer,
        stop,
        store_path: store_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("configuration path requires UTF-8"))?
            .to_owned(),
    };
    let router = Router::new()
        .route(
            "/v1/commissioning/serial-buses",
            get(|State(setup): State<Setup>| async move {
                Json(setup.ports.serial_buses.into_keys().collect::<Vec<_>>())
            }),
        )
        .route("/v1/commissioning/first-meter", post(preview))
        .route("/v1/commissioning/change", get(outcome).post(apply))
        .with_state(setup)
        .layer(axum::middleware::from_fn_with_state(
            access.clone(),
            super::access::require_token,
        ))
        .merge(super::access::session_router(access, true))
        .route(
            "/",
            get(|| async {
                ems_service::edge::file(
                    include_str!("../../ui/first-run.html"),
                    "text/html; charset=utf-8",
                )
            }),
        )
        .route(
            "/first-run.js",
            get(|| async {
                ems_service::edge::file(
                    include_str!("../../ui/first-run.js"),
                    "text/javascript; charset=utf-8",
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                ems_service::edge::file(crate::ui::APP_CSS, "text/css; charset=utf-8")
            }),
        )
        .merge(ems_service::edge::stack())
        .layer(axum::middleware::from_fn(super::problem::as_problem));
    let health = ems_service::Health::new();
    health.bad("commissioning", "waiting for the first confirmed meter");
    let server = ems_service::Server::new(
        ems_service::identity!(),
        settings.service.clone(),
        health,
        router,
    );
    let server = server.with_tls(super::tls::server_config(Some(&store))?.0);
    println!(
        "Open https://{}/ to commission the connection meter.",
        settings.service.listen
    );
    server.run_until(signal).await?;
    Ok(())
}

async fn outcome(State(setup): State<Setup>) -> Result<Json<Option<Receipt>>, StatusCode> {
    setup
        .installer
        .receipt()
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn apply(
    State(setup): State<Setup>,
    who: Option<axum::Extension<ems_service::auth::Authority>>,
    Json(request): Json<super::api::ApplyInstallation>,
) -> Result<Json<Receipt>, (StatusCode, String)> {
    super::api::commit_installation(setup.installer, setup.stop, who.as_deref(), request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(role: DeviceRole, kind: Kind, profile: Option<&'static str>) -> Selected {
        Selected {
            role,
            kind,
            endpoint: MeterEndpoint::Tcp {
                address: "127.0.0.1:1502".parse().unwrap(),
            },
            unit: if profile.is_some() { 71 } else { 2 },
            identity: DeviceIdentity {
                manufacturer: "virtual".into(),
                model: "device".into(),
                version: String::new(),
                serial: "1".into(),
                reads: vec!["meter", "pv", "battery"],
                profile,
                evidence: None,
                inverter_model: None,
                can_limit: false,
            },
        }
    }

    fn facts() -> FirstMeter {
        FirstMeter {
            host: Some("127.0.0.1".parse().unwrap()),
            port: None,
            serial_bus: None,
            unit: None,
            fuse_a: 35,
            phases: 3,
            energy_ct: 20.0,
            network_ct: 7.2,
            standing_eur: 99.0,
            roof: None,
            storage: None,
            external_limit_controller: None,
            support: "Installer \"A\"".into(),
        }
    }

    #[test]
    fn meter_bootstrap_validates_without_inheriting_reference_devices_or_declarations() {
        let meter = [selected(DeviceRole::ConnectionMeter, Kind::Meter, None)];
        let config: crate::Settings = toml::from_str(&facts().block("home.redb", &meter)).unwrap();
        let running =
            super::super::assemble(&config, None, time::OffsetDateTime::now_utc()).unwrap();
        assert!(running.household.pv.is_none());
        assert!(running.household.battery.is_none());
        assert!(running.household.evse.is_none());
        assert!(config.site.declared.is_empty());
        assert_eq!(config.drivers.len(), 1);
        assert_eq!(config.support_contact.as_deref(), Some("Installer \"A\""));
    }

    /// SC-004: one hybrid inverter, entered once, is three assets.
    #[tokio::test]
    async fn one_hybrid_inverter_is_meter_roof_and_battery() {
        let asset = |size| {
            Some(ObservedAsset {
                host: None,
                port: None,
                unit: None,
                power_kw: 10.0,
                size,
                commissioned: "2025-03-01".into(),
                others_kwp: Some(12.5),
            })
        };
        let ask = FirstMeter {
            roof: asset(9.8),
            storage: asset(10.2),
            external_limit_controller: Some("Steuerbox".into()),
            ..facts()
        };
        ask.check_facts().unwrap();
        let mut device =
            ems_drv::testing::FakeRegisters::kostal_plenticore(ems_drv::modbus::map::Order::Little);
        let address = super::super::recognise::tests::serve(move |r| device.respond(r)).await;
        let devices = [
            (DeviceRole::ConnectionMeter, Kind::Meter),
            (DeviceRole::ObservedPv, Kind::Inverter),
            (DeviceRole::ObservedBattery, Kind::Battery),
        ]
        .map(|(role, kind)| Selected {
            endpoint: MeterEndpoint::Tcp { address },
            ..selected(role, kind, Some("kostal-plenticore"))
        });
        let block = ask.block("home.redb", &devices);
        let config: crate::Settings = toml::from_str(&block).unwrap();
        let running = super::super::assemble(&config, None, time::OffsetDateTime::now_utc())
            .unwrap_or_else(|e| panic!("{e}\n{block}"));
        assert_eq!(block.matches("confirmed = true").count(), 1, "{block}");
        assert_eq!(config.site.para9.others_kwp, Some(12.5), "{block}");

        let readings = live_readings(&config, &running, &devices).await;
        let power: Vec<_> = readings.iter().map(|r| (r.asset, r.power_w)).collect();
        assert_eq!(
            power,
            [
                ("meter", Some(2_500.0)),
                ("pv", Some(-4_000.0)),
                ("battery", Some(-800.0)),
            ]
        );
        assert_eq!(readings[2].soc_percent.map(f64::round), Some(55.0));
    }

    #[tokio::test]
    async fn a_device_is_refused_for_what_it_does_not_publish() {
        let mut found = Found {
            address: "127.0.0.1:1502".parse().unwrap(),
            unit: 1,
            identity: selected(DeviceRole::Pv, Kind::Inverter, None).identity,
        };
        found.identity.reads = vec!["pv"];
        let refused = accept(DeviceRole::ConnectionMeter, Kind::Meter, found).err();
        assert!(refused.unwrap().1.contains("connection meter"));
        let public = ("192.0.2.1".parse().unwrap(), None, None);
        let refused = lookup(public, &mut Vec::new()).await.unwrap_err();
        assert_eq!(refused.0, StatusCode::BAD_REQUEST);
    }
}
