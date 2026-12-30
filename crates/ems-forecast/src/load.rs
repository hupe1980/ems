//! Household load: what the house does that nobody controls.
//!
//! The base load of a household is strongly periodic, and the residual around
//! that periodicity is what a forecast has to quantify. On single households,
//! simple seasonal models with empirical quantiles stay competitive with much
//! larger ones (arXiv:2512.00856), and they run on a gateway box in
//! milliseconds.
//!
//! The forecast averages two views of the last weeks. One takes every day of
//! the last four weeks, which has many samples and follows the season. The other
//! takes only days of the same type, workday, Saturday or Sunday, from eight
//! weeks, which knows that a Sunday lunch is not a Tuesday's. Each pools the
//! neighbouring quarter hours, because a kettle at 07:15 one day is a kettle at
//! 07:30 the next. Averaging quantiles of two such views beat both of them, and
//! the four-week view alone, on 30 of 32 measured homes in 2019 and 30 of 31 in
//! 2020 (WPuQ, doi:10.5281/zenodo.5642902).
//!
//! Neither view follows a household whose level jumps: the family is back from
//! a holiday, or a dryer runs for weeks in a new cellar. So the profile keeps
//! score. Each finished day is forecast from the days before it, by the profile
//! and by the last four days alone, and the plan gets the one that was better
//! over the last two weeks ([`LoadProfile::basis`]).

use std::collections::VecDeque;

use ems_core::calendar::Bundesland;
use ems_core::prelude::{DayType, Horizon, Power, Slot};
use time::Date;

use crate::metrics::weighted_interval;
use crate::prior::Prior;
use crate::quantile::{Band, Forecast};

/// Quarter hours in a local day's index.
const QUARTERS: usize = ems_core::prelude::SLOTS_PER_DAY;

/// How many metered days the profile keeps. Eight weeks: eight Saturdays, and a
/// season that has not turned.
pub const WINDOW_DAYS: usize = 56;

/// The days of the view that takes every day type.
const RECENT_DAYS: i64 = 28;

/// Neighbouring quarter hours pooled on each side.
const NEIGHBOURS: usize = 2;

/// The days of the view that follows a jump in level.
const LATEST_DAYS: i64 = 4;

/// Quarter hours it pools on each side: four days are few samples.
const LATEST_NEIGHBOURS: usize = 4;

/// The scored days the choice between the profile and the last days rests on.
pub const JUDGED_DAYS: usize = 14;

/// The smallest number of observations a cell needs before its spread is
/// treated as informative.
pub const MIN_SAMPLES: usize = 3;

/// How many observations a cell needs before the synthetic prior has no say
/// in it: one more than [`MIN_SAMPLES`], so a cell's own spread is already
/// informative when the prior leaves it.
pub const PRIOR_FADE_SAMPLES: usize = 4;

/// How much wider a band gets when it is answered from a **different day type**:
/// a household's Saturday is like its Monday in shape and not in level.
const CROSS_DAY_WIDENING: f64 = 1.5;

/// And when it is answered from a quarter hour the household has never been
/// metered through at all: wide enough that a planner does not bet a battery
/// on it.
const UNSEEN_WIDENING: f64 = 2.0;

/// One metered local day.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Day {
    #[cfg_attr(feature = "serde", serde(with = "ems_core::wire::iso_date"))]
    date: Date,
    kind: DayType,
    /// Mean power of each quarter hour, W; `None` where nothing was metered.
    /// `f32` keeps a whole watt exact far past any household's connection.
    watts: Vec<Option<f32>>,
    /// How the profile and the last days forecast this day from the days before
    /// it: the weighted interval score of each, W.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    score: Option<Score>,
}

impl Day {
    fn new(date: Date, kind: DayType) -> Self {
        Self {
            date,
            kind,
            watts: vec![None; QUARTERS],
            score: None,
        }
    }

    fn at(&self, quarter: usize) -> Option<f64> {
        self.watts.get(quarter).copied().flatten().map(f64::from)
    }
}

/// One day's errors, W. Lower is better.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Score {
    profile: f32,
    latest: f32,
}

/// What a household forecast rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Basis {
    /// The profile: recent days and days of the same type, averaged.
    #[default]
    Profile,
    /// The last four days alone, because they forecast this household better
    /// over the last two weeks: its level has just moved.
    Latest,
}

/// A household's load profile, learned from its own last weeks.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LoadProfile {
    /// Oldest first, at most [`WINDOW_DAYS`].
    days: VecDeque<Day>,
    /// The state whose holiday calendar applies.
    pub land: Bundesland,
    /// The fallback spread for a cell with too little history.
    pub default_spread: f64,
}

impl Default for LoadProfile {
    fn default() -> Self {
        Self::new(Bundesland::Be)
    }
}

/// The values of `sorted` at `q`, interpolated between neighbours. `sorted` is
/// not empty.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let low = at.floor() as usize;
    let high = (low + 1).min(sorted.len() - 1);
    sorted[low] + (sorted[high] - sorted[low]) * (at - low as f64)
}

fn band_of(mut samples: Vec<f64>) -> Option<Band> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable_by(f64::total_cmp);
    Some(Band {
        p10: quantile(&samples, 0.1),
        p50: quantile(&samples, 0.5),
        p90: quantile(&samples, 0.9),
    })
}

/// The quarter hour on the clock, which is what a household lives by.
///
/// Not the ordinal within the day: on the two days the clocks change, that would
/// put every breakfast after three in the morning an hour off. An hour that does
/// not happen stays empty, and in the hour that happens twice the later reading
/// is kept.
fn quarter_of(slot: Slot) -> usize {
    usize::from(slot.local_minute_of_day() / 15)
}

impl LoadProfile {
    /// An empty profile for a state.
    #[must_use]
    pub fn new(land: Bundesland) -> Self {
        Self {
            days: VecDeque::new(),
            land,
            default_spread: 0.4,
        }
    }

    /// Add one observation.
    ///
    /// The first one of a new day closes the day before: that day is scored
    /// against what the days before it would have forecast. A slot older than the
    /// window is ignored.
    pub fn observe(&mut self, slot: Slot, power: Power) {
        let date = slot.local_date();
        let i = match self.days.binary_search_by_key(&date, |d| d.date) {
            Ok(i) => i,
            Err(i) => {
                if i == 0 && self.days.len() == WINDOW_DAYS {
                    return;
                }
                if i == self.days.len() {
                    self.judge_last();
                }
                self.days
                    .insert(i, Day::new(date, DayType::of(slot, self.land)));
                if self.days.len() > WINDOW_DAYS {
                    self.days.pop_front();
                    i - 1
                } else {
                    i
                }
            }
        };
        if let Some(cell) = self.days[i].watts.get_mut(quarter_of(slot)) {
            *cell = Some(power.get() as f32);
        }
    }

    /// Add a whole series.
    pub fn observe_all(&mut self, samples: impl IntoIterator<Item = (Slot, Power)>) {
        for (slot, power) in samples {
            self.observe(slot, power);
        }
    }

    /// Score the newest day against what the days before it would have said.
    fn judge_last(&mut self) {
        let Some(last) = self.days.pop_back() else {
            return;
        };
        let (mut profile, mut latest, mut n) = (0.0, 0.0, 0_u32);
        for quarter in 0..QUARTERS {
            let (Some(actual), Some(own), Some(near)) = (
                last.at(quarter),
                self.blended(last.kind, quarter),
                self.latest(quarter),
            ) else {
                continue;
            };
            profile += weighted_interval(own, actual);
            latest += weighted_interval(near, actual);
            n += 1;
        }
        let score = (n as usize == QUARTERS).then(|| Score {
            profile: (profile / f64::from(n)) as f32,
            latest: (latest / f64::from(n)) as f32,
        });
        self.days.push_back(Day { score, ..last });
    }

    /// Which forecast this household gets: the profile, unless the last four days
    /// alone have been better over the last [`JUDGED_DAYS`] scored days.
    #[must_use]
    pub fn basis(&self) -> Basis {
        let scores = self.days.iter().rev().filter_map(|d| d.score);
        let (mut n, mut lead) = (0, 0.0);
        for score in scores.take(JUDGED_DAYS) {
            n += 1;
            lead += f64::from(score.latest) - f64::from(score.profile);
        }
        if n == JUDGED_DAYS && lead < 0.0 {
            Basis::Latest
        } else {
            Basis::Profile
        }
    }

    /// How many observations back this slot's cell: days of its type metered at
    /// its quarter hour.
    #[must_use]
    pub fn support(&self, slot: Slot) -> usize {
        self.support_of(DayType::of(slot, self.land), quarter_of(slot))
    }

    fn support_of(&self, day_type: DayType, quarter: usize) -> usize {
        self.days
            .iter()
            .filter(|d| d.kind == day_type && d.at(quarter).is_some())
            .count()
    }

    /// The metered days of the `span` calendar days up to the newest one.
    fn last_days(&self, span: i64) -> impl Iterator<Item = &Day> {
        let newest = self.days.back().map(|d| d.date);
        self.days
            .iter()
            .filter(move |d| newest.is_some_and(|n| (n - d.date).whole_days() < span))
    }

    /// What `days` metered at `quarter` and the `around` quarter hours on each
    /// side of it.
    fn pooled<'a>(
        days: impl Iterator<Item = &'a Day>,
        quarter: usize,
        around: usize,
    ) -> Option<Band> {
        let span = quarter.saturating_sub(around)..=(quarter + around).min(QUARTERS - 1);
        band_of(
            days.flat_map(|d| span.clone().filter_map(|q| d.at(q)))
                .collect(),
        )
    }

    /// The quantiles of the last four days around this quarter hour.
    fn latest(&self, quarter: usize) -> Option<Band> {
        Self::pooled(self.last_days(LATEST_DAYS), quarter, LATEST_NEIGHBOURS)
    }

    /// The two views averaged, or `None` where a day type is too new here.
    ///
    /// Few days of one type give an empirical quantile that is too tight, and the
    /// planner would be told the household is more predictable than it is. Their
    /// half-width is inflated by `√((n+1)/(n−1))`, the small-sample correction
    /// for a quantile's own sampling error, which vanishes as `n` grows.
    fn blended(&self, day_type: DayType, quarter: usize) -> Option<Band> {
        let n = self.support_of(day_type, quarter);
        if n < MIN_SAMPLES {
            return None;
        }
        let same = self.days.iter().filter(|d| d.kind == day_type);
        let own = Self::pooled(same, quarter, NEIGHBOURS)?;
        let all = Self::pooled(self.last_days(RECENT_DAYS), quarter, NEIGHBOURS)?;
        let inflate = ((n + 1) as f64 / (n - 1) as f64).sqrt();
        let own = Band {
            p10: (own.p50 - (own.p50 - own.p10) * inflate).max(0.0),
            p50: own.p50,
            p90: own.p50 + (own.p90 - own.p50) * inflate,
        };
        Some(Band {
            p10: f64::midpoint(own.p10, all.p10),
            p50: f64::midpoint(own.p50, all.p50),
            p90: f64::midpoint(own.p90, all.p90),
        })
    }

    /// The band for one slot.
    ///
    /// With too little history the spread is the configured default: a forecast
    /// that admits it is guessing, rather than a narrow band the optimiser would
    /// trust.
    #[must_use]
    pub fn band_at(&self, slot: Slot) -> Band {
        self.band_on(self.basis(), slot)
    }

    fn band_on(&self, basis: Basis, slot: Slot) -> Band {
        let (day_type, quarter) = (DayType::of(slot, self.land), quarter_of(slot));
        if let Some(blended) = self.blended(day_type, quarter) {
            return match basis {
                Basis::Profile => blended,
                Basis::Latest => self.latest(quarter).unwrap_or(blended),
            };
        }
        let median = |days: &mut dyn Iterator<Item = &Day>| {
            band_of(days.filter_map(|d| d.at(quarter)).collect()).map(|b| b.p50)
        };
        if let Some(own) = median(&mut self.days.iter().filter(|d| d.kind == day_type)) {
            return Band::relative(own, self.default_spread);
        }
        // A day type not seen yet: the household's own Monday 07:15 is a far
        // better guess at its Saturday 07:15 than an empty house, which would
        // move every flexible kilowatt-hour into hours believed to be free.
        if let Some(other) = median(&mut self.days.iter()) {
            return Band::relative(other, self.default_spread * CROSS_DAY_WIDENING);
        }
        let all = band_of(
            self.days
                .iter()
                .flat_map(|d| d.watts.iter().flatten().map(|w| f64::from(*w)))
                .collect(),
        );
        // Only a profile with no history at all answers zero; its caller asks
        // `is_empty` first.
        all.map_or(Band::certain(0.0), |b| {
            Band::relative(b.p50, self.default_spread * UNSEEN_WIDENING)
        })
    }

    /// Whether this profile has learned anything at all: one that has seen *any*
    /// of this household can answer for every slot.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.days
            .iter()
            .all(|d| d.watts.iter().all(Option::is_none))
    }

    /// The band of each slot, on one [`Basis`] for all of them.
    #[must_use]
    pub fn forecast_slots(&self, slots: impl IntoIterator<Item = Slot>) -> Vec<Band> {
        let basis = self.basis();
        slots.into_iter().map(|s| self.band_on(basis, s)).collect()
    }

    /// A forecast over a horizon.
    #[must_use]
    pub fn forecast(&self, horizon: Horizon) -> Forecast {
        let basis = self.basis();
        Forecast {
            slots: horizon
                .slots()
                .map(|s| (s, self.band_on(basis, s)))
                .collect(),
        }
    }

    /// The household's learned energy for a whole day of `day_type`, kWh, the
    /// sum of each quarter hour's median, or `None` until every quarter hour of
    /// that day type has been seen at least once.
    #[must_use]
    pub fn day_kwh(&self, day_type: DayType) -> Option<f64> {
        (0..QUARTERS)
            .map(|quarter| {
                let same = self.days.iter().filter(|d| d.kind == day_type);
                Self::pooled(same, quarter, 0).map(|b| b.p50 / 1_000.0 * 0.25)
            })
            .sum()
    }

    /// How much say the synthetic prior still has in `slot`: one where this
    /// household has never been seen at this day type and quarter hour, falling
    /// linearly to zero at [`PRIOR_FADE_SAMPLES`] observations.
    #[must_use]
    pub fn prior_weight(&self, slot: Slot) -> f64 {
        let n = self.support(slot).min(PRIOR_FADE_SAMPLES);
        1.0 - n as f64 / PRIOR_FADE_SAMPLES as f64
    }

    /// The band for one slot, leaning on `prior` where this household's own
    /// history is thin.
    ///
    /// Each percentile is the two bands mixed by [`LoadProfile::prior_weight`]:
    /// the prior alone in a cell nobody has measured, the household alone from
    /// [`PRIOR_FADE_SAMPLES`] observations on — so a box that has learned its
    /// household plans exactly as it did before there was a prior. A cell is
    /// faded on its **own** support rather than on days since installation,
    /// because a box six weeks old has seen thirty Tuesdays and perhaps no
    /// public holiday at all.
    #[must_use]
    pub fn band_with_prior(&self, slot: Slot, prior: &Prior) -> Band {
        self.leaning(self.basis(), slot, prior)
    }

    fn leaning(&self, basis: Basis, slot: Slot, prior: &Prior) -> Band {
        let w = self.prior_weight(slot);
        let own = |slot| self.band_on(basis, slot);
        if w <= 0.0 {
            return own(slot);
        }
        let p = prior.band_at(slot);
        if w >= 1.0 {
            return p;
        }
        let l = own(slot);
        let mix = |own: f64, published: f64| (1.0 - w) * own + w * published;
        Band {
            p10: mix(l.p10, p.p10),
            p50: mix(l.p50, p.p50),
            p90: mix(l.p90, p.p90),
        }
        .sorted()
    }

    /// A forecast over a horizon, leaning on `prior` where history is thin.
    #[must_use]
    pub fn forecast_with_prior(&self, horizon: Horizon, prior: &Prior) -> Forecast {
        let basis = self.basis();
        Forecast {
            slots: horizon
                .slots()
                .map(|s| (s, self.leaning(basis, s, prior)))
                .collect(),
        }
    }

    /// The share of `horizon`'s slots in which the prior still has a say — the
    /// figure a day report gives so a household can see how much of tonight's
    /// plan rests on its own meter and how much on a published average.
    #[must_use]
    pub fn prior_share(&self, horizon: Horizon) -> f64 {
        let (mut leaning, mut all) = (0.0, 0.0);
        for s in horizon.slots() {
            leaning += self.prior_weight(s);
            all += 1.0;
        }
        if all > 0.0 { leaning / all } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// A quarter hour with no history is never forecast as an **empty house**.
    ///
    /// The defect this pins, and it was a whole day wide. A box gates on the
    /// support of the horizon's *first* slot, so a Friday-evening re-plan over
    /// a two-day horizon reached a Saturday whose cells were all empty and was
    /// handed `p10 = p50 = p90 = 0` for every one of them — a household that
    /// uses nothing all weekend, stated with certainty. A plan given that defers
    /// every flexible kilowatt-hour into hours it believes are free and
    /// overstates the § 14a surplus by the whole of the load it did not expect.
    ///
    /// It is the same confident lie `ems_optimizer::SolveError::ForecastTooShort`
    /// refuses one slot at a time, arriving through a forecast that was long
    /// enough.
    #[test]
    fn a_day_type_the_household_has_never_had_is_not_forecast_as_an_empty_house() {
        let mut profile = LoadProfile::new(Bundesland::Be);
        // A week of workdays, and nothing else. 2026-06-01 is a Monday.
        for day in 0..5 {
            for q in 0..96 {
                let slot = Slot::containing(
                    datetime!(2026-06-01 00:00:00 UTC)
                        + time::Duration::days(day)
                        + time::Duration::minutes(15 * q),
                );
                profile.observe(slot, Power::from_kw(0.6));
            }
        }
        // The Saturday. No cell for it, on any quarter hour.
        let saturday = slot_at(5, 7);
        assert_eq!(profile.support(saturday), 0, "no Saturday has been seen");
        let band = profile.band_at(saturday);
        assert!(
            band.p50 > 0.0,
            "a household that has been metered all week does not use nothing on \
             Saturday: {band:?}"
        );
        assert!(
            band.p90 > band.p10,
            "and a band with no evidence behind it has to be wide, not certain: {band:?}"
        );
        assert!(
            band.width() > profile.band_at(slot_at(1, 7)).width(),
            "wider than the cell it stands in for"
        );
    }

    /// …and a quarter hour seen on no day at all still answers from the
    /// household's own level.
    #[test]
    fn an_hour_never_metered_falls_back_to_the_households_own_level() {
        let mut profile = LoadProfile::new(Bundesland::Be);
        // Only the mornings, for a week.
        for day in 0..5 {
            for q in 28..40 {
                let slot = Slot::containing(
                    datetime!(2026-06-01 00:00:00 UTC)
                        + time::Duration::days(day)
                        + time::Duration::minutes(15 * q),
                );
                profile.observe(slot, Power::from_kw(0.8));
            }
        }
        let midnight = slot_at(1, 0);
        let band = profile.band_at(midnight);
        assert!(band.p50 > 0.0, "{band:?}");
        assert!(band.p90 > band.p50, "{band:?}");
    }

    /// A profile that has learned nothing says so, rather than answering zero.
    #[test]
    fn an_empty_profile_is_empty_rather_than_confidently_nothing() {
        let profile = LoadProfile::new(Bundesland::Be);
        assert!(profile.is_empty());
        // It still answers — the type has no "unknown" — and the caller is the
        // one that must not ask.
        assert_eq!(profile.band_at(slot_at(0, 12)), Band::certain(0.0));

        let mut one = LoadProfile::new(Bundesland::Be);
        one.observe(slot_at(0, 12), Power::from_kw(0.5));
        assert!(!one.is_empty(), "one reading is history");
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_profile_survives_a_round_trip_through_json() {
        // The box keeps its learning as JSON, which refuses some types the
        // derive accepts, and only at run time.
        let mut profile = LoadProfile::new(Bundesland::Be);
        let start = Slot::containing(time::macros::datetime!(2026-01-15 00:00:00 UTC));
        for i in 0..192 {
            profile.observe(start.offset(i), Power::from_kw(0.6123));
        }

        let json = serde_json::to_string(&profile).expect("a profile has to be storable as JSON");
        let back: LoadProfile = serde_json::from_str(&json).expect("and readable again");
        assert_eq!(back, profile);
        assert!(back.support(start) > 0, "with its history intact");
    }
    fn slot_at(day: i32, hour: u8) -> Slot {
        // 2026-06-01 is a Monday.
        let base = datetime!(2026-06-01 00:00:00 UTC);
        Slot::containing(
            base + time::Duration::days(i64::from(day)) + time::Duration::hours(i64::from(hour)),
        )
    }

    #[test]
    fn a_profile_learns_the_shape_of_a_weekday() {
        let mut p = LoadProfile::new(Bundesland::Be);
        // Four Mondays with a 500 W evening.
        for week in 0..4 {
            p.observe(slot_at(week * 7, 18), Power::new(500.0));
        }
        let band = p.band_at(slot_at(28, 18));
        assert_eq!(band.p50, 500.0);
        assert_eq!(band.width(), 0.0, "a perfectly repeatable household");
    }

    #[test]
    fn the_spread_comes_from_what_was_actually_observed() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for (day, watts) in [
            (0, 200.0),
            (7, 400.0),
            (14, 600.0),
            (21, 800.0),
            (28, 1000.0),
        ] {
            p.observe(slot_at(day, 18), Power::new(watts));
        }
        let band = p.band_at(slot_at(35, 18));
        assert!(band.is_ordered());
        // All five Mondays have a median of 600 W, the last four weeks of 700.
        assert_eq!(band.p50, 650.0);
        assert!(band.p10 <= 400.0 && band.p90 >= 800.0, "{band:?}");
    }

    /// Without a window a box plans its summer on last winter's evenings.
    #[test]
    fn a_household_that_changed_is_followed_within_the_window() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for day in 0..200 {
            let watts = if day < 100 { 900.0 } else { 300.0 };
            p.observe(slot_at(day, 18), Power::new(watts));
        }
        assert_eq!(p.band_at(slot_at(201, 18)).p50, 300.0);
        assert!(p.days.len() <= WINDOW_DAYS, "the record is bounded");
    }

    /// The kettle moves by a quarter hour from day to day.
    #[test]
    fn a_peak_that_moves_by_a_quarter_hour_widens_its_neighbours() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for day in 0..28 {
            for q in 0..96 {
                let watts = if q == 28 + day % 3 { 2_000.0 } else { 200.0 };
                p.observe(slot_at(day, 0).offset(i64::from(q)), Power::new(watts));
            }
        }
        let beside = p.band_on(Basis::Profile, slot_at(28, 0).offset(31));
        assert!(beside.p90 > 1_000.0, "{beside:?}");
        assert_eq!(beside.p50, 200.0);
    }

    /// A device that runs for weeks lifts every quarter hour at once.
    #[test]
    fn a_household_whose_level_jumped_is_forecast_by_its_last_days() {
        let mut p = LoadProfile::new(Bundesland::Be);
        let feed = |p: &mut LoadProfile, days: std::ops::Range<i32>, level: f64| {
            for day in days {
                for q in 0..96 {
                    let wobble = f64::from((day * 37 + q * 11) % 50);
                    let weekend = if day % 7 >= 5 { 300.0 } else { 0.0 };
                    let slot = slot_at(day, 0).offset(i64::from(q));
                    p.observe(slot, Power::new(level + weekend + wobble));
                }
            }
        };
        feed(&mut p, 0..56, 200.0);
        assert_eq!(p.basis(), Basis::Profile, "its weekends differ");
        feed(&mut p, 56..70, 1_200.0);
        assert_eq!(p.basis(), Basis::Latest);
        // A Tuesday, from the four days before it.
        assert!(p.band_at(slot_at(71, 12)).p50 >= 1_200.0);
    }

    #[test]
    fn a_late_reading_joins_its_own_day_and_one_older_than_the_window_is_ignored() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for day in 0..56 {
            p.observe(slot_at(day, 12), Power::new(300.0));
        }
        let before = p.clone();
        p.observe(slot_at(-3, 12), Power::new(9_000.0));
        assert_eq!(p, before);
        p.observe(slot_at(10, 13), Power::new(500.0));
        assert_eq!(p.days.len(), WINDOW_DAYS);
        assert_eq!(p.support(slot_at(10, 13)), 1);
    }

    #[test]
    fn a_cell_with_too_little_history_widens_instead_of_pretending() {
        let mut p = LoadProfile::new(Bundesland::Be);
        p.observe(slot_at(0, 18), Power::new(500.0));
        let band = p.band_at(slot_at(7, 18));
        assert_eq!(band.p50, 500.0);
        assert!(band.width() > 0.0, "one observation is not certainty");
        assert_eq!(p.support(slot_at(7, 18)), 1);
    }

    #[test]
    fn weekdays_and_weekends_are_kept_apart() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for week in 0..4 {
            p.observe(slot_at(week * 7, 12), Power::new(300.0)); // Mondays
            p.observe(slot_at(week * 7 + 6, 12), Power::new(900.0)); // Sundays
        }
        let monday = p.band_at(slot_at(28, 12)).p50;
        let sunday = p.band_at(slot_at(34, 12)).p50;
        assert!(sunday >= monday + 300.0, "{monday} W, {sunday} W");
    }

    #[test]
    fn an_unseen_slot_forecasts_nothing_rather_than_something_invented() {
        let p = LoadProfile::new(Bundesland::Be);
        assert_eq!(p.band_at(slot_at(0, 3)), Band::certain(0.0));
    }

    #[test]
    fn a_forecast_covers_every_slot_of_its_horizon_in_order() {
        let mut p = LoadProfile::new(Bundesland::Be);
        for week in 0..4 {
            for hour in 0..24 {
                p.observe(slot_at(week * 7, hour), Power::new(f64::from(hour) * 20.0));
            }
        }
        let f = p.forecast(Horizon::new(slot_at(28, 0).start(), 96));
        assert_eq!(f.slots.len(), 96);
        assert!(f.is_ordered());
    }

    #[test]
    fn breakfast_stays_at_breakfast_when_the_clocks_change() {
        use time::macros::datetime;
        // 07:00 on the clock is quarter 28 on every day, also on the short one
        // and the long one.
        for at in [
            datetime!(2026-03-28 06:00 UTC),
            datetime!(2026-03-29 05:00 UTC),
            datetime!(2026-10-25 06:00 UTC),
        ] {
            assert_eq!(quarter_of(Slot::containing(at)), 28, "{at}");
        }
        let last = Slot::containing(datetime!(2026-10-25 22:45 UTC));
        assert_eq!(quarter_of(last), QUARTERS - 1);
    }
}
