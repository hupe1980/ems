//! The German electricity day, in one place.
//!
//! A § 14a evidence day, a Modul 3 window and a daily energy figure all start at
//! 00:00 Europe/Berlin, so a summer day begins at 22:00 UTC and the days the
//! clocks change last 23 and 25 hours. `metering` owns that arithmetic
//! ([`DayBoundary::Strom`]); this module is the workspace's one door to it, so
//! the rest of hems asks for a day rather than handling the calendar's
//! supported-year range at every call site.

use metering::DayBoundary;
use metering::jiff;
use time::{Date, Month, OffsetDateTime, UtcOffset};

/// The first year `metering`'s calendar covers, as a `time` year.
#[allow(clippy::cast_lossless)] // `i32::from` is not `const`.
pub const FIRST_YEAR: i32 = metering::time::calendar::FIRST_YEAR as i32;
/// The last year `metering`'s calendar covers, as a `time` year.
#[allow(clippy::cast_lossless)]
pub const LAST_YEAR: i32 = metering::time::calendar::LAST_YEAR as i32;
pub use metering::time::holiday::Bundesland;

const IN_RANGE: &str =
    "metering's calendar covers 1900–9998, which every date hems handles is inside";

// `metering` speaks `jiff`; hems speaks `time`. These four are the only
// conversions, so an instant or a date crosses between the two exactly once.

/// The same instant as a `jiff` timestamp.
#[must_use]
pub fn to_jiff(instant: OffsetDateTime) -> jiff::Timestamp {
    jiff::Timestamp::from_nanosecond(instant.unix_timestamp_nanos()).expect(IN_RANGE)
}

/// The same instant as a `time` value in UTC.
#[must_use]
pub fn from_jiff(instant: jiff::Timestamp) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(instant.as_nanosecond()).expect(IN_RANGE)
}

/// The same calendar date as a `jiff` civil date.
#[must_use]
pub fn to_civil(date: Date) -> jiff::civil::Date {
    jiff::civil::Date::new(
        i16::try_from(date.year()).expect(IN_RANGE),
        i8::try_from(u8::from(date.month())).expect(IN_RANGE),
        i8::try_from(date.day()).expect(IN_RANGE),
    )
    .expect(IN_RANGE)
}

/// The same calendar date as a `time` date.
#[must_use]
pub fn from_civil(date: jiff::civil::Date) -> Date {
    let month = Month::try_from(u8::try_from(date.month()).expect(IN_RANGE)).expect(IN_RANGE);
    Date::from_calendar_date(
        i32::from(date.year()),
        month,
        u8::try_from(date.day()).expect(IN_RANGE),
    )
    .expect(IN_RANGE)
}

/// `instant` at the Europe/Berlin offset in force then: the wall clock a
/// regulation speaks in.
#[must_use]
pub fn to_berlin(instant: OffsetDateTime) -> OffsetDateTime {
    let zoned = metering::time::calendar::to_berlin(to_jiff(instant));
    let offset = UtcOffset::from_whole_seconds(zoned.offset().seconds()).expect(IN_RANGE);
    instant.to_offset(offset)
}

/// The Berlin calendar day `instant` belongs to — not `instant.date()`, which
/// is the UTC day.
#[must_use]
pub fn local_day(instant: OffsetDateTime) -> Date {
    from_civil(DayBoundary::Strom.day_of(to_jiff(instant)).expect(IN_RANGE))
}

/// The UTC instant the Berlin day `date` starts at.
#[must_use]
pub fn day_start_utc(date: Date) -> OffsetDateTime {
    from_jiff(
        DayBoundary::Strom
            .day(to_civil(date))
            .expect(IN_RANGE)
            .start(),
    )
}

/// The UTC instant the Berlin day `date` ends at (exclusive): the next day's
/// start, 23, 24 or 25 hours later.
#[must_use]
pub fn day_end_utc(date: Date) -> OffsetDateTime {
    from_jiff(
        DayBoundary::Strom
            .day(to_civil(date))
            .expect(IN_RANGE)
            .end(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    #[test]
    fn a_summer_day_starts_at_22_utc_and_the_change_days_are_23_and_25_hours() {
        assert_eq!(
            day_start_utc(date!(2026 - 07 - 15)),
            datetime!(2026-07-14 22:00 UTC)
        );
        assert_eq!(
            local_day(datetime!(2026-07-14 22:30 UTC)),
            date!(2026 - 07 - 15)
        );
        let spring = date!(2026 - 03 - 29);
        assert_eq!(
            (day_end_utc(spring) - day_start_utc(spring)).whole_hours(),
            23
        );
        assert_eq!(
            to_berlin(datetime!(2026-07-14 22:30 UTC)),
            datetime!(2026-07-15 00:30 +02:00)
        );
        let instant = datetime!(2026-01-15 07:08:09.123456789 UTC);
        assert_eq!(from_jiff(to_jiff(instant)), instant);
        assert_eq!(from_civil(to_civil(spring)), spring);
        let autumn = date!(2026 - 10 - 25);
        assert_eq!(
            (day_end_utc(autumn) - day_start_utc(autumn)).whole_hours(),
            25
        );
    }
}
