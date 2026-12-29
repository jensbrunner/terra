//! What the listener stands among: turns the world around the camera into a `sound::Scene`.

use glam::{DVec3, Vec4};
use terra_core::{PLANET_RADIUS_M, planet::molten};

use crate::{
    bake::Bake,
    camera::Camera,
    render::SPOTS,
    sound::{Scene, Tread},
};

/// How far away water is listened for, metres.
const REACH_M: f64 = 600.0;
/// Seconds a sounding is believed.
const MEMORY: f64 = 3.0;

/// Ground height and water depth found at a place near the camera.
#[derive(Clone, Copy, Debug)]
pub struct Sounding {
    pub at: DVec3,
    pub height: f64,
    pub water: f64,
}

pub struct Around<'a> {
    pub camera: &'a Camera,
    pub clearance: f64,
    /// Towards the sun.
    pub sun: DVec3,
    /// Million years since the planet formed.
    pub now: f32,
    /// The carved world, when there is one to stand on.
    pub land: Option<&'a Bake>,
    pub volume: f32,
}

#[derive(Default)]
pub struct Ear {
    clock: f64,
    asked: u32,
    heard: Vec<(f64, Sounding)>,
    last: Option<DVec3>,
    speed: f64,
    walked: f64,
    steps: u32,
}

impl Ear {
    /// Places to sound next, spread evenly over time and denser close by.
    pub fn spots(&mut self, camera: DVec3) -> [DVec3; SPOTS] {
        let up = camera.normalize();
        let (east, north) = terra_core::cube::tangent(up);
        std::array::from_fn(|_| {
            self.asked = (self.asked + 1) % 100_000;
            let i = f64::from(self.asked);
            let (s, c) = (i * 2.399_963).sin_cos();
            let r = REACH_M * (i * 0.754_877_666).fract();
            (up + (east * c + north * s) * (r / PLANET_RADIUS_M)).normalize()
        })
    }

    pub fn hear(&mut self, found: impl IntoIterator<Item = Sounding>) {
        let clock = self.clock;
        self.heard.extend(found.into_iter().map(|s| (clock, s)));
    }

    pub fn listen(&mut self, a: &Around, dt: f64) -> Scene {
        self.clock += dt;
        let clock = self.clock;
        self.heard.retain(|(when, _)| clock - when < MEMORY);
        let eye = a.camera.position;
        let up = eye.normalize();
        let right = a.camera.forward.cross(a.camera.up);
        let moved = self
            .last
            .replace(eye)
            .map_or(0.0, |last| (eye - last).length());
        // A jump across the planet is not a gust.
        let speed = if dt > 0.0 && moved < 20_000.0 {
            moved / dt
        } else {
            0.0
        };
        self.speed += (speed - self.speed) * (1.0 - (-6.0 * dt).exp());

        let mut scene = Scene {
            volume: a.volume,
            steps: self.steps,
            rumble: molten(a.now) * 0.8,
            ..Default::default()
        };
        let Some(bake) = a.land else {
            return scene;
        };
        let (face, uv) = terra_core::cube::locate(up);
        let i = bake.index(face, uv);
        let [temperature, rain, _, relief] = bake.climate[i];
        let [trees, grass, ice, _] = Vec4::from(bake.ground[i]).to_array();
        let low = (-a.clearance / 70.0).exp() as f32;

        // The nearest water of each kind, and its side.
        let nearest = |test: &dyn Fn(&Sounding) -> bool| {
            self.heard
                .iter()
                .filter(|(_, s)| test(s))
                .map(|(_, s)| {
                    let way = s.at * eye.length() - eye;
                    (way.length(), way)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let side = |way: DVec3| (way.dot(right) / way.length().max(8.0)) as f32;
        let carry = |distance: f64, reach: f64| {
            let d = distance.hypot(a.clearance);
            (1.0 / (1.0 + (d / reach).powi(2)).sqrt() * (1.0 - d / (2.0 * REACH_M)).max(0.0)) as f32
        };
        let sea = |s: &Sounding| s.height <= 0.0;
        if let Some((distance, way)) = nearest(&sea) {
            let share =
                self.heard.iter().filter(|(_, s)| sea(s)).count() as f32 / self.heard.len() as f32;
            // Waves break on a shore; the open sea only washes and slaps.
            let shore = 1.0 - 0.72 * ((share - 0.90) / 0.09).clamp(0.0, 1.0);
            scene.surf = carry(distance, 70.0) * shore;
            scene.surf_side = if distance < 6.0 { 0.0 } else { side(way) };
        }
        if let Some((distance, way)) = nearest(&|s| s.height > 0.0 && s.water > 0.05) {
            // Flat country is quiet even beside a river.
            scene.river = carry(distance, 16.0) * (0.45 + 0.55 * relief.min(1.0));
            scene.river_side = if distance < 4.0 { 0.0 } else { side(way) };
        }

        let altitude = (eye.length() - PLANET_RADIUS_M).max(0.0);
        let air = (-altitude / 9_000.0).exp().sqrt() as f32;
        let height = (a.clearance / (a.clearance + 180.0)) as f32;
        let rush = (self.speed / (self.speed + 90.0)) as f32;
        let bare = 1.0 - 0.6 * trees * low;
        scene.wind = air
            * (0.13 * bare
                + 0.16 * relief * bare
                + 0.08 * scene.surf
                + 0.22 * height
                + 0.75 * rush)
                .min(1.0);
        scene.leaves = trees * low * 0.8;

        let sun = up.dot(a.sun).asin().to_degrees() as f32;
        let day = ((sun + 5.0) / 8.0).clamp(0.0, 1.0);
        let green = (trees + 0.35 * grass).min(1.0) * low;
        // Insects sing since some 400 million years before today, birds since about 150.
        if a.now > 4_160.0 && temperature > 11.0 {
            scene.crickets = green.max(grass * low) * (1.0 - day);
        }
        if a.now > 4_415.0 && temperature > -4.0 {
            scene.birds = green * day;
        }

        let below = eye.length() - PLANET_RADIUS_M - a.clearance;
        if a.clearance < 2.1 && below > 0.05 {
            self.walked += moved.min(5.0);
            // Longer strides when running.
            if self.walked > (self.speed * 0.30).max(0.8) {
                self.walked = 0.0;
                self.steps = self.steps.wrapping_add(1);
            }
        }
        scene.steps = self.steps;
        scene.ground = if ice > 60.0 || temperature < -3.0 {
            Tread::Snow
        } else if below < 5.0 || (rain < 0.25 && relief < 0.4) {
            Tread::Sand
        } else if trees + grass < 0.25 {
            Tread::Stone
        } else {
            Tread::Grass
        };
        scene
    }
}
