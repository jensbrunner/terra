//! How fast time runs: one slider from real time to drifting continents.

/// Seconds.
const HOUR: f64 = 3_600.0;
const DAY: f64 = 86_400.0;
pub const YEAR: f64 = 31_557_600.0;
const MILLION_YEARS: f64 = 1e6 * YEAR;

/// Places on the slider: how far along, seconds that pass each second, and what is written there.
pub const MARKS: [(f32, f64, &str); 9] = [
    (0.00, 1.0, "Real time"),
    (0.13, 60.0, "Minute"),
    (0.27, HOUR, "Hour"),
    (0.39, DAY, "Day"),
    (0.50, YEAR / 12.0, "Month"),
    (0.60, YEAR, "Year"),
    (0.72, 1_000.0 * YEAR, "1,000 years"),
    (0.86, MILLION_YEARS, "Million years"),
    (1.00, 20.0 * MILLION_YEARS, "20 million"),
];

/// Seconds that pass each second with the slider at `hand`, 0..1.
pub fn rate(hand: f32) -> f64 {
    let hand = hand.clamp(0.0, 1.0);
    let k = MARKS.partition_point(|m| m.0 <= hand).clamp(1, 8);
    let ((x0, r0, _), (x1, r1, _)) = (MARKS[k - 1], MARKS[k]);
    let t = f64::from((hand - x0) / (x1 - x0));
    (r0.ln() + (r1.ln() - r0.ln()) * t).exp()
}

/// Million years that pass each second.
pub fn deep(hand: f32) -> f64 {
    rate(hand) / MILLION_YEARS
}

/// Whether continents move visibly, so that the globe must be drawn anew all the time.
pub fn moves_land(hand: f32) -> bool {
    rate(hand) > 5_000.0 * YEAR
}

/// How far the sun still crosses the sky: 1 up to a few hours a second, 0 once days would flicker.
pub fn sun_moves(hand: f32) -> f64 {
    let t = ((rate(hand) / (3.0 * HOUR)).ln() / 5.0_f64.ln()).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// The same for the swing of the seasons, which would flicker beyond a few months a second.
pub fn seasons_move(hand: f32) -> f64 {
    let t = ((rate(hand) / (YEAR / 4.0)).ln() / 6.0_f64.ln()).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Snow and leaves follow the sun by this share of a year.
const LAG: f64 = 0.09;

/// How far along northern summer and northern autumn are, both -1..1, at a share of the year since
/// the northern spring equinox.
pub fn year(season: f64) -> [f64; 2] {
    let turn = (season - LAG) * std::f64::consts::TAU;
    [turn.sin(), -turn.cos()]
}

/// How far ice ages still come and go: 1 up to some thousand years a second, 0 once they would flicker.
pub fn ice_ages(hand: f32) -> f64 {
    let t = ((rate(hand) / (12_000.0 * YEAR)).ln() / 5.0_f64.ln()).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Years from one warm spell to the next.
pub const ICE_AGE: f64 = 100_000.0;

/// Degrees colder than a mild age, by the share of an ice age gone by. Ice takes its time to grow,
/// wavers on the way, and melts quickly.
pub fn chill(share: f64) -> f64 {
    let turn = share.rem_euclid(1.0) * std::f64::consts::TAU;
    let grow = ((share.rem_euclid(1.0) - 0.08) / 0.74).clamp(0.0, 1.0);
    let melt = ((share.rem_euclid(1.0) - 0.86) / 0.12).clamp(0.0, 1.0);
    let waver = 1.0 - 0.16 * (1.0 - (4.0 * turn).cos());
    9.0 * grow.powf(0.8) * waver * (1.0 - melt * melt * (3.0 - 2.0 * melt))
}

/// Seconds of wind each second. More would only smear the clouds.
pub fn wind(hand: f32) -> f64 {
    rate(hand).min(1_200.0) * sun_moves(hand)
}

/// The pace in words.
pub fn name(hand: f32) -> String {
    let rate = rate(hand);
    if rate < 1.05 {
        return String::from("Real time");
    }
    let units = [
        (MILLION_YEARS, "million years"),
        (YEAR, "years"),
        (YEAR / 12.0, "months"),
        (DAY, "days"),
        (HOUR, "hours"),
        (60.0, "minutes"),
        (1.0, "seconds"),
    ];
    let (unit, word) = units
        .into_iter()
        .find(|(unit, _)| rate >= unit * 0.95)
        .unwrap_or((1.0, "seconds"));
    let count = rate / unit;
    let number = if count >= 1_000.0 {
        // Two leading digits; more would only flicker while the hand is dragged.
        let round = 10_f64.powf(count.log10().floor() - 1.0);
        let whole = ((count / round).round() * round) as u64;
        format!("{},{:03}", whole / 1000, whole % 1000)
    } else if count >= 9.5 {
        format!("{count:.0}")
    } else {
        let short = format!("{count:.1}");
        short.strip_suffix(".0").map_or(short.clone(), String::from)
    };
    let word = if number == "1" {
        word.strip_suffix('s').unwrap_or(word)
    } else {
        word
    };
    let word = if number == "1" && unit == MILLION_YEARS {
        "million years"
    } else {
        word
    };
    format!("{number} {word} a second")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider_rises_without_a_break_and_meets_its_marks() {
        let mut last = 0.0;
        for k in 0..=1000 {
            let r = rate(k as f32 / 1000.0);
            assert!(r > last);
            last = r;
        }
        for (at, r, _) in MARKS {
            assert!((rate(at) / r - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn paces_have_plain_names() {
        let words = MARKS.map(|m| name(m.0));
        assert_eq!(words[0], "Real time");
        assert_eq!(words[1], "1 minute a second");
        assert_eq!(words[3], "1 day a second");
        assert_eq!(words[6], "1,000 years a second");
        assert_eq!(words[7], "1 million years a second");
        assert_eq!(words[8], "20 million years a second");
    }

    #[test]
    fn the_light_is_steady_once_days_would_flicker() {
        assert_eq!(sun_moves(0.0), 1.0);
        assert_eq!(sun_moves(0.40), 0.0);
        assert!(!moves_land(0.72) && moves_land(0.86));
        assert_eq!(seasons_move(0.86), 0.0);
        assert_eq!(ice_ages(0.72), 1.0);
        assert_eq!(ice_ages(0.86), 0.0);
    }

    #[test]
    fn an_ice_age_begins_and_ends_mild() {
        assert!(chill(0.0) < 0.01 && chill(0.9999) < 0.01);
        let coldest = (0..1000)
            .map(|i| chill(f64::from(i) / 1000.0))
            .fold(0.0, f64::max);
        assert!((7.0..=9.0).contains(&coldest), "{coldest}");
        // It never jumps, or snow would flash over half a continent.
        for i in 0..1000 {
            let (a, b) = (
                chill(f64::from(i) / 1000.0),
                chill(f64::from(i + 1) / 1000.0),
            );
            assert!((a - b).abs() < 0.3, "{i}: {a} {b}");
        }
    }
}
