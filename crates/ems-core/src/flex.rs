//! Power across the seam to [`flexibility`] (feature `flexibility`).
//!
//! Both crates use one sign: positive is consumption, negative is feed-in, as
//! UFTP 3.1 § 4.2.1 and S2 state it. They differ in representation, on purpose:
//! [`Power`] is `f64` watts because the control path solves in floats and works
//! with open bounds (±∞); [`flexibility::Power`] is whole watts because what it
//! computes becomes money. So the way in is exact, and the way out names its
//! rounding.
//!
//! ```
//! use ems_core::prelude::Power;
//! use flexibility::Rounding;
//!
//! let feed_in = Power::from_kw(-3.2);
//! assert_eq!(flexibility::Power::try_from(feed_in)?, flexibility::Power::from_watts(-3_200));
//! assert_eq!(Power::new(4_123.5).whole_watts(Rounding::TowardZero)?.watts(), 4_123);
//! assert!(flexibility::Power::try_from(Power::new(4_123.5)).is_err());
//! assert_eq!(Power::from(flexibility::kw!(4.2)), Power::from_kw(4.2));
//! # Ok::<(), ems_core::error::UnitError>(())
//! ```

use flexibility::Rounding;

use crate::error::UnitError;
use crate::units::Power;

/// 2^53 W: every whole number up to it is exact in an `f64`, and nothing on a
/// house connection comes near it.
const MAX_EXACT_WATTS: f64 = 9_007_199_254_740_992.0;

impl Power {
    /// The power in whole watts, rounded as `rounding` says.
    ///
    /// [`Rounding::Exact`] refuses a fraction of a watt;
    /// [`Rounding::TowardZero`] never overstates a magnitude, the strict side
    /// for a cap.
    ///
    /// # Errors
    /// [`UnitError::NotWholeWatts`] for a value that is not finite, beyond
    /// ±2^53 W, or not whole under [`Rounding::Exact`].
    pub fn whole_watts(self, rounding: Rounding) -> Result<flexibility::Power, UnitError> {
        let w = self.get();
        let rounded = match rounding {
            Rounding::Exact => w,
            Rounding::HalfAwayFromZero => w.round(),
            Rounding::TowardZero => w.trunc(),
            _ => return Err(UnitError::NotWholeWatts(w)),
        };
        if rounded.fract() != 0.0 || rounded.abs() > MAX_EXACT_WATTS || !rounded.is_finite() {
            return Err(UnitError::NotWholeWatts(w));
        }
        Ok(flexibility::Power::from_watts(rounded as i64))
    }
}

impl TryFrom<Power> for flexibility::Power {
    type Error = UnitError;

    /// Exact: a fraction of a watt is refused, never rounded.
    fn try_from(power: Power) -> Result<Self, Self::Error> {
        power.whole_watts(Rounding::Exact)
    }
}

impl From<flexibility::Power> for Power {
    /// Exact up to ±2^53 W, far beyond any connection.
    fn from(power: flexibility::Power) -> Self {
        Power::new(power.watts() as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_survives_both_ways() {
        for kw in [-11.0, -0.001, 0.0, 4.2, 22.0] {
            let ours = Power::from_kw(kw);
            let theirs = flexibility::Power::try_from(ours).unwrap();
            assert_eq!(theirs.watts() < 0, kw < 0.0);
            assert_eq!(Power::from(theirs), ours);
        }
    }

    #[test]
    fn a_fraction_rounds_only_as_named() {
        let p = Power::new(-1_500.5);
        assert_eq!(
            p.whole_watts(Rounding::HalfAwayFromZero).unwrap().watts(),
            -1_501
        );
        assert_eq!(p.whole_watts(Rounding::TowardZero).unwrap().watts(), -1_500);
        assert_eq!(
            p.whole_watts(Rounding::Exact),
            Err(UnitError::NotWholeWatts(-1_500.5))
        );
    }

    #[test]
    fn an_open_bound_or_a_nan_is_no_power() {
        for w in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e17] {
            assert!(
                Power::new_const(w)
                    .whole_watts(Rounding::TowardZero)
                    .is_err()
            );
        }
    }
}
