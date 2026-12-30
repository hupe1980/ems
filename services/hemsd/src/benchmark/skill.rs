//! How good the household forecast is on this house, against forecasts anybody
//! could make.
//!
//! The costs in the report mix the forecast with the battery and the tariff. This
//! scores the forecast alone: [`LoadProfile`], as the planner uses it, beside
//! [`probcast`]'s baselines for metered series. All of them forecast the next day
//! at 14:00, when its prices are out, and only the days every one of them could
//! forecast count. [`homes`] does the same for any number of metered homes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use ems_core::prelude::{Power, Slot};
use ems_forecast::{Basis, LoadProfile};
use probcast::jiff::{Timestamp, civil::Date, tz::TimeZone};
use probcast::{Baseline, Board, Cutoff, Day, Forecaster, Levels, Metric, Quantiles, Task};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{BenchmarkError, Series, read_bounded, refuse};

/// When each forecast is issued, on the day before.
const CUTOFF: Cutoff = Cutoff::Metered(14, 0);

/// The name the profile has in the report.
const EMS: &str = "ems";

/// One forecast's mean scores over the days compared.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Score {
    /// `ems`, or the baseline's name in probcast.
    pub model: String,
    /// Weighted interval score, W: the error of the whole 10–90 band. Lower is
    /// better.
    pub wis_w: f64,
    /// Mean absolute error of the median, W.
    pub mae_w: f64,
    /// How often the household stayed inside the band, which promises 0.8.
    pub coverage: f64,
}

/// The household forecast beside the baselines, best first.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Skill {
    /// Days every forecast was scored on.
    pub days: usize,
    /// One entry per forecast, by weighted interval score.
    pub scores: Vec<Score>,
}

/// The days of history a profile needs: its window, and the scored days its
/// choice of basis rests on.
const MEMORY: usize = (ems_forecast::load::WINDOW_DAYS + ems_forecast::load::JUDGED_DAYS + 1) * 96;

/// The profile a box would have after `watts`, the first of them at `start`.
/// NaN is a quarter hour nobody metered.
fn learned(start: Slot, watts: &[f64]) -> LoadProfile {
    let mut profile = LoadProfile::default();
    for (i, w) in watts
        .iter()
        .enumerate()
        .skip(watts.len().saturating_sub(MEMORY))
    {
        if w.is_finite() {
            let at = start.start() + super::SLOT * i32::try_from(i).unwrap_or(i32::MAX);
            profile.observe(Slot::containing(at), Power::new(*w));
        }
    }
    profile
}

/// The gateway's profile as a forecaster: it learns what the task shows it.
struct Profile;

impl Forecaster for Profile {
    fn name(&self) -> &str {
        EMS
    }

    fn forecast(&self, task: &Task<'_>) -> probcast::Result<Quantiles> {
        let profile = learned(slot(task.history.start()), task.history.values());
        if profile.is_empty() {
            return Err(probcast::Error::no_forecast(
                EMS,
                task.day,
                "nothing has been metered yet",
            ));
        }
        Quantiles::from_rows(
            task.levels.clone(),
            // One choice of basis for the day, as one plan makes it.
            {
                let slots: Vec<Slot> = task.day.starts().map(slot).collect();
                let bands = profile.forecast_slots(slots);
                bands.into_iter().map(|b| [b.p10, b.p50, b.p90])
            },
        )
    }
}

fn slot(at: Timestamp) -> Slot {
    Slot::containing(
        OffsetDateTime::from_unix_timestamp(at.as_second()).unwrap_or(OffsetDateTime::UNIX_EPOCH),
    )
}

/// Score the household forecast on `series`, or `None` where it is too short for
/// every forecast to have answered on one common day.
#[must_use]
pub fn score(series: &Series) -> Option<Skill> {
    measure(series).ok().flatten()
}

fn measure(series: &Series) -> probcast::Result<Option<Skill>> {
    let zone = TimeZone::fixed(probcast::jiff::tz::Offset::from_seconds(
        i32::try_from(series.reading.utc_offset_min * 60).unwrap_or(0),
    )?);
    let mut board = Board::new(CUTOFF);
    let start = Timestamp::from_second(series.start.unix_timestamp())?;
    fill(&mut board, "load", start, &series.load_w, &zone)?;
    Ok(tally(&board, "load"))
}

/// Every forecast compared, the profile first.
fn models() -> Vec<&'static dyn Forecaster> {
    let mut models: Vec<&'static dyn Forecaster> = vec![&Profile];
    models.extend(Baseline::METERED.iter().map(|b| b as &dyn Forecaster));
    models
}

/// Forecast every whole day of `watts` with every model.
fn fill(
    board: &mut Board,
    name: &str,
    start: Timestamp,
    watts: &[f64],
    zone: &TimeZone,
) -> probcast::Result<()> {
    let history = probcast::Series::new(start, 15, watts)?;
    // Whole days only, after the one the first forecast is issued on.
    let date = |at| zone.to_datetime(at).date();
    let first = date(start).tomorrow()?.tomorrow()?;
    let last = date(history.end()).yesterday()?;
    if last < first {
        return Ok(());
    }
    let days = Day::range(first, last, zone, 15)?;
    let levels = Levels::new(&[0.1, 0.5, 0.9])?;
    board.run(name, &models(), history, &days, &levels)
}

/// The mean scores on `name`'s days that every forecast answered.
fn tally(board: &Board, name: &str) -> Option<Skill> {
    let models = models();
    let mut answered: BTreeMap<Date, BTreeSet<&str>> = BTreeMap::new();
    for (series, model, day, _) in board.scores() {
        if series == name {
            answered.entry(day).or_default().insert(model);
        }
    }
    answered.retain(|_, by| by.len() == models.len());
    if answered.is_empty() {
        return None;
    }
    let n = answered.len() as f64;
    let mut scores: Vec<Score> = models
        .iter()
        .map(|model| {
            let mut sum = Score {
                model: model.name().to_owned(),
                wis_w: 0.0,
                mae_w: 0.0,
                coverage: 0.0,
            };
            for day in answered.keys() {
                let Some(s) = board.get(name, model.name(), *day) else {
                    continue;
                };
                sum.wis_w += s.wis.map_or(0.0, |w| w.score) / n;
                sum.mae_w += s.median.map_or(0.0, |m| m.mae) / n;
                sum.coverage += s.intervals.first().map_or(0.0, |i| i.coverage) / n;
            }
            sum
        })
        .collect();
    scores.sort_by(|a, b| a.wis_w.total_cmp(&b.wis_w));
    Some(Skill {
        days: answered.len(),
        scores,
    })
}

/// One metered home beside the baselines.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Home {
    /// The file's name without its extension.
    pub home: String,
    /// Days every forecast was scored on.
    pub days: usize,
    /// What ems plans with, W: its weighted interval score.
    pub ems_wis_w: f64,
    /// How often the household stayed inside ems's band, which promises 0.8.
    pub ems_coverage: f64,
    /// The best baseline on this home.
    pub baseline: String,
    /// Its weighted interval score, W.
    pub baseline_wis_w: f64,
    /// Whether a box at the end of this record plans with its own profile. It
    /// falls back to the last four days alone where those have forecast the home
    /// better.
    pub own_profile: bool,
}

/// How the household forecast does over several metered homes.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Homes {
    /// One entry per home, in the order given.
    pub homes: Vec<Home>,
    /// Homes on which ems beat every baseline.
    pub won: usize,
    /// ems's score over that of each home's best baseline, as a geometric mean:
    /// below 1 is better.
    pub ratio: f64,
    /// The forecast that would have been chosen once for all homes on the first
    /// half of the days, and its score against the 28-day climatology on the
    /// second half: the same question, asked without hindsight.
    pub chosen: Option<Chosen>,
}

/// One forecast chosen on past days and judged on later ones.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Chosen {
    /// The forecast.
    pub model: String,
    /// The first day it is judged on.
    pub from: String,
    /// Its score over the climatology's from that day on; below 1 is better.
    pub ratio: f64,
}

/// Score the household forecast on metered homes, one CSV each: a `time` column
/// (RFC 3339) and a `load_w` column with the mean power of each quarter hour,
/// empty where nothing was metered. Days are German local days.
///
/// # Errors
/// A file that is not such a table, or too short to score.
pub fn homes(files: &[impl AsRef<Path>]) -> Result<Homes, BenchmarkError> {
    let fault = |name: &str, e: probcast::Error| refuse(format!("{name}: {e}"));
    let zone = TimeZone::get("Europe/Berlin").map_err(|e| refuse(e.to_string()))?;
    let mut board = Board::new(CUTOFF).with_reference(Baseline::Climatology.name());
    let mut homes = Vec::new();
    for file in files {
        let file = file.as_ref();
        let name = file
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        if homes.iter().any(|h: &Home| h.home == name) {
            return Err(refuse(format!("{name}: two files have this name")));
        }
        let (start, watts) = metered(&name, &read_bounded(file)?)?;
        fill(&mut board, &name, start, &watts, &zone).map_err(|e| fault(&name, e))?;
        let skill = tally(&board, &name)
            .ok_or_else(|| refuse(format!("{name}: too short for every forecast to answer")))?;
        let (Some(ems), Some(baseline)) = (
            skill.scores.iter().find(|s| s.model == EMS),
            skill.scores.iter().find(|s| s.model != EMS),
        ) else {
            return Err(refuse(format!("{name}: no forecast was scored")));
        };
        homes.push(Home {
            home: name,
            days: skill.days,
            ems_wis_w: ems.wis_w,
            ems_coverage: ems.coverage,
            baseline: baseline.model.clone(),
            baseline_wis_w: baseline.wis_w,
            own_profile: learned(slot(start), &watts).basis() == Basis::Profile,
        });
    }
    let logs: f64 = homes
        .iter()
        .map(|h| (h.ems_wis_w / h.baseline_wis_w).ln())
        .sum();
    let dates: BTreeSet<Date> = board.scores().map(|(_, _, day, _)| day).collect();
    // A choice needs days before it and after it in every home; without them
    // there is no such answer, and the table stands on its own.
    let chosen = dates
        .iter()
        .nth(dates.len() / 2)
        .and_then(|from| board.selection(Metric::Wis, *from).ok())
        .map(|s| Chosen {
            model: s.champion,
            from: s.from.to_string(),
            ratio: s.single.realised.value,
        });
    Ok(Homes {
        won: homes
            .iter()
            .filter(|h| h.ems_wis_w < h.baseline_wis_w)
            .count(),
        ratio: (logs / homes.len().max(1) as f64).exp(),
        homes,
        chosen,
    })
}

/// A home's quarter hours: the first one's start and the watts, NaN for a gap.
fn metered(name: &str, text: &str) -> Result<(Timestamp, Vec<f64>), BenchmarkError> {
    let table = super::Table::parse(name, text)?;
    let (time, load) = (table.column("time")?, table.column("load_w")?);
    let mut start: Option<OffsetDateTime> = None;
    let mut watts = Vec::with_capacity(table.rows.len());
    for (line, row) in &table.rows {
        let raw = table.cell(*line, row, time)?;
        let at = OffsetDateTime::parse(raw, &Rfc3339).map_err(|_| {
            refuse(format!(
                "{name}: line {line}: {raw:?} is not an RFC 3339 time"
            ))
        })?;
        let first = *start.get_or_insert(at);
        let due = first + super::SLOT * i32::try_from(watts.len()).unwrap_or(i32::MAX);
        if at != due || at.unix_timestamp() % 900 != 0 {
            return Err(refuse(format!(
                "{name}: line {line}: {raw} is not the next quarter hour; leave load_w empty \
                 where nothing was metered"
            )));
        }
        watts.push(match table.cell(*line, row, load)? {
            "" => f64::NAN,
            raw => raw
                .parse::<f64>()
                .ok()
                .filter(|w| w.is_finite() && *w >= 0.0)
                .ok_or_else(|| {
                    refuse(format!(
                        "{name}: line {line}: {raw:?} is not a household load in W"
                    ))
                })?,
        });
    }
    let start = start.ok_or_else(|| refuse(format!("{name}: no rows")))?;
    let start = Timestamp::from_second(start.unix_timestamp())
        .map_err(|e| refuse(format!("{name}: {e}")))?;
    Ok((start, watts))
}

impl fmt::Display for Homes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Household forecast for the next day, issued at 14:00: weighted interval score, W, \
             lower is better\n\n{:<16}{:>6}{:>8}{:>9}{:>10}  {:<16}{:<14}",
            "home", "days", "ems", "in band", "baseline", "", "plans with"
        )?;
        for h in &self.homes {
            writeln!(
                f,
                "{:<16}{:>6}{:>8.1}{:>7.0} %{:>10.1}  {:<16}{:<14}",
                h.home,
                h.days,
                h.ems_wis_w,
                h.ems_coverage * 100.0,
                h.baseline_wis_w,
                h.baseline,
                if h.own_profile {
                    "own profile"
                } else {
                    "last 4 days"
                }
            )?;
        }
        writeln!(
            f,
            "\nems beats the best baseline of {} of {} homes; its score is {:.3} of theirs.",
            self.won,
            self.homes.len(),
            self.ratio
        )?;
        if let Some(c) = &self.chosen {
            writeln!(
                f,
                "Chosen once for all homes on the days before {}, {} scores {:.3} of the 28-day \
                 climatology from then on.",
                c.from, c.model, c.ratio
            )?;
        }
        Ok(())
    }
}

/// A mean error below this, in watts, is a series copied from itself.
const COPIED_W: f64 = 0.5;

impl fmt::Display for Skill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "  Household forecast for the next day, issued at 14:00 ({} days, lower is better)\n\n  \
             {:<16}{:>10}{:>10}{:>12}",
            self.days, "", "WIS W", "MAE W", "in band"
        )?;
        for s in &self.scores {
            writeln!(
                f,
                "  {:<16}{:>10.0}{:>10.0}{:>10.0} %",
                s.model,
                s.wis_w,
                s.mae_w,
                s.coverage * 100.0
            )?;
        }
        match self.scores.first() {
            Some(best) if best.model != EMS && best.mae_w < COPIED_W => writeln!(
                f,
                "\n  This load series repeats itself, so {} is exact and the comparison says \
                 nothing about a real household.",
                best.model
            ),
            Some(best) if best.model != EMS => {
                writeln!(
                    f,
                    "\n  {} forecasts this house better than ems.",
                    best.model
                )
            }
            _ => Ok(()),
        }
    }
}
