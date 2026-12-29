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
    rate(hand) > 50_000.0 * YEAR
}

/// 1 up to the pace `from`, gone smoothly at `times` that.
fn fade(hand: f32, from: f64, times: f64) -> f64 {
    let t = ((rate(hand) / from).ln() / times.ln()).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// How far the sun still crosses the sky: 1 up to a few hours a second, 0 once days would flicker.
pub fn sun_moves(hand: f32) -> f64 {
    fade(hand, 3.0 * HOUR, 5.0)
}

/// The same for the swing of the seasons, which would flicker beyond a few months a second.
pub fn seasons_move(hand: f32) -> f64 {
    fade(hand, YEAR / 4.0, 6.0)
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
    fade(hand, 4_000.0 * YEAR, 8.0)
}

pub use terra_world::climate::{ICE_AGE, chill};

/// Seconds of wind and weather each second. However fast time runs they go no faster than the eye can
/// follow, which is faster from high up; and they never stop.
pub fn wind(hand: f32, altitude: f64) -> f64 {
    let far = ((altitude - 2.0e5) / 2.8e6).clamp(0.0, 1.0);
    rate(hand).min(1_200.0 + 4_200.0 * far)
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
    // "1 million years", but "1 day".
    let word = if number == "1" && unit != MILLION_YEARS {
        word.strip_suffix('s').unwrap_or(word)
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
    fn the_weather_keeps_pace_until_the_eye_could_not_follow() {
        assert_eq!(wind(0.0, 0.0), rate(0.0));
        assert_eq!(wind(1.0, 0.0), 1_200.0);
        assert_eq!(wind(1.0, 1.0e7), 5_400.0);
    }
}
