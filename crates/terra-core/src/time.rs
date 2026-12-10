//! Fixed 365-day calendar with millisecond precision.
//!
//! [`PlanetTime`] stores whole years plus a millisecond offset inside the year.
//! A year is exactly [`MILLIS_PER_YEAR`] (365 × 24 h); there are no leap years,
//! leap seconds or time zones. Values order chronologically because the offset
//! is kept canonical (`< MILLIS_PER_YEAR`); construct through
//! [`PlanetTime::new`] or [`PlanetTime::at_year`] to preserve that invariant.
//!
//! [`PlanetTime::checked_add_millis`] uses `u128` arithmetic and returns `None`
//! on calendar overflow or when the year count would not fit `u64`. The
//! simulation never advances time backwards.
//!
//! Handbook: `docs/03-simulation-core.md` §1 and `docs/07-data-formats.md` §6.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Milliseconds in one fixed 365-day year (`365 × 86_400_000`).
pub const MILLIS_PER_YEAR: u64 = 31_536_000_000;
const MILLIS_PER_DAY: u64 = 86_400_000;

/// Elapsed time since the world was generated, in a fixed 365-day calendar.
///
/// The representation is canonical (`millis_of_year < MILLIS_PER_YEAR`), so the
/// derived ordering is chronological and equality is exact. Checkpoints
/// re-validate these bounds on load.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PlanetTime {
    years: u64,
    millis_of_year: u64,
}

impl PlanetTime {
    /// Construct a time, or `None` if `millis_of_year >= MILLIS_PER_YEAR`.
    ///
    /// # Examples
    ///
    /// ```
    /// use terra_core::time::{MILLIS_PER_YEAR, PlanetTime};
    ///
    /// let time = PlanetTime::new(4_000_000, 1_000).unwrap();
    /// assert_eq!(time.years(), 4_000_000);
    /// assert!(PlanetTime::new(0, MILLIS_PER_YEAR).is_none());
    /// ```
    pub const fn new(years: u64, millis_of_year: u64) -> Option<Self> {
        if millis_of_year >= MILLIS_PER_YEAR {
            return None;
        }
        Some(Self {
            years,
            millis_of_year,
        })
    }

    /// Construct a time at the start of `years`.
    pub const fn at_year(years: u64) -> Self {
        Self {
            years,
            millis_of_year: 0,
        }
    }

    /// Whole elapsed years.
    pub const fn years(self) -> u64 {
        self.years
    }

    /// Milliseconds elapsed since the start of the current year.
    pub const fn millis_of_year(self) -> u64 {
        self.millis_of_year
    }

    /// Total elapsed milliseconds as `u128`, avoiding intermediate overflow.
    pub const fn elapsed_millis(self) -> u128 {
        self.years as u128 * MILLIS_PER_YEAR as u128 + self.millis_of_year as u128
    }

    /// Add an elapsed-millisecond duration, or `None` on overflow.
    ///
    /// Overflow covers both `u128` arithmetic and a resulting year count that
    /// does not fit `u64`.
    pub fn checked_add_millis(self, millis: u128) -> Option<Self> {
        let total = self.elapsed_millis().checked_add(millis)?;
        let years = (total / u128::from(MILLIS_PER_YEAR)).try_into().ok()?;
        Self::new(years, (total % u128::from(MILLIS_PER_YEAR)) as u64)
    }
}

/// Display as `Year N · Day D HH:MM:SS.mmm`; days are 1-based, with no leap years.
impl fmt::Display for PlanetTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let day = self.millis_of_year / MILLIS_PER_DAY + 1;
        let seconds = self.millis_of_year % MILLIS_PER_DAY / 1_000;
        write!(
            f,
            "Year {} · Day {day} {:02}:{:02}:{:02}.{:03}",
            self.years,
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60,
            self.millis_of_year % 1_000
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_remainder_and_overflow() {
        let date = PlanetTime::new(4_500_000_000, MILLIS_PER_YEAR - 1).unwrap();
        assert_eq!(
            date.checked_add_millis(3),
            PlanetTime::new(4_500_000_001, 2)
        );
        assert!(PlanetTime::new(0, MILLIS_PER_YEAR).is_none());
        assert!(
            PlanetTime::at_year(u64::MAX)
                .checked_add_millis(MILLIS_PER_YEAR.into())
                .is_none()
        );
        assert!(date.checked_add_millis(u128::MAX).is_none());
    }
}
