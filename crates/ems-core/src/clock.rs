//! A moment on two clocks: one to show, one to count with.

use core::ops::{Add, Sub};

use time::{Duration, OffsetDateTime};

/// How far the two clocks may part between two moments before the calendar
/// clock counts as set. Less is the operating system easing it into place.
const JUMP: Duration = Duration::SECOND;

/// A moment, on both clocks a gateway needs.
///
/// A gateway without a battery clock starts with the wrong time and corrects it
/// by hours once it reaches the network. A failsafe that has to last two hours
/// must not end because of that, so everything counted uses [`Now::steady`], and
/// only what is shown or recorded uses [`Now::wall`].
///
/// ```
/// # use ems_core::clock::{Now, Steady};
/// # use time::OffsetDateTime;
/// // Once, when the program starts:
/// let started = std::time::Instant::now();
/// // …and for every call:
/// let now = || Now {
///     wall: OffsetDateTime::now_utc(),
///     steady: Steady::after(started.elapsed()),
/// };
/// # let _ = now();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    /// Calendar time, for stamps. It jumps when the clock is set.
    pub wall: OffsetDateTime,
    /// Time that only passes, for deadlines and ages.
    pub steady: Steady,
}

/// A point on a clock that only runs forward, counted from a start the caller
/// picks and keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Steady(Duration);

impl Steady {
    /// The point this long after the caller's start.
    #[must_use]
    pub fn after(start: core::time::Duration) -> Self {
        Self(Duration::try_from(start).unwrap_or(Duration::MAX))
    }

    /// How long until `later`, zero where it has passed.
    #[must_use]
    pub fn until(self, later: Self) -> core::time::Duration {
        core::time::Duration::try_from(later - self).unwrap_or_default()
    }
}

impl Add<Duration> for Steady {
    type Output = Self;

    fn add(self, by: Duration) -> Self {
        Self(self.0.saturating_add(by))
    }
}

impl Sub for Steady {
    type Output = Duration;

    fn sub(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

impl Now {
    /// A moment in simulated time, where nobody sets the clock.
    ///
    /// Never for a real device: its steady time would jump with the calendar.
    #[must_use]
    pub const fn simulated(wall: OffsetDateTime) -> Self {
        let since_1970 = Duration::nanoseconds(wall.nanosecond() as i64)
            .saturating_add(Duration::seconds(wall.unix_timestamp()));
        Self {
            wall,
            steady: Steady(since_1970),
        }
    }

    /// The moment `point` is reached if nobody sets the clock.
    #[must_use]
    pub fn at(self, point: Steady) -> Self {
        self + (point - self.steady)
    }

    /// How far the calendar clock was set since `earlier`: positive where it was
    /// set forward, zero where it was not set.
    #[must_use]
    pub fn jump_since(self, earlier: Self) -> Duration {
        let jump = (self.wall - earlier.wall).saturating_sub(self.steady - earlier.steady);
        if jump.abs() > JUMP {
            jump
        } else {
            Duration::ZERO
        }
    }

    /// When `earlier` was, on the calendar clock as it is set now.
    #[must_use]
    pub fn recall(self, earlier: Self) -> OffsetDateTime {
        earlier.wall.saturating_add(self.jump_since(earlier))
    }
}

impl Add<Duration> for Now {
    type Output = Self;

    /// The moment `by` later, with the clock left alone.
    fn add(self, by: Duration) -> Self {
        Self {
            wall: self.wall.saturating_add(by),
            steady: self.steady + by,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: OffsetDateTime = time::macros::datetime!(2026-01-15 12:00:00 UTC);

    #[test]
    fn an_earlier_moment_moves_with_a_clock_that_was_set() {
        let earlier = Now::simulated(START);
        for hours in [-3, 3] {
            let mut now = earlier + Duration::MINUTE;
            now.wall += Duration::hours(hours);
            assert_eq!(now.jump_since(earlier), Duration::hours(hours));
            assert_eq!(now.wall - now.recall(earlier), Duration::MINUTE);
        }
    }

    #[test]
    fn a_clock_eased_into_place_was_not_set() {
        let earlier = Now::simulated(START);
        let mut now = earlier + Duration::MINUTE;
        now.wall += Duration::milliseconds(800);
        assert_eq!(now.jump_since(earlier), Duration::ZERO);
        assert_eq!(now.recall(earlier), START);
    }

    #[test]
    fn a_deadline_that_has_passed_is_no_wait() {
        let now = Now::simulated(START).steady;
        assert!(now.until(now + Duration::seconds(-5)).is_zero());
        assert_eq!(now.until(now + Duration::seconds(5)).as_secs(), 5);
    }
}
