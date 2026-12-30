//! The one place `hemsd` reads the clocks for its drivers.
//!
//! `cargo xtask check-clock` keeps it that way: a [`Now`] made from the calendar
//! clock alone would let a corrected clock end a failsafe.

use std::sync::LazyLock;
use std::time::Instant;

use ems_drv::{Now, Steady};

static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The present moment.
pub fn now() -> Now {
    let started = *STARTED;
    Now {
        wall: time::OffsetDateTime::now_utc(),
        steady: Steady::after(started.elapsed()),
    }
}
