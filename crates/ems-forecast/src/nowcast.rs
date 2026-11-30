//! What today has already said about the roof.
//!
//! [`ResidualModel`] learns the roof: a ratio of what it delivers to what the
//! model says, per hour of the day, averaged over weeks. That is climatology. On
//! an overcast morning it still expects the afternoon it usually gets, and a
//! planner that believes it charges the battery for sun that is not coming, then
//! buys the shortfall at the evening price.
//!
//! The quarter hours already metered today know better. Cloud cover persists
//! over hours, so the ratio the roof showed in the last hour, its **clear-sky
//! index** against the model, is the best estimate of the next hour's. It is
//! worth less with every hour of lead time, and nothing at all by tomorrow. So
//! the forecast blends the two: today's index for the next slots, fading to the
//! learned ratio with a time constant of [`DECAY`].
//!
//! ```text
//! ratio(lead) = w · k_now + (1 − w) · k_learned,   w = exp(−lead / DECAY)
//! ```
//!
//! This is the "smart persistence" of solar forecasting, with the clear-sky
//! model replaced by whatever model the residual is learned against. Behind a
//! weather forecast it corrects the run's error in the hours where numerical
//! weather prediction is weakest. Without one it is the only thing that knows
//! about today's weather at all.
//!
//! Measured on a California benchmark year without weather forecasts
//! (`hemsd benchmark`), together with the arbiter holding a battery to the
//! plan's grid figure: a January in which the planner lost to a battery left on
//! self-consumption now beats it, and the year's share of the perfect-foresight
//! saving rose from 81 % to 94 %. Over twelve simulated winter days it raised
//! the mean saving by a fifth and cut the worst day's loss by a third.

use ems_core::prelude::Slot;

use crate::quantile::Band;
use crate::residual::ResidualModel;

/// How fast today's index gives way to the learned ratio, in quarter hours:
/// two hours.
pub const DECAY: f64 = 8.0;

/// How old the last observation may be and still describe the sky, in quarter
/// hours: one hour. After that, a gap or a night, the forecast is the learned
/// ratio alone.
pub const MEMORY: i64 = 4;

/// How much of the index the latest quarter hour carries. Half: one passing
/// cloud should move the forecast, not decide it.
pub const SMOOTHING: f64 = 0.5;

/// The least the model must predict for a ratio to mean anything, W. At dawn a
/// few watts against a few watts is noise, and the index it gives would swing
/// the whole morning's forecast.
pub const MIN_MODELLED_W: f64 = 100.0;

/// The roof's clear-sky index over the last hour.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Nowcast {
    latest: Option<(Slot, f64)>,
}

fn slots_between(from: Slot, to: Slot) -> i64 {
    (to.start() - from.start()).whole_minutes() / 15
}

impl Nowcast {
    /// Nothing observed yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A quarter hour that has happened: what the model said, and what the
    /// roof made.
    pub fn observe(&mut self, slot: Slot, modelled: f64, actual: f64) {
        if !modelled.is_finite() || !actual.is_finite() || modelled < MIN_MODELLED_W {
            return;
        }
        let k = (actual / modelled).clamp(0.0, 1.5);
        self.latest = Some(match self.latest {
            Some((at, previous)) if (0..=MEMORY).contains(&slots_between(at, slot)) => {
                (slot, SMOOTHING * previous + (1.0 - SMOOTHING) * k)
            }
            _ => (slot, k),
        });
    }

    /// Today's index, if the last observation is recent enough at `now`.
    #[must_use]
    pub fn index(&self, now: Slot) -> Option<f64> {
        self.latest
            .filter(|(at, _)| (0..=MEMORY).contains(&slots_between(*at, now)))
            .map(|(_, k)| k)
    }

    /// The residual's band for `slot`, moved towards today's index by how
    /// soon `slot` comes after `now`.
    ///
    /// The whole band moves, so its relative width stays the residual's own,
    /// as calibrated against outcomes. Without a recent index it is the
    /// residual's band unchanged.
    #[must_use]
    pub fn correct(&self, residual: &ResidualModel, now: Slot, slot: Slot, modelled: f64) -> Band {
        let band = residual.correct(slot, modelled);
        let Some(k) = self.index(now) else {
            return band;
        };
        let learned = residual.ratio_at(slot).max(0.05);
        let lead = slots_between(now, slot).max(0) as f64;
        let w = (-lead / DECAY).exp();
        let f = (w * k + (1.0 - w) * learned) / learned;
        Band {
            p10: band.p10 * f,
            p50: band.p50 * f,
            p90: band.p90 * f,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn at(minutes: i64) -> Slot {
        Slot::containing(datetime!(2026-01-09 08:00:00 UTC) + time::Duration::minutes(minutes))
    }

    #[test]
    fn an_overcast_morning_pulls_the_next_hour_down_and_leaves_tomorrow_alone() {
        let residual = ResidualModel::default();
        let mut n = Nowcast::new();
        for q in 0..4 {
            n.observe(at(q * 15), 4_000.0, 1_000.0);
        }
        let now = at(60);
        let soon = n.correct(&residual, now, at(75), 4_000.0).p50;
        let later = n.correct(&residual, now, at(60 + 8 * 60), 4_000.0).p50;
        let tomorrow = n.correct(&residual, now, at(60 + 24 * 60), 4_000.0).p50;
        assert!(
            soon < 1_400.0,
            "the next quarter hour follows the sky: {soon}"
        );
        assert!(
            later > 3_600.0,
            "eight hours on it is nearly the learned ratio: {later}"
        );
        assert!(
            (tomorrow - 4_000.0).abs() < 1.0,
            "and tomorrow is untouched: {tomorrow}"
        );
    }

    #[test]
    fn an_index_older_than_an_hour_says_nothing() {
        let mut n = Nowcast::new();
        n.observe(at(0), 4_000.0, 1_000.0);
        assert!(n.index(at(60)).is_some());
        assert!(n.index(at(75)).is_none(), "a night or a gap resets it");
    }

    #[test]
    fn dawn_is_not_evidence() {
        let mut n = Nowcast::new();
        n.observe(at(0), 40.0, 2.0);
        assert!(n.index(at(0)).is_none());
    }

    #[test]
    fn one_cloud_moves_the_index_and_does_not_decide_it() {
        let mut n = Nowcast::new();
        n.observe(at(0), 4_000.0, 4_000.0);
        n.observe(at(15), 4_000.0, 0.0);
        assert!((n.index(at(15)).unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_reading_ten_times_the_model_counts_as_one_and_a_half() {
        let mut n = Nowcast::new();
        n.observe(at(0), 1_000.0, 10_000.0);
        assert!((n.index(at(0)).unwrap() - 1.5).abs() < 1e-9);
    }

    #[test]
    fn a_reading_that_is_not_a_number_is_not_evidence() {
        let mut n = Nowcast::new();
        n.observe(at(0), 1_000.0, f64::NAN);
        n.observe(at(0), f64::INFINITY, 500.0);
        assert!(n.index(at(0)).is_none());
    }
}
