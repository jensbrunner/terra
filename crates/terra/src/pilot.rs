//! One continuous flight model from orbit to walking. Pure: input in, camera out.

use glam::{DQuat, DVec3};
use terra_world::{PLANET_RADIUS_M, cube};

use terra_render::{
    camera::Camera,
    probe::{Ground, Solid},
};

pub const EYE_M: f64 = 1.7;
/// What is no higher than this is stepped on, not walked around: fallen trunks, low stones.
pub const STEP_M: f64 = 0.55;
/// Highest distance from the ground, metres.
const CEILING_M: f64 = 40_000_000.0;
/// Between these distances from the ground, metres, lifting changes into circling the globe.
const CIRCLING_M: [f64; 2] = [1_000_000.0, 2_500_000.0];
/// Looking up this far while moving forward lifts off, radians.
const TAKE_OFF: f64 = 0.35;

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// Right, up, forward in `[-1, 1]`.
    pub thrust: DVec3,
    /// Up in `[-1, 1]` as well, but high over the globe, where forward already leads down to it, along
    /// the screen: the globe turns under the watcher.
    pub lift: f64,
    pub fast: bool,
    pub slow: bool,
    /// Accumulated look, radians: right, up.
    pub look: [f64; 2],
}

/// Half the width of a walker, metres.
const GIRTH_M: f64 = 0.35;

pub struct Pilot {
    pub position: DVec3,
    /// Horizontal unit heading, carried along the sphere.
    heading: DVec3,
    pitch: f64,
    velocity: DVec3,
    pub throttle: f64,
}

impl Pilot {
    pub fn new(direction: DVec3, altitude: f64, heading: f64, pitch: f64) -> Self {
        let up = direction.normalize();
        let (east, north) = cube::tangent(up);
        let (s, c) = heading.to_radians().sin_cos();
        Self {
            position: up * (PLANET_RADIUS_M + altitude),
            heading: north * c + east * s,
            pitch: pitch.to_radians(),
            velocity: DVec3::ZERO,
            throttle: 1.0,
        }
    }

    pub fn camera(&self) -> Camera {
        let up = self.position.normalize();
        let right = self.heading.cross(up);
        let tilt = DQuat::from_axis_angle(right, self.pitch);
        Camera {
            position: self.position,
            forward: tilt * self.heading,
            up: tilt * up,
            fov_y: 60_f32.to_radians(),
        }
    }

    pub fn clearance(&self, ground: Ground) -> f64 {
        self.position.length() - PLANET_RADIUS_M - ground.below(self.position.normalize())
    }

    /// Metres above the sea.
    pub fn altitude(&self) -> f64 {
        self.position.length() - PLANET_RADIUS_M
    }

    /// Never sink below this altitude.
    pub fn keep_above(&mut self, altitude: f64) {
        if self.altitude() < altitude {
            self.position = self.position.normalize() * (PLANET_RADIUS_M + altitude);
        }
    }

    /// Glide up toward an altitude while turning to look down at the whole globe.
    pub fn rise(&mut self, altitude: f64, dt: f64) {
        let share = 1.0 - (-2.2 * dt).exp();
        let from = self.altitude().max(200.0).ln();
        let next = (from + (altitude.ln() - from) * share).exp();
        self.position = self.position.normalize() * (PLANET_RADIUS_M + next.max(self.altitude()));
        self.pitch += (-89.0_f64.to_radians() - self.pitch) * share;
        self.velocity = DVec3::ZERO;
    }

    /// Cruise speed grows with height, so any altitude takes a similar time to cross.
    fn cruise(&self, clearance: f64) -> f64 {
        (4.0 + (clearance - EYE_M).max(0.0) * 0.8).min(6_000_000.0) * self.throttle
    }

    /// How far one circles the globe instead of rising from it: only from high up and looking down at it.
    fn circling(&self, clearance: f64) -> f64 {
        let [from, to] = CIRCLING_M;
        let high = ((clearance - from) / (to - from)).clamp(0.0, 1.0);
        high * ((-self.pitch.sin() - 0.4) / 0.3).clamp(0.0, 1.0)
    }

    pub fn update(&mut self, mut input: Input, ground: Ground, solids: &[Solid], dt: f64) {
        let up = self.position.normalize();
        self.heading = DQuat::from_axis_angle(up, -input.look[0]) * self.heading;
        let limit = 89.5_f64.to_radians();
        self.pitch = (self.pitch + input.look[1]).clamp(-limit, limit);

        let clearance = self.clearance(ground);
        let circling = self.circling(clearance);
        input.thrust.y = (input.thrust.y + input.lift * (1.0 - circling)).clamp(-1.0, 1.0);
        let camera = self.camera();
        let right = camera.forward.cross(camera.up);
        // Near the ground "forward" means along it, so looking down does not dig in.
        // Looking up and pushing forward takes off.
        let soaring = input.thrust.z > 0.0 && input.thrust.y == 0.0 && self.pitch > TAKE_OFF;
        let leaving = soaring || input.thrust.y > 0.0;
        let airborne = if soaring {
            1.0
        } else {
            ((clearance - 3.0) / 30.0).clamp(0.0, 1.0)
        };
        let forward = self.heading.lerp(camera.forward, airborne).normalize();
        let gear = if input.fast { 5.0 } else { 1.0 } * if input.slow { 0.2 } else { 1.0 };
        // The last metre brakes a descent instead of digging in.
        let sink = input
            .thrust
            .y
            .max(-((clearance - EYE_M) / 2.0).clamp(0.0, 1.0));
        let mut speed = self.cruise(clearance) * gear;
        if leaving {
            // However slow the cruise was set, leaving the ground takes a moment, not minutes.
            speed = speed.max(6.0);
        }
        let wish = (right * input.thrust.x
            + up * sink
            + forward * input.thrust.z
            + self.heading * (input.lift * circling))
            .clamp_length_max(1.0)
            * speed;
        // Quick to start, quicker to stop.
        let rate = if wish == DVec3::ZERO { 9.0 } else { 6.0 };
        self.velocity = self.velocity.lerp(wish, 1.0 - (-rate * dt).exp());
        // Moving straight ahead follows the curve of the planet.
        let radius = self.position.length();
        let climb = self.velocity.dot(up);
        let along = self.velocity - up * climb;
        let step = along * dt / radius;
        let mut direction =
            (up + step.normalize_or_zero() * step.length().min(1.0).tan()).normalize();
        // Slide around trunks and boulders. Twice, because leaving one may lead into the next.
        for solid in solids.iter().chain(solids) {
            if solid.height <= STEP_M {
                continue;
            }
            let feet = radius - EYE_M - solid.foot.length();
            if feet > solid.height || feet < -solid.height - 3.0 {
                continue;
            }
            let away = direction * solid.foot.length() - solid.foot;
            let away = away - direction * away.dot(direction);
            let gap = solid.radius + GIRTH_M - away.length();
            if gap > 0.0 {
                let out = away.normalize_or(-self.heading);
                direction = (direction + out * (gap / radius)).normalize();
                self.velocity -= out * self.velocity.dot(out).min(0.0);
            }
        }
        let floor = ground.below(direction);
        let floor = solids
            .iter()
            .filter(|s| s.height <= STEP_M)
            .map(|s| {
                let away = direction * s.foot.length() - s.foot;
                let near = 1.0 - ((away.length() - s.radius) / 0.5).clamp(0.0, 1.0);
                let top = s.foot.length() - PLANET_RADIUS_M + s.height;
                floor + (top - floor).max(0.0) * near * near * (3.0 - 2.0 * near)
            })
            .fold(floor, f64::max);
        let mut altitude = radius - PLANET_RADIUS_M + climb * dt;
        let height = altitude - floor;
        if height < EYE_M {
            // Step up quickly but not instantly.
            altitude = floor + EYE_M + (height - EYE_M).max(-1.0) * (-18.0 * dt).exp();
        } else if height < 3.2 && !leaving {
            // Within reach of the ground: settle and walk.
            altitude = floor + EYE_M + (height - EYE_M) * (-7.0 * dt).exp();
        }
        self.position = direction * (PLANET_RADIUS_M + altitude.min(CEILING_M));
        // What went along the ground still does, or circling the globe would lead away from it.
        self.velocity = DQuat::from_rotation_arc(up, direction) * self.velocity;
        self.heading = (self.heading - direction * self.heading.dot(direction)).normalize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAT: Ground = Ground {
        at: DVec3::X,
        height: 120.0,
        slope: DVec3::ZERO,
    };

    fn fly(pilot: &mut Pilot, thrust: DVec3, seconds: f64, hz: f64) {
        for _ in 0..(seconds * hz) as usize {
            let input = Input {
                thrust,
                ..Default::default()
            };
            pilot.update(input, FLAT, &[], 1.0 / hz);
        }
    }

    #[test]
    fn descends_from_orbit_and_walks_at_eye_height() {
        let mut pilot = Pilot::new(DVec3::X, 10_000_000.0, 0.0, -90.0);
        fly(&mut pilot, DVec3::NEG_Y, 40.0, 60.0);
        assert!((pilot.clearance(FLAT) - EYE_M).abs() < 0.01);
        let before = pilot.position;
        fly(&mut pilot, DVec3::Z, 2.0, 60.0);
        let walked = (pilot.position - before).length();
        assert!((6.0..9.0).contains(&walked), "walked {walked}");
        assert!((pilot.clearance(FLAT) - EYE_M).abs() < 0.01);
        fly(&mut pilot, DVec3::Y, 30.0, 60.0);
        assert!(pilot.clearance(FLAT) > 1_000_000.0);
    }

    #[test]
    fn lifting_turns_the_globe_from_orbit_and_rises_below() {
        let lift = |altitude: f64, pitch: f64, lift: f64| {
            let mut pilot = Pilot::new(DVec3::X, altitude, 0.0, pitch);
            for _ in 0..60 {
                let input = Input {
                    lift,
                    ..Default::default()
                };
                pilot.update(input, FLAT, &[], 1.0 / 60.0);
            }
            (pilot.position.normalize().z, pilot.altitude() / altitude)
        };
        for way in [1.0, -1.0] {
            // North is up on the screen.
            let (north, height) = lift(11_000_000.0, -89.0, way);
            assert!(north * way > 0.2 && (height - 1.0).abs() < 1e-6);
            let (north, height) = lift(100_000.0, -89.0, way);
            assert!(north.abs() < 1e-6 && (height - 1.0) * way > 0.2);
        }
        // Looking past the globe, forward does not lead to it.
        assert!(lift(11_000_000.0, 0.0, 1.0).1 > 1.2);
    }

    #[test]
    fn takes_off_by_looking_up_and_at_the_slowest_cruise() {
        for (pitch, throttle, thrust) in [
            (45.0, 1.0, DVec3::Z),
            (30.0, 0.05, DVec3::Z),
            (-60.0, 0.05, DVec3::Y),
            (-60.0, 1.0, DVec3::new(0.0, 1.0, 1.0)),
        ] {
            let mut pilot = Pilot::new(DVec3::X, 120.0 + EYE_M, 0.0, pitch);
            pilot.throttle = throttle;
            fly(&mut pilot, thrust, 5.0, 120.0);
            let up = pilot.clearance(FLAT);
            assert!(up > 8.0, "pitch {pitch}, throttle {throttle}: {up} m up");
        }
    }

    #[test]
    fn trunks_stop_a_walker_who_can_go_around_or_fly_over() {
        let east = DVec3::Y / PLANET_RADIUS_M;
        let trunk = |ahead: f64, side: f64| Solid {
            foot: (DVec3::X + east * ahead + DVec3::Z / PLANET_RADIUS_M * side).normalize()
                * (PLANET_RADIUS_M + 119.7),
            radius: 0.4,
            height: 10.0,
        };
        let walk = |altitude: f64, side: f64| {
            let mut pilot = Pilot::new(DVec3::X, altitude, 90.0, 0.0);
            let solid = trunk(5.0, side);
            let mut nearest = f64::INFINITY;
            for _ in 0..360 {
                let input = Input {
                    thrust: DVec3::Z,
                    ..Default::default()
                };
                pilot.update(input, FLAT, &[solid], 1.0 / 120.0);
                let gap = pilot.position - solid.foot;
                let up = solid.foot.normalize();
                nearest = nearest.min((gap - up * gap.dot(up)).length());
            }
            (nearest, pilot.position.normalize().y * PLANET_RADIUS_M)
        };
        let (nearest, went) = walk(120.0 + EYE_M, 0.0);
        assert!(nearest > 0.74 && went < 5.0, "{nearest} m, walked {went} m");
        let (nearest, went) = walk(120.0 + EYE_M, 0.3);
        assert!(nearest > 0.74 && went > 8.0, "{nearest} m, walked {went} m");
        let (nearest, _) = walk(150.0, 0.0);
        assert!(nearest < 0.3, "{nearest} m");
    }

    #[test]
    fn a_fallen_trunk_is_stepped_over() {
        let mut pilot = Pilot::new(DVec3::X, 120.0 + EYE_M, 0.0, 0.0);
        let log = Solid {
            foot: (DVec3::X + pilot.heading * (3.0 / PLANET_RADIUS_M)).normalize()
                * (PLANET_RADIUS_M + 120.0),
            radius: 0.3,
            height: 0.4,
        };
        let (start, mut highest) = (pilot.position, 0.0_f64);
        for _ in 0..360 {
            let input = Input {
                thrust: DVec3::Z,
                ..Default::default()
            };
            pilot.update(input, FLAT, &[log], 1.0 / 120.0);
            highest = highest.max(pilot.altitude() - 120.0 - EYE_M);
        }
        assert!((0.3..0.45).contains(&highest), "rose {highest} m");
        assert!((pilot.position - start).length() > 8.0);
        assert!(pilot.clearance(FLAT) < EYE_M + 0.05);
    }

    #[test]
    fn frame_rate_does_not_change_the_journey() {
        let distance = |hz| {
            let mut pilot = Pilot::new(DVec3::X, 5_000.0, 30.0, 0.0);
            fly(&mut pilot, DVec3::Z, 3.0, hz);
            (pilot.position.normalize() - DVec3::X).length() * PLANET_RADIUS_M
        };
        assert!((distance(30.0) / distance(120.0) - 1.0).abs() < 0.03);
    }
}
