//! The forecasts of last resort.
//!
//! Every model in this crate needs something: geometry and a weather feed for
//! [`crate::solar`], weeks of history for [`crate::load::LoadProfile`], sessions
//! for [`crate::session`]. A box on its first morning has none of them, and a
//! box whose WAN has been down since Tuesday has stopped getting the weather.
//!
//! Refusing to forecast is not an option there, because the alternative to a bad
//! plan is the fallback arbiter, which is worse. [`persistence`] needs nothing but
//! the meter: the next hours look like the last one. Its band is wide and grows
//! with the horizon, because a plan made against it should be a plan that does not
//! bet much. A box that has seen a day has a
//! [`LoadProfile`](crate::load::LoadProfile) instead.

use ems_core::prelude::{Horizon, Power, SLOTS_PER_DAY};

use crate::quantile::{Band, Forecast};

/// "The next hours look like the last one."
///
/// `recent` is the most recent observation. The band widens with the distance
/// into the horizon, because persistence is excellent for the next quarter hour
/// and worthless by tomorrow — and a forecast whose band does not grow with the
/// horizon is claiming otherwise.
#[must_use]
pub fn persistence(recent: Power, horizon: Horizon, spread_per_day: f64) -> Forecast {
    let value = recent.get();
    Forecast {
        slots: horizon
            .slots()
            .enumerate()
            .map(|(k, slot)| {
                #[allow(clippy::cast_precision_loss)]
                let days = k as f64 / SLOTS_PER_DAY as f64;
                // Starts at a tenth and grows: right now the last reading is
                // nearly right, and by this time tomorrow it says very little.
                let spread = 0.1 + spread_per_day * days;
                (slot, Band::relative(value, spread))
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn persistence_widens_with_the_horizon() {
        let horizon = Horizon::new(datetime!(2026-03-11 00:00:00 UTC), 192);
        let f = persistence(Power::new(1000.0), horizon, 0.6);
        let first = f.at(horizon.get(0).expect("first")).expect("in horizon");
        let last = f.at(horizon.get(191).expect("last")).expect("in horizon");
        assert!(
            last.width() > first.width() * 3.0,
            "{first} → {last}: a persistence forecast has to admit it decays"
        );
        assert!((first.p50 - 1000.0).abs() < 1e-9);
    }
}
