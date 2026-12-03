use serde::{Deserialize, Serialize};
use std::fmt;

pub const MILLIS_PER_YEAR: u64 = 31_536_000_000;
const MILLIS_PER_DAY: u64 = 86_400_000;

/// Elapsed time since the world was generated, in a fixed 365-day calendar.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PlanetTime {
    years: u64,
    millis_of_year: u64,
}

impl PlanetTime {
    pub const fn new(years: u64, millis_of_year: u64) -> Option<Self> {
        if millis_of_year >= MILLIS_PER_YEAR {
            return None;
        }
        Some(Self {
            years,
            millis_of_year,
        })
    }

    pub const fn at_year(years: u64) -> Self {
        Self {
            years,
            millis_of_year: 0,
        }
    }

    pub const fn years(self) -> u64 {
        self.years
    }

    pub const fn millis_of_year(self) -> u64 {
        self.millis_of_year
    }

    pub const fn elapsed_millis(self) -> u128 {
        self.years as u128 * MILLIS_PER_YEAR as u128 + self.millis_of_year as u128
    }

    pub fn checked_add_millis(self, millis: u128) -> Option<Self> {
        let total = self.elapsed_millis().checked_add(millis)?;
        let years = (total / u128::from(MILLIS_PER_YEAR)).try_into().ok()?;
        Self::new(years, (total % u128::from(MILLIS_PER_YEAR)) as u64)
    }
}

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
