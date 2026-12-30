//! The elapsed time `eebus` counts in.

use core::time::Duration as StdDuration;

use time::{Duration, OffsetDateTime};

use crate::{Now, Steady};

/// Time since a driver was built.
///
/// The heartbeat check of `[LPC-911]` and with it the failsafe are timed by
/// this, so it counts on the steady clock and never runs backwards.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Elapsed {
    started: Steady,
    /// The latest moment seen.
    latest: Now,
}

impl Elapsed {
    pub(crate) const fn starting(at: Now) -> Self {
        Self {
            started: at.steady,
            latest: at,
        }
    }

    /// The time elapsed at `now`, never less than at the call before: the
    /// control loop stamps a command when its tick begins, a few milliseconds
    /// behind what the transport has already reported.
    pub(crate) fn advance(&mut self, now: Now) -> StdDuration {
        if now.steady >= self.latest.steady {
            self.latest = now;
        }
        self.elapsed()
    }

    /// The time elapsed at the last call.
    pub(crate) fn elapsed(&self) -> StdDuration {
        self.started.until(self.latest.steady)
    }

    /// When an elapsed time is reached.
    pub(crate) fn steady(&self, elapsed: StdDuration) -> Steady {
        self.started + signed(elapsed)
    }

    /// The calendar time of an elapsed time, on the clock as it is set now.
    pub(crate) fn wall(&self, elapsed: StdDuration) -> OffsetDateTime {
        self.latest.at(self.steady(elapsed)).wall
    }
}

fn signed(elapsed: StdDuration) -> Duration {
    Duration::try_from(elapsed).unwrap_or(Duration::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const START: OffsetDateTime = datetime!(2026-01-15 12:00:00 UTC);

    #[test]
    fn a_clock_that_was_set_changes_the_date_of_an_end_and_not_the_wait() {
        for hours in [-3, 3] {
            let start = Now::simulated(START);
            let mut clock = Elapsed::starting(start);
            let mut now = start + Duration::seconds(90);
            now.wall += Duration::hours(hours);
            assert_eq!(clock.advance(now).as_secs(), 90);
            let end = StdDuration::from_secs(120);
            assert_eq!(clock.wall(end), now.wall + Duration::seconds(30));
            assert_eq!(clock.steady(end) - now.steady, Duration::seconds(30));
        }
    }

    #[test]
    fn a_moment_from_the_start_of_the_tick_does_not_turn_it_back() {
        let start = Now::simulated(START);
        let mut clock = Elapsed::starting(start);
        clock.advance(start + Duration::seconds(10));
        clock.advance(start + Duration::milliseconds(9_900));
        assert_eq!(clock.elapsed().as_secs(), 10);
    }
}
