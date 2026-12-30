//! One day under several seeded weathers, to judge a hedge.
//!
//! A reference day runs a single seeded realisation. A hedge pays its premium on
//! every day and earns it back on a few, so one realisation cannot say whether it
//! is worth buying.
//!
//! This runs the day under `n` seeds and reports the **distribution**: the mean
//! saving, the worst day and the spread between them. A hedge worth buying shows
//! a worse mean and a better worst day.
//!
//! Every realisation comes from `ems-sim`'s own generator, so the days share
//! their statistics with the model that forecasts them. The result is valid as
//! the **difference between two controllers on the same set of days**. It is not
//! an absolute saving figure to show a customer.

use ems_forecast::Calibration;

use crate::scenario::{DayResult, Scenario, run};

/// One controller's outcome over a set of days.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    /// What the days saved, in the order they were run.
    pub savings_eur: Vec<f64>,
    /// What the days left the household short of the service it asked for, at
    /// the household's own prices — the thing a hedge exists to avoid.
    pub unserved_eur: Vec<f64>,
    /// How long the planning took, in seconds of wall clock, summed over the
    /// days. **Not** a benchmark: it is the number that says whether a policy
    /// fits inside a re-planning interval on a gateway box.
    pub seconds: f64,
    /// How the production band did across every day of the sweep.
    ///
    /// Forecast error is correlated across a day, so one day is close to **one**
    /// draw, and [`Calibration::is_well_calibrated`] does not answer on fewer than
    /// [`ems_forecast::CALIBRATION_DAYS`]. The sweep produces independent days;
    /// merging their calibrations gives a coverage figure that can be compared with
    /// the 80 % the band promises. `--days 20` is enough for an answer.
    pub pv_forecast: Calibration,
    /// The same for the load band.
    pub load_forecast: Calibration,
}

impl Spread {
    /// The mean saving.
    #[must_use]
    pub fn mean_saving_eur(&self) -> f64 {
        mean(&self.savings_eur)
    }

    /// The worst day's saving — the number a hedge is bought for.
    #[must_use]
    pub fn worst_saving_eur(&self) -> f64 {
        self.savings_eur
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    }

    /// The best day's, so the spread can be read at a glance.
    #[must_use]
    pub fn best_saving_eur(&self) -> f64 {
        self.savings_eur
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// The mean cost of service the household asked for and did not get.
    #[must_use]
    pub fn mean_unserved_eur(&self) -> f64 {
        mean(&self.unserved_eur)
    }

    /// The worst day's.
    #[must_use]
    pub fn worst_unserved_eur(&self) -> f64 {
        self.unserved_eur
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// How many days it rests on.
    #[must_use]
    pub fn days(&self) -> usize {
        self.savings_eur.len()
    }

    /// Whether the sweep is long enough, and the bands wide enough and no
    /// wider, to call the forecast calibrated.
    ///
    /// Both bands, because a household plans against both and a planner handed
    /// one honest band and one overconfident one is not planning honestly.
    #[must_use]
    pub fn is_well_calibrated(&self) -> bool {
        self.pv_forecast.is_well_calibrated() && self.load_forecast.is_well_calibrated()
    }
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

/// Run `scenario` under `seeds` different weathers and report the spread.
///
/// The seeds are derived from the scenario's own seed rather than drawn, so the
/// whole sweep is a pure function of the scenario and `days` — a back-test that
/// gave different answers on two runs would be the very thing determinism
/// exists to prevent, one level up.
///
/// # Errors
/// When the household described by the scenario is not a valid site.
pub fn spread_over_days(scenario: &Scenario, days: usize) -> anyhow::Result<Spread> {
    // Half the cores: the solver stops on a wall-clock budget, so days that wait
    // for a core would be planned worse than the same days run alone.
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get().div_ceil(2))
        .min(days.max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = |day: usize| -> anyhow::Result<(f64, DayResult)> {
        let mut one = scenario.clone();
        // A different day with the same statistics. The multiplier is the same
        // golden-ratio odd constant `ems-sim` mixes with, so consecutive
        // indices give unrelated weathers rather than neighbouring ones.
        one.weather.seed = scenario
            .weather
            .seed
            .wrapping_add((day as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let started = std::time::Instant::now();
        let result = run(&one)?;
        Ok((started.elapsed().as_secs_f64(), result))
    };
    let mut results = std::thread::scope(|scope| {
        let running: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let day = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if day >= days {
                            return done;
                        }
                        done.push((day, one(day)));
                    }
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect::<Vec<_>>()
    });
    results.sort_by_key(|(day, _)| *day);

    let mut savings = Vec::with_capacity(days);
    let mut unserved = Vec::with_capacity(days);
    let mut pv = Calibration::default();
    let mut load = Calibration::default();
    let mut seconds = 0.0;
    for (_, result) in results {
        let (took, result) = result?;
        seconds += took;
        savings.push(result.saving_eur());
        unserved.push(result.cost.unserved_eur);
        // Each day is one **episode**, whatever its slot count — which is the
        // distinction `Calibration` carries the two counts for.
        pv = pv.merge(result.pv_forecast);
        load = load.merge(result.load_forecast);
    }
    Ok(Spread {
        savings_eur: savings,
        unserved_eur: unserved,
        seconds,
        pv_forecast: pv,
        load_forecast: load,
    })
}
