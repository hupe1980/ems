//! The elapsed time `eebus` counts in, from the wall clock a driver is given.

use core::time::Duration as StdDuration;

use time::{Duration, OffsetDateTime};

/// How far back an instant may lie before the clock is taken to have been set.
///
/// The control loop stamps a command when its tick begins, so an instant a few
/// milliseconds older than the last one is ordinary.
const JITTER: Duration = Duration::seconds(1);

/// Elapsed time that never runs backwards.
///
/// The heartbeat check of `[LPC-911]` and with it the failsafe are timed by
/// this. A wall clock set back by an hour must not add an hour to them, so
/// counting goes on from where it was.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ElapsedClock {
    /// The wall-clock instant of zero, moved when the clock was set back.
    origin: OffsetDateTime,
    elapsed: StdDuration,
}

impl ElapsedClock {
    pub(crate) const fn starting(at: OffsetDateTime) -> Self {
        Self {
            origin: at,
            elapsed: StdDuration::ZERO,
        }
    }

    /// The time elapsed at `now`, never less than at the call before.
    pub(crate) fn advance(&mut self, now: OffsetDateTime) -> StdDuration {
        let last = self.wall(self.elapsed);
        if now >= last {
            self.elapsed = StdDuration::try_from(now - self.origin).unwrap_or(self.elapsed);
        } else if last - now > JITTER {
            self.origin -= last - now;
        }
        self.elapsed
    }

    /// The time elapsed at the last call.
    pub(crate) const fn elapsed(&self) -> StdDuration {
        self.elapsed
    }

    /// The wall-clock instant of an elapsed time, on the clock as it is set now.
    pub(crate) fn wall(&self, elapsed: StdDuration) -> OffsetDateTime {
        self.origin
            .saturating_add(Duration::try_from(elapsed).unwrap_or(Duration::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const START: OffsetDateTime = datetime!(2026-01-15 12:00:00 UTC);

    #[test]
    fn a_clock_set_back_goes_on_counting_from_where_it_was() {
        let mut clock = ElapsedClock::starting(START);
        assert_eq!(clock.advance(START + Duration::seconds(90)).as_secs(), 90);
        let set_back = START - Duration::hours(1);
        assert_eq!(clock.advance(set_back).as_secs(), 90);
        assert_eq!(clock.advance(set_back + Duration::seconds(5)).as_secs(), 95);
        assert_eq!(
            clock.wall(StdDuration::from_secs(120)),
            set_back + Duration::seconds(30)
        );
    }

    #[test]
    fn an_instant_from_the_start_of_the_tick_does_not_move_the_clock() {
        let mut clock = ElapsedClock::starting(START);
        clock.advance(START + Duration::seconds(10));
        for _ in 0..100 {
            clock.advance(START + Duration::milliseconds(9_900));
        }
        assert_eq!(clock.advance(START + Duration::seconds(11)).as_secs(), 11);
    }
}
