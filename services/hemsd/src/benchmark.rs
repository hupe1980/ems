//! Someone else's year, through this planner.
//!
//! [SMART-HEMS-Benchmark](https://github.com/SMART-HEMS-Benchmark/smart-hems-benchmark)
//! publishes houses as a scenario JSON (PV, battery, topology) plus three
//! 15-minute series: load, PV and import/export prices. It has no interface an
//! external HEMS can plug into, so this module brings the scenario to ems instead.
//! It replays the year through the planner the gateway runs.
//!
//! # Why this evaluation is different from the reference days
//!
//! Every reference day draws its weather from `ems-sim`'s own generator, which
//! shares its statistics with the forecast that plans against it. A benchmark
//! year shares nothing with ems: someone else's household, someone else's sun,
//! someone else's tariff. That makes it the one evaluation here that ems did not
//! generate for itself.
//!
//! # Causal, and a bound beside it
//!
//! The benchmark's "AI-TOU" strategy solves each day with the realised load and
//! PV. That is a bound no box can reach. The ems row here plans only from what a
//! box would know at the decision time: the published tariff, and the quarter
//! hours already metered, learned through [`LoadProfile`] and [`ResidualModel`]
//! exactly as the gateway learns them. `--perfect-foresight` adds the
//! like-for-like bound, labelled as one.
//!
//! # What the data is refused for
//!
//! The benchmark's shipped files hold kW in columns named `…_watth_value`, and
//! their timestamps carry no zone. Read literally, the roof is 250× too small or
//! the sun rises at night, and either way the year still produces plausible
//! numbers. So the unit and the UTC offset are **inferred from the PV series**
//! against the scenario's own capacity and solar geometry, and the report says
//! what was inferred. Input that contradicts itself is refused, with the
//! evidence named, rather than replayed.
//!
//! # What it does not exercise
//!
//! The guard. A benchmark house has no § 14a limit, fuse or device envelope.
//! Its topology flags (no grid charging, no export) bound both the plan and the
//! executed slot, and the report counts each quarter hour where execution had
//! to cut the plan.

// Counts here are quarter hours of at most 400 days, far below 2^52, and the
// floats cast back to integers are bounded by construction: offsets within a
// day, and the Wh of a house's quarter hour.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]

pub mod skill;

use std::fmt::Write as _;
use std::path::Path;

use ems_core::prelude::{
    AssetId, Energy, GeoPoint, Horizon, Power, SLOT, SLOTS_PER_DAY, Slot, Soc,
};
use ems_forecast::{Band, Forecast, LoadProfile, PvPlant, ResidualModel};
use ems_optimizer::model::{BatteryModel, Problem, TimedLimit};
use ems_optimizer::solve::AssetNames;
use ems_sim::BatterySim;
use ems_tariff::stack::{PriceStack, SlotPrice};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, UtcOffset};

/// The largest file the replay reads. A year of quarter hours with every column
/// the benchmark ships is about 4 MiB; sixteen times that is generous and still
/// bounded.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The longest series the replay accepts, in days.
pub const MAX_DAYS: usize = 400;

/// The ambient temperature the PV model assumes. The benchmark's PV files carry
/// none, and its load files carry °F for California.
const AMBIENT_C: f64 = 15.0;

/// How far a stated UTC offset may sit from the one the sun implies.
const OFFSET_TOLERANCE_MIN: i64 = 90;

/// Why a benchmark could not be replayed.
#[derive(Debug, thiserror::Error)]
pub enum BenchmarkError {
    /// A file could not be read.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: String,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The input is not what a benchmark scenario is.
    #[error("{0}")]
    Refused(String),
}

fn refuse(message: impl Into<String>) -> BenchmarkError {
    BenchmarkError::Refused(message.into())
}

// ── The house ───────────────────────────────────────────────────────────────

/// The scenario's battery.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Battery {
    /// Usable capacity, kWh.
    pub capacity_kwh: f64,
    /// Largest charging power, kW.
    pub max_charge_kw: f64,
    /// Largest discharging power, kW.
    pub max_discharge_kw: f64,
    /// One-way charging efficiency.
    pub charge_efficiency: f64,
    /// One-way discharging efficiency.
    pub discharge_efficiency: f64,
    /// Lowest state of charge, as a fraction.
    pub soc_min: f64,
    /// Highest state of charge, as a fraction.
    pub soc_max: f64,
    /// State of charge at the first quarter hour.
    pub soc_initial: f64,
}

/// Which energy paths the scenario allows (`topology` in the benchmark).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Topology {
    /// `grid2ess`: the battery may charge from the grid.
    pub grid_to_battery: bool,
    /// `pv2grid`: PV may be exported.
    pub pv_to_grid: bool,
    /// `ess2grid`: the battery may discharge into the grid.
    pub battery_to_grid: bool,
}

/// A benchmark house.
#[derive(Debug, Clone, PartialEq)]
pub struct House {
    /// The scenario's `name`.
    pub name: String,
    /// Installed DC power, kW (`pv.base_capacity`).
    pub pv_kw: f64,
    /// Inverter AC limit, kW: the DC power over `dc_ac_size_ratio`.
    pub ac_kw: f64,
    /// Module tilt from horizontal, degrees.
    pub tilt_deg: f64,
    /// Module azimuth clockwise from north, degrees.
    pub azimuth_deg: f64,
    /// The battery.
    pub battery: Battery,
    /// Allowed energy paths.
    pub topology: Topology,
    /// The most the connection point may feed in, kW, such as the 60 % of
    /// § 9 (2) EEG. The benchmark's scenarios have no field for it.
    pub feed_in_limit_kw: Option<f64>,
}

impl House {
    /// Read the parameters of a benchmark scenario JSON.
    ///
    /// # Errors
    /// A field that is missing, not a number or out of range is refused with
    /// its JSON path.
    pub fn from_json(text: &str) -> Result<Self, BenchmarkError> {
        let v: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| refuse(format!("the scenario is not JSON: {e}")))?;
        let num = |path: &str| -> Result<f64, BenchmarkError> {
            let mut at = &v;
            for key in path.split('.') {
                at = at
                    .get(key)
                    .ok_or_else(|| refuse(format!("the scenario has no {path:?}")))?;
            }
            at.as_f64()
                .filter(|x| x.is_finite())
                .ok_or_else(|| refuse(format!("the scenario's {path:?} is not a number")))
        };
        let flag = |path: &str| -> Result<bool, BenchmarkError> { Ok(num(path)? != 0.0) };
        let fraction = |path: &str| -> Result<f64, BenchmarkError> {
            let x = num(path)?;
            if (0.0..=1.0).contains(&x) {
                Ok(x)
            } else {
                Err(refuse(format!(
                    "the scenario's {path:?} is {x}, outside 0 to 1"
                )))
            }
        };
        let positive = |path: &str| -> Result<f64, BenchmarkError> {
            let x = num(path)?;
            if x > 0.0 {
                Ok(x)
            } else {
                Err(refuse(format!(
                    "the scenario's {path:?} is {x}, not positive"
                )))
            }
        };

        let pv_kw = positive("pv.base_capacity")?;
        let ratio = positive("pv.advanced_para.dc_ac_size_ratio")?;
        let battery = Battery {
            capacity_kwh: positive("ess.capacity")?,
            max_charge_kw: positive("ess.max_charge_power")?,
            max_discharge_kw: positive("ess.max_discharge_power")?,
            charge_efficiency: fraction("ess.charge_efficiency")?,
            discharge_efficiency: fraction("ess.discharge_efficiency")?,
            soc_min: fraction("ess.min_soc")?,
            soc_max: fraction("ess.max_soc")?,
            soc_initial: fraction("ess.initial_soc")?,
        };
        if battery.soc_min >= battery.soc_max {
            return Err(refuse(format!(
                "the scenario's battery window is empty: min_soc {} ≥ max_soc {}",
                battery.soc_min, battery.soc_max
            )));
        }
        let house = Self {
            name: v
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("benchmark scenario")
                // It goes to a terminal as written.
                .replace(|c: char| c.is_control(), "\u{fffd}"),
            pv_kw,
            ac_kw: pv_kw / ratio,
            tilt_deg: num("pv.base_para.tilt")?,
            azimuth_deg: num("pv.base_para.azimuth")?,
            battery,
            topology: Topology {
                grid_to_battery: flag("topology.grid.grid2ess")?,
                pv_to_grid: flag("topology.pv.pv2grid")?,
                battery_to_grid: flag("topology.ess.ess2grid")?,
            },
            feed_in_limit_kw: None,
        };
        house
            .plant()
            .map_err(|e| refuse(format!("the scenario's pv cannot be modelled: {e}")))?;
        Ok(house)
    }

    /// The most that may leave, W: nothing where neither PV nor the battery may
    /// feed in, and otherwise the connection's limit.
    fn feed_in_limit_w(&self) -> Option<f64> {
        if self.topology.pv_to_grid || self.topology.battery_to_grid {
            self.feed_in_limit_kw.map(|kw| kw * 1000.0)
        } else {
            Some(0.0)
        }
    }

    fn plant(&self) -> Result<PvPlant, ems_forecast::PlantError> {
        PvPlant::single(
            Power::from_kw(self.pv_kw),
            Power::from_kw(self.ac_kw),
            self.tilt_deg,
            self.azimuth_deg,
        )
    }

    /// The roof, which [`House::from_json`] has already found valid.
    fn array(&self) -> PvPlant {
        self.plant().unwrap_or(PvPlant::DARK)
    }

    fn battery_sim(&self) -> BatterySim {
        let b = self.battery;
        let mut sim = BatterySim::new(
            Energy::from_kwh(b.capacity_kwh),
            Power::from_kw(b.max_charge_kw),
        );
        sim.max_discharge = Power::from_kw(b.max_discharge_kw);
        // The benchmark states two one-way efficiencies and no converter or
        // standby losses. The simulator applies one cell efficiency in both
        // directions, so it is given their geometric mean: the round trip, which
        // is what a year's accounting depends on, is then exact.
        sim.cell_efficiency = (b.charge_efficiency * b.discharge_efficiency).sqrt();
        sim.proportional_loss = 0.0;
        sim.no_load_loss = Power::ZERO;
        sim.standby_loss = Power::ZERO;
        sim.soc_min = Soc::clamped(b.soc_min);
        sim.soc_max = Soc::clamped(b.soc_max);
        sim.stored = Energy::from_kwh(b.capacity_kwh * b.soc_initial);
        sim
    }
}

// ── The series ──────────────────────────────────────────────────────────────

/// How the PV and load columns were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unit {
    /// Average power over the quarter hour, kW.
    Kw,
    /// Energy over the quarter hour, Wh.
    WhPerQuarterHour,
}

impl Unit {
    fn watts(self, value: f64) -> f64 {
        match self {
            Self::Kw => value * 1000.0,
            Self::WhPerQuarterHour => value * 4.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Kw => "kW",
            Self::WhPerQuarterHour => "Wh per quarter hour",
        }
    }
}

/// What the replay decided about its input, and on what evidence.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Reading {
    /// The unit the PV and load columns were read in.
    pub unit: Unit,
    /// Whether the unit was inferred or stated.
    pub unit_inferred: bool,
    /// The largest PV value in the file, in its own unit.
    pub pv_peak: f64,
    /// The UTC offset of the naive timestamps, minutes.
    pub utc_offset_min: i64,
    /// The civil offset solar geometry implies, minutes.
    pub inferred_offset_min: i64,
    /// Where the fit actually put it, minutes, before rounding to a zone.
    pub sun_offset_min: f64,
    /// Where the roof is.
    pub latitude: f64,
    /// Where the roof is.
    pub longitude: f64,
}

/// The aligned quarter hours a replay runs over.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// The first quarter hour, as the input wrote it.
    pub first_naive: PrimitiveDateTime,
    /// The first quarter hour, UTC.
    pub start: OffsetDateTime,
    /// Household load, W.
    pub load_w: Vec<f64>,
    /// PV production, W.
    pub pv_w: Vec<f64>,
    /// Import price, minor currency units per kWh.
    pub import: Vec<Decimal>,
    /// Export price, minor currency units per kWh.
    pub export: Vec<Decimal>,
    /// Where the roof is.
    pub location: GeoPoint,
    /// What was inferred.
    pub reading: Reading,
}

impl Series {
    /// The number of quarter hours.
    #[must_use]
    pub fn len(&self) -> usize {
        self.load_w.len()
    }

    /// Whether there is nothing to replay.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.load_w.is_empty()
    }

    fn slot(&self, i: usize) -> Slot {
        Slot::containing(self.start + SLOT * i32::try_from(i).unwrap_or(i32::MAX))
    }

    fn naive(&self, i: usize) -> PrimitiveDateTime {
        self.first_naive + SLOT * i32::try_from(i).unwrap_or(i32::MAX)
    }

    fn prices(&self) -> Vec<SlotPrice> {
        (0..self.len())
            .map(|i| SlotPrice {
                slot: self.slot(i),
                market_ct: None,
                contract: None,
                annual_fixed_eur: Decimal::ZERO,
                energy_ct: self.import[i],
                network_ct: Decimal::ZERO,
                levies_ct: Decimal::ZERO,
                import_ct: self.import[i],
                export_ct: self.export[i],
                stufe: None,
                negative_price_hour: false,
                price_known: true,
                co2_g_per_kwh: None,
                support_ct: None,
                export_known: true,
                shared_import_ct: None,
            })
            .collect()
    }
}

/// How the series are to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadOptions {
    /// The unit, or `None` to infer it.
    pub unit: Option<Unit>,
    /// The UTC offset of the timestamps, or `None` to infer it.
    pub utc_offset: Option<UtcOffset>,
    /// Accept a stated offset that contradicts the sun.
    pub trust_offset: bool,
    /// Replay from this date.
    pub from: Option<Date>,
    /// Replay this many days.
    pub days: Option<usize>,
}

/// Read a file, refusing one above [`MAX_FILE_BYTES`] before reading it.
///
/// # Errors
/// An unreadable or oversized file.
pub fn read_bounded(path: &Path) -> Result<String, BenchmarkError> {
    let io = |source| BenchmarkError::Io {
        path: path.display().to_string(),
        source,
    };
    let size = std::fs::metadata(path).map_err(io)?.len();
    if size > MAX_FILE_BYTES {
        return Err(refuse(format!(
            "{}: {size} bytes is more than the {MAX_FILE_BYTES} a benchmark file may have",
            path.display()
        )));
    }
    std::fs::read_to_string(path).map_err(io)
}

/// A comma-separated table with a header row.
struct Table<'a> {
    name: &'a str,
    header: Vec<&'a str>,
    rows: Vec<(usize, Vec<&'a str>)>,
}

impl<'a> Table<'a> {
    fn parse(name: &'a str, text: &'a str) -> Result<Self, BenchmarkError> {
        if text.contains('"') {
            // The benchmark writes no quoted fields. A quote means a writer this
            // reader was not built for, and splitting on commas inside one would
            // shift every later column silently.
            return Err(refuse(format!(
                "{name}: quoted fields are not supported; the benchmark writes none"
            )));
        }
        let mut lines = text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty());
        let header = lines
            .next()
            .map(|(_, l)| l.split(',').map(str::trim).collect())
            .ok_or_else(|| refuse(format!("{name}: the file is empty")))?;
        let rows = lines
            .map(|(n, l)| (n + 1, l.split(',').map(str::trim).collect()))
            .collect();
        Ok(Self { name, header, rows })
    }

    fn column(&self, wanted: &str) -> Result<usize, BenchmarkError> {
        self.header
            .iter()
            .position(|h| *h == wanted)
            .ok_or_else(|| {
                refuse(format!(
                    "{}: no column {wanted:?}; the header is {:?}",
                    self.name, self.header
                ))
            })
    }

    fn cell(&self, line: usize, row: &[&'a str], col: usize) -> Result<&'a str, BenchmarkError> {
        row.get(col).copied().ok_or_else(|| {
            refuse(format!(
                "{}: line {line} has no column {:?}",
                self.name, self.header[col]
            ))
        })
    }

    /// `(timestamp, value)` pairs, refusing what is not a non-negative number.
    fn numbers(&self, value_column: &str) -> Result<Vec<(PrimitiveDateTime, f64)>, BenchmarkError> {
        let t = self.column("report_time")?;
        let c = self.column(value_column)?;
        self.rows
            .iter()
            .map(|(line, row)| {
                let at = parse_time(self.name, *line, self.cell(*line, row, t)?)?;
                let raw = self.cell(*line, row, c)?;
                let value: f64 = raw
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite() && *v >= 0.0)
                    .ok_or_else(|| {
                        refuse(format!(
                            "{}: line {line}, column {value_column:?}: {raw:?} is not a \
                             non-negative number",
                            self.name
                        ))
                    })?;
                Ok((at, value))
            })
            .collect()
    }

    /// `(timestamp, import, export)`, exact.
    fn prices(&self) -> Result<Vec<(PrimitiveDateTime, Decimal, Decimal)>, BenchmarkError> {
        let t = self.column("report_time")?;
        let i = self.price_column("Import")?;
        let e = self.price_column("Export")?;
        let exact = |line: usize, raw: &str, col: usize| -> Result<Decimal, BenchmarkError> {
            raw.parse::<Decimal>().map_err(|_| {
                refuse(format!(
                    "{}: line {line}, column {:?}: {raw:?} is not a price",
                    self.name, self.header[col]
                ))
            })
        };
        self.rows
            .iter()
            .map(|(line, row)| {
                Ok((
                    parse_time(self.name, *line, self.cell(*line, row, t)?)?,
                    exact(*line, self.cell(*line, row, i)?, i)?,
                    exact(*line, self.cell(*line, row, e)?, e)?,
                ))
            })
            .collect()
    }

    /// The benchmark names its price columns after a UK tariff
    /// (`Agile Import price (pence/kWh)`) whatever the currency, so the column is
    /// found by its direction.
    fn price_column(&self, direction: &str) -> Result<usize, BenchmarkError> {
        let found: Vec<usize> = self
            .header
            .iter()
            .enumerate()
            .filter(|(_, h)| h.contains(direction) && h.contains("price"))
            .map(|(i, _)| i)
            .collect();
        match found.as_slice() {
            [one] => Ok(*one),
            [] => Err(refuse(format!(
                "{}: no {direction} price column; the header is {:?}",
                self.name, self.header
            ))),
            _ => Err(refuse(format!(
                "{}: more than one {direction} price column in {:?}",
                self.name, self.header
            ))),
        }
    }
}

fn parse_time(name: &str, line: usize, raw: &str) -> Result<PrimitiveDateTime, BenchmarkError> {
    let format = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    PrimitiveDateTime::parse(raw, &format).map_err(|_| {
        refuse(format!(
            "{name}: line {line}: {raw:?} is not a YYYY-MM-DD HH:MM:SS timestamp"
        ))
    })
}

/// A regular series: its first timestamp, its step and its values. A step that
/// breaks the cadence, a duplicate, or an unsorted row is refused.
fn regular<T: Copy>(
    name: &str,
    rows: &[(PrimitiveDateTime, T)],
) -> Result<(PrimitiveDateTime, Duration, Vec<T>), BenchmarkError> {
    let [(first, _), (second, _), ..] = rows else {
        return Err(refuse(format!("{name}: fewer than two rows")));
    };
    let step = *second - *first;
    if step != SLOT && step != SLOT * 2 && step != SLOT * 4 {
        return Err(refuse(format!(
            "{name}: rows are {} minutes apart; 15, 30 or 60 are supported",
            step.whole_minutes()
        )));
    }
    for pair in rows.windows(2) {
        let (a, b) = (pair[0].0, pair[1].0);
        if b - a != step {
            return Err(refuse(format!(
                "{name}: after {a} the next row is {b}, not {}; a gap, a duplicate or an \
                 unsorted row is refused rather than filled",
                a + step
            )));
        }
    }
    Ok((*first, step, rows.iter().map(|(_, v)| *v).collect()))
}

/// The value in force at `at` in a regular series, held until the next row.
fn held<T: Copy>(
    series: &(PrimitiveDateTime, Duration, Vec<T>),
    at: PrimitiveDateTime,
) -> Option<T> {
    let (first, step, values) = series;
    if at < *first {
        return None;
    }
    let k = usize::try_from((at - *first).whole_minutes() / step.whole_minutes()).ok()?;
    values.get(k).copied()
}

/// The instant after a regular series' last row.
fn span_end<T>(series: &(PrimitiveDateTime, Duration, Vec<T>)) -> PrimitiveDateTime {
    series.0 + series.1 * i32::try_from(series.2.len()).unwrap_or(i32::MAX)
}

/// Infer the unit from the PV peak against the AC capacity.
///
/// A real roof's quarter-hour peak is at most its AC limit in kW, and at most
/// 250 times that in Wh per quarter hour. The two ranges are 250 times apart, so
/// one series cannot fit both. A Wh series is also expected to reach a fifth of
/// its limit somewhere, which any fortnight with a clear hour does: one that does
/// not is a fortnight of fog or a different unit, and either way the replay
/// should not guess.
///
/// # Errors
/// A peak that fits neither reading.
pub fn infer_unit(pv_peak: f64, ac_kw: f64) -> Result<Unit, BenchmarkError> {
    let wh_limit = ac_kw * 250.0;
    if pv_peak <= ac_kw * 1.1 {
        Ok(Unit::Kw)
    } else if pv_peak >= wh_limit * 0.2 && pv_peak <= wh_limit * 1.1 {
        Ok(Unit::WhPerQuarterHour)
    } else {
        Err(refuse(format!(
            "the PV series peaks at {pv_peak}: as kW that is {:.0} % of the {ac_kw:.2} kW AC \
             limit, as Wh per quarter hour {:.1} %. Neither is a roof; state the unit with \
             --series-unit",
            pv_peak / ac_kw * 100.0,
            pv_peak / wh_limit * 100.0
        )))
    }
}

/// Infer the UTC offset of naive timestamps from where in the day the sun is.
///
/// The mean PV day, binned by naive quarter hour, is correlated with the mean
/// clear-sky day at the same place, binned by UTC quarter hour, over all 96
/// circular shifts. The best shift, refined between bins, is the offset in
/// minutes, which the reader then rounds to the nearest half-hour zone. It uses the same array model
/// that plans against the roof, so tilt and azimuth move the peak the same way
/// in both.
///
/// # Errors
/// A series that produced nothing, from which the sun cannot be found.
pub fn infer_offset(
    pv: &[(PrimitiveDateTime, f64)],
    array: &PvPlant,
    location: GeoPoint,
) -> Result<f64, BenchmarkError> {
    let mut observed = [0.0_f64; SLOTS_PER_DAY];
    let mut dates = std::collections::BTreeSet::new();
    for (at, value) in pv {
        let k = usize::from(at.hour()) * 4 + usize::from(at.minute()) / 15;
        observed[k] += value;
        dates.insert(at.date());
    }
    if observed.iter().all(|v| *v <= 0.0) {
        return Err(refuse(
            "the PV series is zero throughout, so its time zone cannot be found from the \
             sun; state it with --utc-offset",
        ));
    }
    let mut clear = [0.0_f64; SLOTS_PER_DAY];
    for date in dates {
        let midnight = date.midnight().assume_utc();
        for (k, c) in clear.iter_mut().enumerate() {
            let slot = Slot::containing(midnight + SLOT * i32::try_from(k).unwrap_or(0));
            *c += array
                .clear_sky_power(location, slot, AMBIENT_C)
                .outflow()
                .get();
        }
    }
    let score = |shift: usize| -> f64 {
        // naive = UTC + offset, so naive bin k is UTC bin k − shift.
        (0..SLOTS_PER_DAY)
            .map(|k| observed[k] * clear[(k + SLOTS_PER_DAY - shift) % SLOTS_PER_DAY])
            .sum()
    };
    let scores: Vec<f64> = (0..SLOTS_PER_DAY).map(score).collect();
    let best = (0..SLOTS_PER_DAY)
        .max_by(|a, b| scores[*a].total_cmp(&scores[*b]))
        .unwrap_or(0);
    // A parabola through the peak and its neighbours places it between bins:
    // a quarter-hour grid alone cannot tell −08:00 from −08:15, and an hourly
    // source interpolated to quarter hours drags the peak by a few minutes.
    let (l, c, r) = (
        scores[(best + SLOTS_PER_DAY - 1) % SLOTS_PER_DAY],
        scores[best],
        scores[(best + 1) % SLOTS_PER_DAY],
    );
    let curvature = l - 2.0 * c + r;
    let fraction = if curvature < 0.0 {
        (0.5 * (l - r) / curvature).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let minutes = (best as f64 + fraction) * 15.0;
    // Into [−12 h, +12 h).
    Ok(if minutes >= 720.0 {
        minutes - 1440.0
    } else {
        minutes
    })
}

/// The civil offset a fitted one stands for: the nearest half hour, which every
/// zone in use is a multiple of except three quarter-hour ones (Nepal, the
/// Chatham Islands and Eucla), which `--utc-offset` states.
fn civil_offset(fitted_min: f64) -> i64 {
    (fitted_min / 30.0).round() as i64 * 30
}

/// Read and align the three series for a house.
///
/// # Errors
/// Any refusal of [`infer_unit`], [`infer_offset`] or the table reader; series
/// that do not overlap; a span longer than [`MAX_DAYS`].
pub fn read_series(
    house: &House,
    load_csv: &str,
    pv_csv: &str,
    prices_csv: &str,
    options: ReadOptions,
) -> Result<Series, BenchmarkError> {
    let load_table = Table::parse("load", load_csv)?;
    let pv_table = Table::parse("pv", pv_csv)?;
    let price_table = Table::parse("prices", prices_csv)?;

    let load_rows = load_table.numbers("load_watth_value")?;
    let pv_rows = pv_table.numbers("pv_watth_value")?;
    let price_rows: Vec<(PrimitiveDateTime, (Decimal, Decimal))> = price_table
        .prices()?
        .into_iter()
        .map(|(t, i, e)| (t, (i, e)))
        .collect();

    let location = location_of(&pv_table)?;
    let pv_peak = pv_rows.iter().map(|(_, v)| *v).fold(0.0, f64::max);
    let (unit, unit_inferred) = match options.unit {
        Some(u) => (u, false),
        None => (infer_unit(pv_peak, house.ac_kw)?, true),
    };
    let sun_offset_min = infer_offset(&pv_rows, &house.array(), location)?;
    let inferred_offset_min = civil_offset(sun_offset_min);
    let utc_offset_min = stated_or_inferred(options, inferred_offset_min, location)?;

    let load = regular("load", &load_rows)?;
    let pv = regular("pv", &pv_rows)?;
    let prices = regular("prices", &price_rows)?;
    for (name, step) in [("load", load.1), ("pv", pv.1)] {
        if step != SLOT {
            return Err(refuse(format!(
                "{name}: rows are {} minutes apart; energy series must be quarter-hourly",
                step.whole_minutes()
            )));
        }
    }

    let mut first = load.0.max(pv.0).max(prices.0);
    let mut last = span_end(&load).min(span_end(&pv)).min(span_end(&prices));
    if let Some(from) = options.from {
        first = first.max(from.midnight());
    }
    if let Some(days) = options.days {
        last = last.min(first + Duration::days(i64::try_from(days).unwrap_or(i64::MAX)));
    }
    if last <= first {
        return Err(refuse(format!(
            "the series do not overlap: load {}…{}, pv {}…{}, prices {}…{}",
            load.0,
            span_end(&load),
            pv.0,
            span_end(&pv),
            prices.0,
            span_end(&prices)
        )));
    }
    let n = usize::try_from((last - first).whole_minutes() / 15).unwrap_or(0);
    if n > MAX_DAYS * SLOTS_PER_DAY {
        return Err(refuse(format!(
            "the series span {} days; at most {MAX_DAYS} are replayed",
            n / SLOTS_PER_DAY
        )));
    }

    let mut series = Series {
        first_naive: first,
        start: first
            .assume_offset(
                UtcOffset::from_whole_seconds(i32::try_from(utc_offset_min * 60).unwrap_or(0))
                    .unwrap_or(UtcOffset::UTC),
            )
            .to_offset(UtcOffset::UTC),
        load_w: Vec::with_capacity(n),
        pv_w: Vec::with_capacity(n),
        import: Vec::with_capacity(n),
        export: Vec::with_capacity(n),
        location,
        reading: Reading {
            unit,
            unit_inferred,
            pv_peak,
            utc_offset_min,
            inferred_offset_min,
            sun_offset_min,
            latitude: location.latitude,
            longitude: location.longitude,
        },
    };
    for i in 0..n {
        let at = first + SLOT * i32::try_from(i).unwrap_or(i32::MAX);
        let missing = || refuse(format!("no value at {at}"));
        series
            .load_w
            .push(unit.watts(held(&load, at).ok_or_else(missing)?));
        series
            .pv_w
            .push(unit.watts(held(&pv, at).ok_or_else(missing)?));
        let (import, export) = held(&prices, at).ok_or_else(missing)?;
        series.import.push(import);
        series.export.push(export);
    }
    Ok(series)
}

/// The offset to replay at: the stated one, unless the sun contradicts it by
/// more than [`OFFSET_TOLERANCE_MIN`] and the caller did not insist.
fn stated_or_inferred(
    options: ReadOptions,
    inferred_offset_min: i64,
    location: GeoPoint,
) -> Result<i64, BenchmarkError> {
    let Some(stated) = options.utc_offset else {
        return Ok(inferred_offset_min);
    };
    let stated = i64::from(stated.whole_minutes());
    if (stated - inferred_offset_min).abs() > OFFSET_TOLERANCE_MIN && !options.trust_offset {
        return Err(refuse(format!(
            "--utc-offset says {}, but the PV series peaks where {} would put solar noon at \
             longitude {:.2}; pass --trust-offset to replay it anyway",
            show_offset(stated),
            show_offset(inferred_offset_min),
            location.longitude
        )));
    }
    Ok(stated)
}

fn location_of(pv: &Table<'_>) -> Result<GeoPoint, BenchmarkError> {
    let lat = pv.column("latitude")?;
    let lon = pv.column("longitude")?;
    let (line, row) = pv.rows.first().ok_or_else(|| refuse("pv: no rows"))?;
    let read = |col: usize, range: std::ops::RangeInclusive<f64>| -> Result<f64, BenchmarkError> {
        let raw = pv.cell(*line, row, col)?;
        raw.parse::<f64>()
            .ok()
            .filter(|x| range.contains(x))
            .ok_or_else(|| {
                refuse(format!(
                    "pv: line {line}, column {:?}: {raw:?} is not a coordinate",
                    pv.header[col]
                ))
            })
    };
    Ok(GeoPoint {
        latitude: read(lat, -90.0..=90.0)?,
        longitude: read(lon, -180.0..=180.0)?,
        altitude_m: 0.0,
    })
}

fn show_naive(at: PrimitiveDateTime) -> String {
    let format = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
    at.format(&format).unwrap_or_else(|_| at.to_string())
}

fn show_offset(minutes: i64) -> String {
    let sign = if minutes < 0 { '−' } else { '+' };
    format!("{sign}{:02}:{:02}", minutes.abs() / 60, minutes.abs() % 60)
}

// ── The controllers ─────────────────────────────────────────────────────────

/// Which controller a row of the report is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Controller {
    /// No PV and no battery: the benchmark's E1 baseline.
    GridOnly,
    /// The roof, no battery.
    PvOnly,
    /// The battery charges from surplus and covers the house: what every home
    /// battery does out of the box, and the baseline that owns the same hardware.
    SelfConsumption,
    /// ems, planning from what a box would know.
    Ems,
    /// ems, shown the realised load and PV: an upper bound.
    EmsPerfectForesight,
}

impl Controller {
    /// The row's label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::GridOnly => "Grid only",
            Self::PvOnly => "PV, no battery",
            Self::SelfConsumption => "Self-consumption",
            Self::Ems => "ems",
            Self::EmsPerfectForesight => "ems, perfect foresight (bound)",
        }
    }
}

/// One quarter hour as it happened.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize)]
pub struct Step {
    /// Battery AC power, W; positive charges.
    pub battery_w: f64,
    /// PV that was used or exported, W, after any curtailment.
    pub pv_w: f64,
    /// Grid import, W.
    pub import_w: f64,
    /// Grid export, W.
    pub export_w: f64,
    /// State of charge at the end of the quarter hour.
    pub soc: f64,
    /// Whether the topology or the feed-in limit cut what the controller asked for.
    pub cut: bool,
}

/// How often ems re-plans, and whether it is shown the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Quarter hours between plans.
    pub replan_slots: usize,
    /// Add the perfect-foresight bound.
    pub perfect_foresight: bool,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        Self {
            replan_slots: 1,
            perfect_foresight: false,
        }
    }
}

/// Execute one quarter hour: apply the topology to the battery command, step
/// the battery, and settle the connection point.
fn execute(house: &House, battery: &mut BatterySim, load_w: f64, pv_w: f64, asked_w: f64) -> Step {
    let t = house.topology;
    let mut command = asked_w;
    let mut cut = false;
    if command > 0.0 && !t.grid_to_battery {
        let surplus = (pv_w - load_w).max(0.0);
        if command > surplus + 1.0 {
            command = surplus;
            cut = true;
        }
    }
    if command < 0.0 && !t.battery_to_grid {
        let need = (load_w - pv_w).max(0.0);
        if -command > need + 1.0 {
            command = -need;
            cut = true;
        }
    }
    let may_leave = house.feed_in_limit_w().unwrap_or(f64::INFINITY);
    let room = (load_w - pv_w + may_leave).max(0.0);
    if command < 0.0 && -command > room + 1.0 {
        command = -room;
        cut = true;
    }
    let actual = battery.step(Power::new(command), SLOT).get();
    let mut pv_used = pv_w;
    let mut grid = load_w - pv_used + actual;
    let roof_may_leave = if t.pv_to_grid { may_leave } else { 0.0 };
    if -grid > roof_may_leave {
        // The inverter holds the roof back.
        pv_used = (pv_used + grid + roof_may_leave).max(0.0);
        grid = load_w - pv_used + actual;
        cut = true;
    }
    Step {
        battery_w: actual,
        pv_w: pv_used,
        import_w: grid.max(0.0),
        export_w: (-grid).max(0.0),
        soc: battery.soc().fraction(),
        cut,
    }
}

/// Replay one controller over the series.
///
/// `progress` is called once per simulated month with the fraction done.
///
/// # Errors
/// A plan that the solver could not produce.
pub fn replay(
    house: &House,
    series: &Series,
    controller: Controller,
    options: ReplayOptions,
    progress: &mut dyn FnMut(f64),
) -> Result<Vec<Step>, BenchmarkError> {
    let n = series.len();
    let mut battery = house.battery_sim();
    let mut steps = Vec::with_capacity(n);
    match controller {
        Controller::GridOnly | Controller::PvOnly | Controller::SelfConsumption => {
            for i in 0..n {
                let load = series.load_w[i];
                let pv = if controller == Controller::GridOnly {
                    0.0
                } else {
                    series.pv_w[i]
                };
                let asked = if controller == Controller::SelfConsumption {
                    pv - load
                } else {
                    0.0
                };
                steps.push(execute(house, &mut battery, load, pv, asked));
            }
        }
        Controller::Ems | Controller::EmsPerfectForesight => {
            let mut planner =
                Planner::new(house, series, controller == Controller::EmsPerfectForesight);
            let month = 30 * SLOTS_PER_DAY;
            for i in 0..n {
                if i % options.replan_slots.max(1) == 0 {
                    planner.plan(i, battery.soc())?;
                }
                let load = series.load_w[i];
                let pv = series.pv_w[i];
                // No plan before the first quarter hour is metered: the box does
                // what every battery does until it knows the house.
                let asked = planner.battery_w(i, load, pv).unwrap_or(pv - load);
                steps.push(execute(house, &mut battery, load, pv, asked));
                planner.observe(i);
                if i > 0 && i % month == 0 {
                    progress(i as f64 / n as f64);
                }
            }
        }
    }
    Ok(steps)
}

/// The planner a box runs, fed what a box would know.
struct Planner<'a> {
    house: &'a House,
    series: &'a Series,
    oracle: bool,
    array: PvPlant,
    prices: Vec<SlotPrice>,
    load: LoadProfile,
    roof: ResidualModel,
    nowcast: ems_forecast::Nowcast,
    names: AssetNames,
    /// From which quarter hour, and per quarter hour the battery power and the
    /// grid exchange the plan expects.
    plan: Option<(usize, Vec<(f64, f64)>)>,
}

impl<'a> Planner<'a> {
    fn new(house: &'a House, series: &'a Series, oracle: bool) -> Self {
        Self {
            house,
            series,
            oracle,
            array: house.array(),
            prices: series.prices(),
            load: LoadProfile::default(),
            roof: ResidualModel::default(),
            nowcast: ems_forecast::Nowcast::new(),
            names: AssetNames {
                battery: AssetId::new("battery").ok(),
                pv: AssetId::new("pv").ok(),
                ..AssetNames::none()
            },
            plan: None,
        }
    }

    fn modelled_pv(&self, slot: Slot) -> f64 {
        self.array
            .clear_sky_power(self.series.location, slot, AMBIENT_C)
            .outflow()
            .get()
    }

    /// Learn from quarter hour `i`, which has now happened.
    fn observe(&mut self, i: usize) {
        let slot = self.series.slot(i);
        self.load.observe(slot, Power::new(self.series.load_w[i]));
        let modelled = self.modelled_pv(slot);
        self.roof.observe(slot, modelled, self.series.pv_w[i]);
        self.nowcast.observe(slot, modelled, self.series.pv_w[i]);
    }

    fn plan(&mut self, from: usize, soc: Soc) -> Result<(), BenchmarkError> {
        let len = SLOTS_PER_DAY.min(self.series.len() - from);
        let horizon = Horizon::new(self.series.slot(from).start(), len);
        let window = from..from + len;
        let (pv, load) = if self.oracle {
            let certain = |values: &[f64]| Forecast {
                slots: horizon
                    .slots()
                    .zip(values)
                    .map(|(s, v)| (s, Band::certain(*v)))
                    .collect(),
            };
            (
                certain(&self.series.pv_w[window.clone()]),
                certain(&self.series.load_w[window.clone()]),
            )
        } else {
            if from == 0 {
                // Nothing metered yet, so nothing to plan from.
                self.plan = None;
                return Ok(());
            }
            let pv = Forecast {
                slots: horizon
                    .slots()
                    .map(|s| {
                        let now = self.series.slot(from);
                        (
                            s,
                            self.nowcast
                                .correct(&self.roof, now, s, self.modelled_pv(s)),
                        )
                    })
                    .collect(),
            };
            let load = if from < SLOTS_PER_DAY {
                ems_forecast::persistence(Power::new(self.series.load_w[from - 1]), horizon, 0.9)
            } else {
                self.load.forecast(horizon)
            };
            (pv, load)
        };
        let prices = PriceStack {
            slots: self.prices[window].to_vec(),
        };
        let b = self.house.battery;
        let soc_of = |x: f64| Soc::clamped(x);
        let mut problem = Problem::new(horizon, &prices, &pv, &load).with_battery(BatteryModel {
            capacity: Energy::from_kwh(b.capacity_kwh),
            soc_now: soc,
            max_charge: Power::from_kw(b.max_charge_kw),
            max_discharge: Power::from_kw(b.max_discharge_kw),
            efficiency_charge: b.charge_efficiency,
            efficiency_discharge: b.discharge_efficiency,
            soc_min: soc_of(b.soc_min),
            soc_max: soc_of(b.soc_max),
            reserve_soc: Soc::ZERO_RESERVE,
            degradation_eur_per_kwh: 0.0,
            grid_charging_allowed: self.house.topology.grid_to_battery,
        });
        problem.limits.feed_in = self
            .house
            .feed_in_limit_w()
            .map(|w| TimedLimit::always(Power::new(w)))
            .into_iter()
            .collect();
        // A replay has to come out the same on every machine: no wall-clock
        // budget, and no marginal values, which only the real-time allocator reads.
        problem.solve_budget_s = 0.0;
        problem.shadow_prices = false;
        let solved = ems_optimizer::solve::solve(&problem, &self.names, horizon.first.start())
            .map_err(|e| {
                refuse(format!(
                    "the planner failed at {}: {e}",
                    self.series.naive(from)
                ))
            })?;
        self.plan = Some((
            from,
            solved
                .flows
                .iter()
                .map(|f| {
                    (
                        f.battery_charge.get() - f.battery_discharge.get(),
                        f.grid_import.get() - f.grid_export.get(),
                    )
                })
                .collect(),
        ));
        Ok(())
    }

    /// What the arbiter would ask of the battery in quarter hour `i`: the
    /// plan's energy, held to the grid exchange the plan expected
    /// (`ems_realtime`'s `held_to_planned_grid`, at quarter-hour resolution).
    fn battery_w(&self, i: usize, load_w: f64, pv_w: f64) -> Option<f64> {
        let (from, flows) = self.plan.as_ref()?;
        let (battery, grid) = flows.get(i.checked_sub(*from)?).copied()?;
        let at_plan = grid - (load_w - pv_w);
        Some(if battery > 0.0 {
            battery.min(at_plan.max(0.0))
        } else if battery < 0.0 {
            battery.max(at_plan.min(0.0))
        } else {
            battery
        })
    }
}

// ── The report ──────────────────────────────────────────────────────────────

/// One controller's year.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Row {
    /// Which controller.
    pub controller: Controller,
    /// What it cost, in the price series' major currency unit. Signed: a year
    /// that earned more than it paid is negative.
    #[serde(with = "rust_decimal::serde::str")]
    pub cost: Decimal,
    /// Energy imported, kWh.
    pub import_kwh: f64,
    /// Energy exported, kWh.
    pub export_kwh: f64,
    /// T1: one less the import over the load.
    pub self_sufficiency: f64,
    /// T2: one less the export over the PV produced.
    pub self_consumption: f64,
    /// The benchmark's E1: the saving against grid only, over grid only.
    pub e1_vs_grid_only: Option<f64>,
    /// The saving against self-consumption, which owns the same battery.
    #[serde(with = "rust_decimal::serde::str")]
    pub saving_vs_self_consumption: Decimal,
    /// State of charge at the end, for a controller with a battery.
    pub closing_soc: Option<f64>,
    /// Quarter hours in which the topology or the feed-in limit cut the controller.
    pub cut_quarter_hours: usize,
}

/// A replay's outcome.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Report {
    /// The scenario's name.
    pub scenario: String,
    /// What was inferred about the input.
    pub reading: Reading,
    /// The first quarter hour, as the input wrote it.
    pub from: String,
    /// The number of quarter hours.
    pub quarter_hours: usize,
    /// Household load over the span, kWh.
    pub load_kwh: f64,
    /// PV over the span, kWh.
    pub pv_kwh: f64,
    /// Quarter hours between ems plans.
    pub replan_minutes: usize,
    /// One row per controller.
    pub rows: Vec<Row>,
    /// The household forecast against simple baselines, where the span is long
    /// enough to compare them.
    pub forecast: Option<skill::Skill>,
}

/// Wh, rounded, as an exact kWh.
fn exact_kwh(watts: f64) -> Decimal {
    Decimal::from((watts / 4.0).round() as i64) / Decimal::ONE_THOUSAND
}

/// What a quarter hour cost, in major units: Wh-rounded energy at the exact
/// price, export credited.
fn cost_of(step: &Step, import: Decimal, export: Decimal) -> Decimal {
    (exact_kwh(step.import_w) * import - exact_kwh(step.export_w) * export) / Decimal::ONE_HUNDRED
}

/// Each controller with its quarter hours, in report order.
pub type Runs = Vec<(Controller, Vec<Step>)>;

/// Run every controller and assemble the report.
///
/// # Errors
/// A plan the solver could not produce.
pub fn run(
    house: &House,
    series: &Series,
    options: ReplayOptions,
    progress: &mut dyn FnMut(Controller, f64),
) -> Result<(Report, Runs), BenchmarkError> {
    let mut controllers = vec![
        Controller::GridOnly,
        Controller::PvOnly,
        Controller::SelfConsumption,
        Controller::Ems,
    ];
    if options.perfect_foresight {
        controllers.push(Controller::EmsPerfectForesight);
    }
    let mut runs = Vec::new();
    for c in controllers {
        let steps = replay(house, series, c, options, &mut |f| progress(c, f))?;
        runs.push((c, steps));
    }
    let report = report(house, series, options, &runs);
    Ok((report, runs))
}

fn report(
    house: &House,
    series: &Series,
    options: ReplayOptions,
    runs: &[(Controller, Vec<Step>)],
) -> Report {
    let kwh = |w: &[f64]| w.iter().sum::<f64>() / 4000.0;
    let load_kwh = kwh(&series.load_w);
    let cost = |steps: &[Step]| -> Decimal {
        steps
            .iter()
            .enumerate()
            .map(|(i, s)| cost_of(s, series.import[i], series.export[i]))
            .sum()
    };
    let costs: Vec<Decimal> = runs.iter().map(|(_, s)| cost(s)).collect();
    let cost_for = |wanted: Controller| {
        runs.iter()
            .position(|(c, _)| *c == wanted)
            .map_or(Decimal::ZERO, |k| costs[k])
    };
    let grid_only = cost_for(Controller::GridOnly);
    let self_consumption = cost_for(Controller::SelfConsumption);
    let rows = runs
        .iter()
        .zip(&costs)
        .map(|((controller, steps), cost)| {
            let import_kwh = steps.iter().map(|s| s.import_w).sum::<f64>() / 4000.0;
            let export_kwh = steps.iter().map(|s| s.export_w).sum::<f64>() / 4000.0;
            let pv_kwh = steps.iter().map(|s| s.pv_w).sum::<f64>() / 4000.0;
            Row {
                controller: *controller,
                cost: cost.round_dp(2),
                import_kwh,
                export_kwh,
                // Conservative in both directions. A battery that charges from
                // the grid and later covers the house would count as local
                // supply under a flow attribution, and one that exports grid
                // energy as PV that left: here the grid gets the credit for
                // every kWh it delivered and PV the blame for every kWh that
                // went out.
                self_sufficiency: if load_kwh > 0.0 {
                    (1.0 - import_kwh / load_kwh).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                self_consumption: if pv_kwh > 0.0 {
                    (1.0 - export_kwh / pv_kwh).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                e1_vs_grid_only: (grid_only > Decimal::ZERO)
                    .then(|| ((grid_only - cost) / grid_only).to_f64().unwrap_or(0.0)),
                saving_vs_self_consumption: (self_consumption - cost).round_dp(2),
                closing_soc: matches!(
                    controller,
                    Controller::SelfConsumption | Controller::Ems | Controller::EmsPerfectForesight
                )
                .then(|| steps.last().map_or(house.battery.soc_initial, |s| s.soc)),
                cut_quarter_hours: steps.iter().filter(|s| s.cut).count(),
            }
        })
        .collect();
    Report {
        scenario: house.name.clone(),
        reading: series.reading.clone(),
        from: show_naive(series.first_naive),
        quarter_hours: series.len(),
        load_kwh,
        pv_kwh: kwh(&series.pv_w),
        replan_minutes: options.replan_slots * 15,
        rows,
        forecast: skill::score(series),
    }
}

impl Report {
    /// The report as a terminal table.
    #[must_use]
    pub fn table(&self) -> String {
        let r = &self.reading;
        let mut out = String::new();
        let days = self.quarter_hours as f64 / 96.0;
        let _ = writeln!(
            out,
            "  {} — {days:.0} days from {}",
            self.scenario, self.from
        );
        let _ = writeln!(
            out,
            "  series read as {} ({}, PV peak {:.3}), timestamps at UTC{} ({}; the PV \
             peak fits UTC{})",
            r.unit.label(),
            if r.unit_inferred {
                "inferred"
            } else {
                "stated"
            },
            r.pv_peak,
            show_offset(r.utc_offset_min),
            if r.utc_offset_min == r.inferred_offset_min {
                "inferred"
            } else {
                "stated"
            },
            show_offset(r.sun_offset_min.round() as i64),
        );
        let _ = writeln!(
            out,
            "  load {:.0} kWh · PV {:.0} kWh · ems re-plans every {} min\n",
            self.load_kwh, self.pv_kwh, self.replan_minutes
        );
        let _ = writeln!(
            out,
            "  {:<31} {:>10} {:>9} {:>9} {:>6} {:>6} {:>6} {:>10} {:>5}",
            "", "cost", "import", "export", "SSR", "SCR", "E1", "saving", "SoC"
        );
        for row in &self.rows {
            let pct = |x: f64| format!("{:.0} %", x * 100.0);
            let _ = writeln!(
                out,
                "  {:<31} {:>10} {:>5.0} kWh {:>5.0} kWh {:>6} {:>6} {:>6} {:>10} {:>5}",
                row.controller.label(),
                row.cost.round_dp(2),
                row.import_kwh,
                row.export_kwh,
                pct(row.self_sufficiency),
                pct(row.self_consumption),
                row.e1_vs_grid_only.map_or_else(|| "–".to_owned(), pct),
                row.saving_vs_self_consumption,
                row.closing_soc.map_or_else(|| "–".to_owned(), pct),
            );
        }
        let cuts: usize = self.rows.iter().map(|r| r.cut_quarter_hours).sum();
        if cuts > 0 {
            let _ = writeln!(
                out,
                "\n  The house cut a controller in {cuts} quarter hours (no grid charging, or \
                 the feed-in limit)."
            );
        }
        let _ = writeln!(
            out,
            "\n  Cost is in the price series' currency, signed: export is credited, so a\n  \
             negative cost earned money and E1 can pass 100 %. Saving is against\n  \
             self-consumption, the controller with the same battery. SSR is 1 − import/load\n  \
             and SCR 1 − export/PV, so energy the battery moves through the grid counts\n  \
             against both."
        );
        if self
            .rows
            .iter()
            .any(|r| r.controller == Controller::EmsPerfectForesight)
        {
            let _ = writeln!(
                out,
                "  The bound sees the realised load and PV, as the benchmark's AI-TOU does. No \
                 box can reach it."
            );
        }
        out.push('\n');
        let _ = match &self.forecast {
            Some(skill) => write!(out, "{skill}"),
            None => writeln!(
                out,
                "  Household forecast: not scored. The baselines need more than a week before the \
                 first day they can forecast."
            ),
        };
        out
    }
}

/// The dispatch of one controller as the benchmark's own timestamps.
#[must_use]
pub fn dispatch_csv(series: &Series, steps: &[Step]) -> String {
    let mut out = String::from("report_time,battery_kw,pv_kw,grid_import_kw,grid_export_kw,soc\n");
    for (i, s) in steps.iter().enumerate() {
        let _ = writeln!(
            out,
            "{},{:.4},{:.4},{:.4},{:.4},{:.4}",
            series
                .naive(i)
                .format(&time::macros::format_description!(
                    "[year]-[month]-[day] [hour]:[minute]:[second]"
                ))
                .unwrap_or_default(),
            s.battery_w / 1000.0,
            s.pv_w / 1000.0,
            s.import_w / 1000.0,
            s.export_w / 1000.0,
            s.soc
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUSE: &str = include_str!("../tests/fixtures/benchmark/scenario.json");

    fn house() -> House {
        House::from_json(HOUSE).expect("the fixture scenario")
    }

    #[test]
    fn the_scenario_is_read_with_its_ac_limit_and_topology() {
        let h = house();
        assert!((h.pv_kw - 10.0).abs() < 1e-9);
        assert!((h.ac_kw - 10.0 / 1.2).abs() < 1e-9);
        assert!((h.battery.capacity_kwh - 20.0).abs() < 1e-9);
        assert!(h.topology.grid_to_battery && h.topology.pv_to_grid && h.topology.battery_to_grid);
    }

    #[test]
    fn a_peak_at_the_ac_limit_is_kw_and_250_times_it_is_wh() {
        assert_eq!(infer_unit(8.33, 8.333).unwrap(), Unit::Kw);
        assert_eq!(
            infer_unit(8.33 * 250.0, 8.333).unwrap(),
            Unit::WhPerQuarterHour
        );
    }

    #[test]
    fn a_peak_that_fits_neither_reading_is_refused_naming_both() {
        let e = infer_unit(8.333 * 30.0, 8.333).unwrap_err().to_string();
        assert!(
            e.contains("as kW") && e.contains("as Wh per quarter hour"),
            "{e}"
        );
    }

    #[test]
    fn a_gap_is_refused_with_its_timestamp() {
        let t = |m: i64| PrimitiveDateTime::MIN + Duration::minutes(m);
        let rows = [(t(0), 1.0), (t(15), 1.0), (t(45), 1.0)];
        let e = regular("load", &rows).unwrap_err().to_string();
        assert!(
            e.contains(&t(15).to_string()) && e.contains(&t(30).to_string()),
            "{e}"
        );
    }

    #[test]
    fn a_non_finite_cell_is_refused_with_its_row_and_column() {
        let csv = "report_time,load_watth_value\n2024-06-01 00:00:00,1\n2024-06-01 00:15:00,NaN\n";
        let t = Table::parse("load", csv).unwrap();
        let e = t.numbers("load_watth_value").unwrap_err().to_string();
        assert!(
            e.contains("line 3") && e.contains("load_watth_value") && e.contains("\"NaN\""),
            "{e}"
        );
    }

    #[test]
    fn a_header_carrying_a_terminal_escape_is_printed_escaped() {
        let csv = "report_time,\u{1b}[2J\n2024-06-01 00:00:00,1\n";
        let t = Table::parse("load", csv).unwrap();
        let e = t.numbers("load_watth_value").unwrap_err().to_string();
        assert!(!e.contains('\u{1b}'), "{e:?}");
        assert!(e.contains("\\u{1b}[2J"), "{e}");
    }

    #[test]
    fn a_quoted_field_is_refused_rather_than_split() {
        let csv = "report_time,load_watth_value\n\"2024-06-01 00:00:00\",1\n";
        assert!(Table::parse("load", csv).is_err());
    }

    #[test]
    fn a_file_above_the_limit_is_refused_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("ems-benchmark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.csv");
        let file = std::fs::File::create(&path).unwrap();
        // A sparse file: the size is there, the bytes never are.
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        let e = read_bounded(&path).unwrap_err().to_string();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(e.contains("more than the"), "{e}");
    }

    #[test]
    fn a_series_longer_than_400_days_is_refused() {
        // A sun at noon UTC over Greenwich, so the unit and the offset both
        // infer and the only thing wrong is the length.
        let days = MAX_DAYS + 1;
        let start = time::macros::datetime!(2024-01-01 00:00:00);
        let format =
            time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
        let (mut load, mut pv, mut prices) = (
            String::from("report_time,load_watth_value\n"),
            String::from("report_time,pv_watth_value,latitude,longitude\n"),
            String::from("report_time,Import price,Export price\n"),
        );
        for i in 0..days * SLOTS_PER_DAY {
            let at = (start + SLOT * i32::try_from(i).unwrap())
                .format(&format)
                .unwrap();
            let k = i % SLOTS_PER_DAY;
            let sun = if (40..56).contains(&k) { 5.0 } else { 0.0 };
            let _ = writeln!(load, "{at},0.5");
            let _ = writeln!(pv, "{at},{sun},51.5,0.0");
            let _ = writeln!(prices, "{at},30,8");
        }
        let e = read_series(&house(), &load, &pv, &prices, ReadOptions::default())
            .unwrap_err()
            .to_string();
        assert!(e.contains("401 days") && e.contains("at most 400"), "{e}");
    }

    #[test]
    fn exact_cost_credits_export_and_rounds_energy_to_the_wh() {
        // 1 kW for a quarter hour is 250 Wh: 0,250 kWh at 40 is 10 minor units.
        let step = Step {
            import_w: 1000.0,
            export_w: 400.0,
            ..Step::default()
        };
        let c = cost_of(&step, Decimal::from(40), Decimal::from(10));
        assert_eq!(c, Decimal::new(9, 2));
    }
}
