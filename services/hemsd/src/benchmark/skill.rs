//! How good the household forecast is on this house, against forecasts anybody
//! could make.
//!
//! The costs in the report mix the forecast with the battery and the tariff. This
//! scores the forecast alone: [`LoadProfile`], as the planner uses it, beside
//! [`probcast`]'s baselines for metered series. All of them forecast the next day
//! at 14:00, when its prices are out, and only the days every one of them could
//! forecast count.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ems_core::prelude::{Power, Slot};
use ems_forecast::LoadProfile;
use probcast::jiff::{Timestamp, civil::Date, tz::TimeZone};
use probcast::{Baseline, Board, Cutoff, Day, Forecaster, Levels, Quantiles, Task};
use time::OffsetDateTime;

use super::Series;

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

/// The gateway's profile as a forecaster: it learns what the task shows it.
struct Profile;

impl Forecaster for Profile {
    fn name(&self) -> &str {
        EMS
    }

    fn forecast(&self, task: &Task<'_>) -> probcast::Result<Quantiles> {
        let mut profile = LoadProfile::default();
        let first = slot(task.history.start());
        for (i, watts) in task.history.values().iter().enumerate() {
            let at = first.start() + super::SLOT * i32::try_from(i).unwrap_or(i32::MAX);
            profile.observe(Slot::containing(at), Power::new(*watts));
        }
        if profile.is_empty() {
            return Err(probcast::Error::no_forecast(
                EMS,
                task.day,
                "nothing has been metered yet",
            ));
        }
        Quantiles::from_rows(
            task.levels.clone(),
            task.day.starts().map(|t| {
                let band = profile.band_at(slot(t));
                [band.p10, band.p50, band.p90]
            }),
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
    let start = Timestamp::from_second(series.start.unix_timestamp())?;
    let history = probcast::Series::new(start, 15, &series.load_w)?;
    // Whole days only, after the one the first forecast is issued on.
    let date = |at| zone.to_datetime(at).date();
    let first = date(start).tomorrow()?.tomorrow()?;
    let last = date(history.end()).yesterday()?;
    if last < first {
        return Ok(None);
    }
    let days = Day::range(first, last, &zone, 15)?;
    let mut models: Vec<&dyn Forecaster> = vec![&Profile];
    models.extend(Baseline::METERED.iter().map(|b| b as &dyn Forecaster));
    let mut board = Board::new(CUTOFF);
    board.run(
        "load",
        &models,
        history,
        &days,
        &Levels::new(&[0.1, 0.5, 0.9])?,
    )?;

    let mut answered: BTreeMap<Date, BTreeSet<&str>> = BTreeMap::new();
    for (_, model, day, _) in board.scores() {
        answered.entry(day).or_default().insert(model);
    }
    answered.retain(|_, by| by.len() == models.len());
    if answered.is_empty() {
        return Ok(None);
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
                let Some(s) = board.get("load", model.name(), *day) else {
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
    Ok(Some(Skill {
        days: answered.len(),
        scores,
    }))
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
