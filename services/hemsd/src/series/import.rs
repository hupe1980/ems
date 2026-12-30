//! Taking over the history an earlier hemsd kept.
//!
//! hemsd up to 0.22 wrote its series with `chronix` 0.13, whose files a later
//! `chronix` refuses. An update must neither cost a household its history nor
//! keep the box from controlling while the history is copied. So the old
//! directory is renamed beside the new one, the box starts on an empty series at
//! once, and [`run`] copies the rest in the background.
//!
//! # The order is what loses nothing
//!
//! 1. Every observation, then the quarter hours that follow from them.
//! 2. Then the old quarter hours that the observations no longer fully cover.
//!    The other way round, the quarter in which the old retention cut off would
//!    be computed again from what was left of it, over the whole one.
//!
//! Each step replaces what it wrote before, so an interrupted import starts
//! again from the beginning. The old directory goes last.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Weak;

use chronix::prelude::{FieldValue, Point, SeriesKey};
use chronix_013::arrow::array::{Array as _, Int64Array, StringArray, UInt64Array};
use chronix_013::arrow::compute::cast;
use chronix_013::arrow::datatypes::DataType;
use chronix_013::prelude::{
    Chronix as Chronix013, ChronixConfig as Config013, Parallelism as Parallelism013, RecordBatch,
};

use super::{MEASUREMENT, POINT, QUARTER_HOURS, Series, SeriesError, WATTS};

/// A quarter hour in nanoseconds.
const QUARTER_NS: i64 = 900_000_000_000;

/// Batches between two flushes. A backfill opens a memtable per day it touches,
/// and a gateway has 48 MB for all of them.
const FLUSH_EVERY: usize = 8;

/// What an import copied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    /// Single observations.
    pub observations: usize,
    /// Quarter hours whose observations had already expired.
    pub quarter_hours: usize,
}

/// Where the series of an earlier hemsd waits to be imported.
pub(super) fn waiting(path: &Path) -> PathBuf {
    path.with_added_extension("chronix-0.13")
}

/// Where an imported directory is moved before it is removed, so that a
/// half-removed one is never taken for one that waits.
fn done(path: &Path) -> PathBuf {
    path.with_added_extension("imported")
}

/// Whether anything of a series is on the disk at `path`.
#[must_use]
pub fn exists(path: &Path) -> bool {
    path.exists() || waiting(path).exists() || done(path).exists()
}

/// Move the directory at `path` aside if an earlier hemsd wrote it.
///
/// Whether it did is decided by reading it with the `chronix` that would have
/// written it, not by guessing from an error.
pub(super) fn set_aside(path: &Path) -> Result<bool, SeriesError> {
    let aside = waiting(path);
    if aside.exists() || open(path).is_err() {
        return Ok(false);
    }
    std::fs::rename(path, &aside).map_err(store)?;
    Ok(true)
}

/// Remove an imported directory, including one an earlier start left half
/// removed.
pub(super) fn finish(path: &Path) -> Result<(), SeriesError> {
    let (aside, done) = (waiting(path), done(path));
    if done.exists() {
        std::fs::remove_dir_all(&done).map_err(store)?;
    }
    if aside.exists() {
        std::fs::rename(&aside, &done).map_err(store)?;
        std::fs::remove_dir_all(&done).map_err(store)?;
    }
    Ok(())
}

/// The series of each measurement in the directory that waits.
pub(super) fn contents(path: &Path) -> Result<BTreeMap<String, u64>, SeriesError> {
    let aside = waiting(path);
    if !aside.exists() {
        return Ok(BTreeMap::new());
    }
    let stats = open(&aside)?
        .cardinality(super::LISTED, None)
        .map_err(store)?;
    Ok(stats
        .series_by_measurement
        .into_iter()
        .map(|held| (held.name, held.value))
        .collect())
}

/// Import what waits beside `series`, and remove it once all of it is stored.
///
/// Blocking, and long on a small box: call it on a thread of its own. It ends
/// early, with `None`, when nothing waits or when the series is dropped.
///
/// # Errors
/// [`SeriesError::Store`] where a read or a write fails. What waits is kept, and
/// the next call begins again.
pub fn run(series: &Weak<Series>) -> Result<Option<Imported>, SeriesError> {
    let Some(path) = series.upgrade().map(|s| s.path.clone()) else {
        return Ok(None);
    };
    let aside = waiting(&path);
    if !aside.exists() {
        finish(&path)?;
        return Ok(None);
    }
    let old = open(&aside)?;
    let mut oldest = i64::MAX;
    let Some(observations) = copy(&old, MEASUREMENT, i64::MAX, series, &mut oldest)? else {
        return Ok(None);
    };
    let Some(open) = series.upgrade() else {
        return Ok(None);
    };
    open.db.materialise_rollups().map_err(store)?;
    drop(open);

    // The first quarter that every observation of is still there. Without any
    // observation the summaries are all there is.
    let covered = if oldest == i64::MAX {
        i64::MAX
    } else {
        let start = oldest - oldest.rem_euclid(QUARTER_NS);
        if start == oldest {
            oldest
        } else {
            start + QUARTER_NS
        }
    };
    let Some(quarter_hours) = copy(&old, QUARTER_HOURS, covered, series, &mut oldest)? else {
        return Ok(None);
    };
    old.close().map_err(store)?;
    drop(old);
    finish(&path)?;
    Ok(Some(Imported {
        observations,
        quarter_hours,
    }))
}

/// Read-only: it writes nothing, runs no retention and refuses a directory that
/// is in use.
fn open(path: &Path) -> Result<Chronix013, SeriesError> {
    let mut config = Config013::small(path);
    config.read_only = true;
    config.parallelism = Parallelism013::Serial;
    Chronix013::open(config).map_err(store)
}

/// Copy the rows of one measurement before `until`. `None` when the series was
/// dropped meanwhile.
fn copy(
    old: &Chronix013,
    measurement: &str,
    until: i64,
    series: &Weak<Series>,
    oldest: &mut i64,
) -> Result<Option<usize>, SeriesError> {
    if old.schema(measurement).is_none() {
        return Ok(Some(0));
    }
    let plan = old
        .query()
        .measurement(measurement)
        .range(i64::MIN, until.saturating_sub(1))
        .build()
        .map_err(store)?;
    let mut copied = 0;
    let rows = old.execute_iter(&plan).map_err(store)?;
    for (n, batch) in rows.without_deadline().enumerate() {
        let points = points(measurement, &batch.map_err(store)?)?;
        // Held only for one batch: a box that shuts down closes its series now
        // rather than after an import.
        let Some(open) = series.upgrade() else {
            return Ok(None);
        };
        if let Some(first) = points.iter().map(Point::timestamp).min() {
            *oldest = first.min(*oldest);
        }
        copied += open
            .db
            .backfill(&points)
            .and_then(chronix::InsertResult::into_complete)
            .map_err(store)?;
        if (n + 1).is_multiple_of(FLUSH_EVERY) {
            open.db.flush().map_err(store)?;
        }
    }
    let Some(open) = series.upgrade() else {
        return Ok(None);
    };
    open.db.flush().map_err(store)?;
    Ok(Some(copied))
}

/// The rows of a batch as points of the same measurement.
fn points(measurement: &str, batch: &RecordBatch) -> Result<Vec<Point>, SeriesError> {
    let missing = |what: &str| SeriesError::Store(format!("{measurement} has no column {what}"));
    let column = |name: &str, kind: &DataType| {
        let column = batch.column_by_name(name).ok_or_else(|| missing(name))?;
        cast(column, kind).map_err(store)
    };
    let times = column("_time", &DataType::Int64)?;
    let times = times
        .as_any()
        .downcast_ref::<Int64Array>()
        .ok_or_else(|| missing("_time"))?;
    let names = column(POINT, &DataType::Utf8)?;
    let names = names
        .as_any()
        .downcast_ref::<StringArray>()
        .ok_or_else(|| missing(POINT))?;
    let fields: Vec<_> = batch
        .schema()
        .fields()
        .iter()
        .zip(batch.columns())
        .filter(|(field, _)| field.name().starts_with(WATTS))
        .map(|(field, column)| (field.name().clone(), column.clone()))
        .collect();

    let mut keys = BTreeMap::<&str, SeriesKey>::new();
    (0..batch.num_rows())
        .map(|row| {
            let name = names.value(row);
            let key = if let Some(key) = keys.get(name) {
                key.clone()
            } else {
                let tags = BTreeMap::from([(POINT.to_owned(), name.to_owned())]);
                let key = SeriesKey::new(measurement, tags).map_err(store)?;
                keys.insert(name, key.clone());
                key
            };
            let values = fields
                .iter()
                .filter(|(_, column)| column.is_valid(row))
                .filter_map(|(field, column)| {
                    let value = match column.as_any().downcast_ref::<UInt64Array>() {
                        Some(counts) => FieldValue::U64(counts.value(row)),
                        None => FieldValue::F64(chronix_013::chronix_query::extract_f64(
                            column.as_ref(),
                            row,
                        )?),
                    };
                    Some((field.clone(), value))
                })
                .collect();
            Point::new(key, values, times.value(row)).map_err(store)
        })
        .collect()
}

fn store(error: impl std::fmt::Display) -> SeriesError {
    SeriesError::Store(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{GRID, QUARTER_HOUR_YEARS, ROLLUP, Reading, Resolution};
    use chronix_013::prelude::{FieldValue as Field013, Point as Point013, SeriesKey as Key013};
    use ems_core::prelude::Power;
    use std::sync::Arc;
    use time::{Duration, OffsetDateTime};

    const DAY: Duration = Duration::DAY;
    const WEEK: std::time::Duration = std::time::Duration::from_hours(7 * 24);

    /// The series as hemsd 0.22 opened it.
    fn open_as_0_22(path: &Path) -> Chronix013 {
        let mut config = Config013::small(path);
        config.retention = Some(WEEK);
        config.parallelism = Parallelism013::Serial;
        let old = Chronix013::open(config).unwrap();
        old.ensure_rollup(
            chronix_013::RollupBuilder::new()
                .name(ROLLUP)
                .source(MEASUREMENT)
                .target(QUARTER_HOURS)
                .every("15m")
                .timezone("Europe/Berlin")
                .aggregation(chronix_013::RollupAggFn::Avg)
                .aggregation(chronix_013::RollupAggFn::Min)
                .aggregation(chronix_013::RollupAggFn::Max)
                .aggregation(chronix_013::RollupAggFn::Count)
                .group_by(POINT)
                .retention_ns(QUARTER_HOUR_YEARS * 365 * 24 * 3_600 * 1_000_000_000)
                .build()
                .unwrap(),
        )
        .unwrap();
        old
    }

    fn observation(name: &str, at: OffsetDateTime, watts: f64) -> Point013 {
        let tags = BTreeMap::from([(POINT.to_owned(), name.to_owned())]);
        Point013::new(
            Key013::new(MEASUREMENT, tags).unwrap(),
            BTreeMap::from([(WATTS.to_owned(), Field013::F64(watts))]),
            super::super::nanos(at),
        )
        .unwrap()
    }

    /// Everything a store answers for one point: single observations and quarter
    /// hours.
    type Kept = (Vec<Reading>, Vec<Reading>);

    /// A box after `days` on 0.22, observed every five minutes of every sixth hour: seven days of observations, the older
    /// quarters in the summary only, and the last minutes only in the log
    /// because the power went.
    fn filled_box(path: &Path, now: OffsetDateTime, days: i64) -> Vec<(&'static str, Kept)> {
        let running = path.with_extension("running");
        let old = open_as_0_22(&running);
        let minutes = Duration::days(days).whole_minutes();
        let watts = |minute: i64| 100.0 + f64::from(i32::try_from(minute % 977).unwrap());
        let at = |minute: i64| now - Duration::minutes(minute);
        let older: Vec<_> = (10..minutes)
            .rev()
            .filter(|m| m % 5 == 0 && (m / 60) % 6 == 0)
            .collect();
        for chunk in older.chunks(1_000) {
            let points: Vec<_> = chunk
                .iter()
                .flat_map(|&m| {
                    [
                        observation(GRID, at(m), watts(m)),
                        observation("dach", at(m), -watts(m)),
                    ]
                })
                .collect();
            old.backfill(&points).unwrap().into_complete().unwrap();
        }
        old.flush().unwrap();
        old.materialise_rollups().unwrap();
        old.enforce_retention(WEEK).unwrap();
        for m in (1..10).rev() {
            let points = [
                observation(GRID, at(m), watts(m)),
                observation("dach", at(m), -watts(m)),
            ];
            old.insert_batch(&points).unwrap().into_complete().unwrap();
        }
        let kept = [GRID, "dach"].map(|point| {
            let plan = old
                .query()
                .measurement(MEASUREMENT)
                .tag(POINT, point)
                .range(i64::MIN, i64::MAX)
                .build()
                .unwrap();
            let raw = super::super::readings(&old.execute(&plan).unwrap(), WATTS);
            let summary = old
                .rollup_where(ROLLUP, i64::MIN, i64::MAX, &[(POINT, point)])
                .unwrap();
            let quarters = super::super::readings(&summary, super::super::WATTS_MEAN);
            (point, (raw, quarters))
        });
        // What the disk holds while it runs is what a power cut leaves, once the
        // log's five seconds have passed.
        std::thread::sleep(std::time::Duration::from_secs(6));
        copy_dir(&running, path);
        kept.into()
    }

    fn answers(series: &Series, point: &str, now: OffsetDateTime) -> Kept {
        let raw = series.raw(point, now - 30 * DAY, now + DAY).unwrap();
        let quarters = series
            .window_at_resolution(
                point,
                now - 30 * DAY,
                now + DAY,
                Some(Resolution::QuarterHours),
            )
            .unwrap()
            .readings;
        (raw, quarters)
    }

    fn whole_second() -> OffsetDateTime {
        OffsetDateTime::now_utc().replace_nanosecond(0).unwrap()
    }

    #[test]
    fn a_filled_box_is_updated_and_loses_no_reading() {
        let now = whole_second();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series");
        let kept = filled_box(&path, now, 12);
        let (raw, quarters) = &kept[0].1;
        assert!(
            raw.len() < 9 * 48 && quarters.len() > 11 * 16,
            "the fixture has quarters whose observations are gone: {} and {}",
            raw.len(),
            quarters.len()
        );

        // Twice: an import that was interrupted before its last step starts
        // again on a series that holds all of it.
        let copy = dir.path().join("copy");
        copy_dir(&path, &copy);
        let series = Arc::new(Series::open(&path, 7).unwrap());
        assert_eq!(answers(&series, GRID, now), (vec![], vec![]));
        for attempt in 0..2 {
            let imported = run(&Arc::downgrade(&series)).unwrap().unwrap();
            assert_eq!(imported.observations, 2 * raw.len());
            for (point, expected) in &kept {
                let (observations, summaries) = answers(&series, point, now);
                assert_eq!(observations, expected.0, "{point}, import {attempt}");
                assert_eq!(summaries, expected.1, "{point}, import {attempt}");
            }
            assert!(!waiting(&path).exists() && !done(&path).exists());
            copy_dir(&copy, &waiting(&path));
        }

        // And the store's own upkeep leaves it that way.
        finish(&path).unwrap();
        series.db.materialise_rollups().unwrap();
        series.db.enforce_retention(WEEK).unwrap();
        for (point, expected) in &kept {
            assert_eq!(answers(&series, point, now).1, expected.1, "{point}");
        }
    }

    #[test]
    fn an_import_cut_off_at_any_step_is_completed_by_the_next_start() {
        let now = whole_second();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series");
        let kept = filled_box(&path, now, 12);
        let raw = &kept[0].1.0;

        // Cut off within the observations, inside a quarter hour whose summary
        // the box then forms from half of it, and within the older summaries.
        for (measurement, until) in [
            (MEASUREMENT, raw[raw.len() / 2].at),
            (QUARTER_HOURS, now - time::Duration::days(10)),
        ] {
            let series = Arc::new(Series::open(&path, 7).unwrap());
            let old = open(&waiting(&path)).unwrap();
            let until = i64::try_from(until.unix_timestamp_nanos()).unwrap() + 1;
            let copied = copy(
                &old,
                measurement,
                until,
                &Arc::downgrade(&series),
                &mut i64::MAX.clone(),
            );
            assert!(copied.unwrap().unwrap() > 0, "{measurement}");
            series.db.materialise_rollups().unwrap();
        }
        // And while an imported directory was being removed.
        std::fs::create_dir_all(done(&path).join("half")).unwrap();

        let series = Arc::new(Series::open(&path, 7).unwrap());
        run(&Arc::downgrade(&series)).unwrap().unwrap();
        for (point, expected) in &kept {
            assert_eq!(&answers(&series, point, now), expected, "{point}");
        }
        assert!(!waiting(&path).exists() && !done(&path).exists());

        // Cut off after the last reading, with nothing left that waits.
        std::fs::create_dir_all(done(&path).join("half")).unwrap();
        assert_eq!(run(&Arc::downgrade(&series)).unwrap(), None);
        assert!(!done(&path).exists());
    }

    #[test]
    fn the_box_records_while_the_import_waits_and_keeps_both() {
        let now = whole_second();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series");
        let kept = filled_box(&path, now, 1);

        let series = Arc::new(Series::open(&path, 7).unwrap());
        series.record(now, &[(GRID, Power::new(7.0))]).unwrap();
        run(&Arc::downgrade(&series)).unwrap().unwrap();

        let (raw, _) = answers(&series, GRID, now);
        assert_eq!(raw.len(), kept[0].1.0.len() + 1);
        assert_eq!(raw.last().map(|r| (r.at, r.watts)), Some((now, 7.0)));
    }

    #[test]
    fn what_waits_is_part_of_the_household_and_is_erased_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series");
        filled_box(&path, whole_second(), 1);

        let series = Series::open(&path, 7).unwrap();
        assert_eq!(series.contents().unwrap().get(MEASUREMENT), Some(&2));
        series.erase().unwrap();
        assert!(!waiting(&path).exists());
        assert!(
            Series::open(&path, 7)
                .unwrap()
                .contents()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_directory_of_this_version_is_left_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series");
        let series = Arc::new(Series::open(&path, 7).unwrap());
        assert!(matches!(Series::open(&path, 7), Err(SeriesError::InUse(_))));
        assert!(!waiting(&path).exists());
        assert_eq!(run(&Arc::downgrade(&series)).unwrap(), None);
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
}
