//! What time it is: the slider turned into hours, season, ice age and million years.

use glam::{DQuat, DVec3};

use crate::pace;

/// How far north the sun stands over the equator when no season is under way, degrees.
const MILD: f64 = 12.0;

pub struct Clock {
    /// Time of day at the prime meridian.
    pub hours: f64,
    /// Million years since the planet was first seen.
    pub now: f64,
    /// Share of the year gone by, and where that has brought the sun, degrees north.
    season: f64,
    tilt: f64,
    /// What the year does to snow and leaves, see `Show::year`.
    year: [f64; 2],
    /// Share of an ice age gone by, and the degrees it takes away.
    ice_age: f64,
    pub chill: f64,
    /// Years the last step took, as far as ice ages still come and go.
    pub aged: f64,
    /// Seconds the wind has blown.
    pub wind: f64,
    /// How far the sky has turned while time rushed, radians.
    pub swirl: f64,
}

impl Clock {
    pub fn new(hours: f64) -> Self {
        Self {
            hours,
            now: 0.0,
            season: (MILD / 23.4).asin() / std::f64::consts::TAU,
            tilt: MILD,
            year: [0.0; 2],
            ice_age: 0.0,
            chill: 0.0,
            aged: 0.0,
            wind: 0.0,
            swirl: 0.0,
        }
    }

    /// Direction of the sun.
    pub fn sun(&self) -> DVec3 {
        let tilt = self.tilt.to_radians();
        let base = DVec3::new(tilt.cos(), 0.0, tilt.sin());
        DQuat::from_rotation_z(-(self.hours - 12.0) / 24.0 * std::f64::consts::TAU) * base
    }

    /// Northern summer and autumn, and the cold of an ice age, as the picture takes them.
    pub fn year(&self) -> [f32; 3] {
        [self.year[0], self.year[1], self.chill].map(|v| v as f32)
    }

    /// Move the sun and the clouds as fast as time runs, but never so fast that they flicker.
    /// `up` is where the watcher is, and `altitude` how high, metres.
    pub fn pass(&mut self, hand: f32, up: DVec3, altitude: f64, dt: f64) {
        let rate = pace::rate(hand);
        self.wind += pace::wind(hand, altitude) * dt;
        if pace::moves_land(hand) {
            // One storm for a hundred million years would look frozen.
            self.swirl = (self.swirl + dt * 0.05).rem_euclid(std::f64::consts::TAU);
        }
        let days = pace::sun_moves(hand);
        self.hours += rate * days * dt / 3600.0;
        let zone = up.y.atan2(up.x) / std::f64::consts::TAU * 24.0;
        // Once days would flicker it stays a clear morning wherever one looks.
        let off = (9.5 - self.hours - zone + 12.0).rem_euclid(24.0) - 12.0;
        self.hours += off * (1.0 - days) * (1.0 - (-1.5 * dt).exp());
        let seasons = pace::seasons_move(hand);
        self.season = (self.season + rate * seasons * dt / pace::YEAR).rem_euclid(1.0);
        let tilt = 23.4 * (self.season * std::f64::consts::TAU).sin();
        let goal = MILD + (tilt - MILD) * seasons;
        let soon = 1.0 - (-6.0 * dt).exp();
        self.tilt += (goal - self.tilt) * soon;
        for (now, goal) in self.year.iter_mut().zip(pace::year(self.season)) {
            *now += (goal * seasons - *now) * soon;
        }
        let ages = pace::ice_ages(hand);
        self.aged = rate * ages * dt / pace::YEAR;
        self.ice_age =
            (self.ice_age + rate * ages * dt / pace::YEAR / pace::ICE_AGE).rem_euclid(1.0);
        let soon = 1.0 - (-2.0 * dt).exp();
        self.chill += (pace::chill(self.ice_age) * ages - self.chill) * soon;
    }

    /// Let continents drift, but not past `latest`, the newest moment there is.
    pub fn drift(&mut self, hand: f32, latest: f64, dt: f64) {
        let next = self.now + pace::deep(hand) * dt;
        self.now = next.min(latest).max(self.now);
    }

    /// Go on with the ice age where a land left it; a new one is mild.
    pub fn take_up(&mut self, years: f64, hand: f32) {
        self.ice_age = (years / pace::ICE_AGE).rem_euclid(1.0);
        self.chill = pace::chill(self.ice_age) * pace::ice_ages(hand);
        // Its weather belongs to this land.
        self.swirl = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: DVec3 = DVec3::X;

    #[test]
    fn once_days_would_flicker_it_stays_a_morning() {
        let mut clock = Clock::new(0.0);
        for _ in 0..600 {
            clock.pass(1.0, UP, 0.0, 1.0 / 60.0);
        }
        assert!((clock.hours.rem_euclid(24.0) - 9.5).abs() < 0.01);
        assert_eq!(clock.aged, 0.0);
    }

    #[test]
    fn an_hour_a_second_turns_the_sun() {
        let mut clock = Clock::new(6.0);
        let sun = clock.sun();
        clock.pass(0.27, UP, 0.0, 1.0);
        assert!((clock.hours - 7.0).abs() < 0.05, "{}", clock.hours);
        assert!(sun.angle_between(clock.sun()) > 0.2);
    }

    #[test]
    fn an_ice_age_goes_on_where_the_land_left_it() {
        let mut clock = Clock::new(0.0);
        clock.take_up(pace::ICE_AGE * 3.5, 0.72);
        assert_eq!(clock.chill, pace::chill(0.5));
        clock.pass(0.72, UP, 0.0, 1.0);
        assert!((clock.aged - 1000.0).abs() < 1.0);
    }

    #[test]
    fn continents_wait_for_the_planet() {
        let mut clock = Clock::new(0.0);
        clock.drift(1.0, 30.0, 1.0);
        assert!((clock.now - 20.0).abs() < 1e-6);
        clock.drift(1.0, 30.0, 1.0);
        assert_eq!(clock.now, 30.0);
        clock.drift(1.0, 10.0, 1.0);
        assert_eq!(clock.now, 30.0, "never backwards");
    }
}
