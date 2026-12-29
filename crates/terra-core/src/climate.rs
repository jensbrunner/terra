//! Air, rain, ice and plants, in balance with the ground at every step.
//!
//! A step is a million years, so nothing here has weather or seasons: only the state the planet
//! settles into. What must have memory is carbon, because rock takes it up slowly.

use glam::Vec3;
use rayon::prelude::*;

use crate::{cube, grid::Grid, noise};

pub struct Climate {
    /// °C, m of water a year, share of ground 0..1, and metres of ice.
    pub warmth: Vec<f32>,
    pub rain: Vec<f32>,
    pub trees: Vec<f32>,
    pub grass: Vec<f32>,
    pub ice: Vec<f32>,
    vapour: Vec<f32>,
    /// Where the wind over a cell comes from, and how it climbs.
    upwind: Vec<Vec3>,
    /// Random shifts of the climate belts, so they are not ruled along parallels.
    wander: Vec<f32>,
    pub carbon_ppm: f32,
    pub mean_c: f32,
    /// Share of the globe that is white.
    pub white: f32,
    pub rained_out: f32,
}

/// Sunlight relative to today. The Sun started a quarter fainter.
pub fn sunlight(now: f32) -> f32 {
    1.0 / (1.0 + 0.4 * (1.0 - now / 4567.0))
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far life on land has come: bare rock, then moss, then forest.
pub fn greening(now: f32) -> [f32; 2] {
    [
        smoothstep(4060.0, 4170.0, now),
        smoothstep(4130.0, 4240.0, now),
    ]
}

impl Climate {
    pub fn new(grid: &Grid, seed: i32) -> Self {
        let cells = grid.len();
        let wander: Vec<f32> = grid
            .out
            .par_iter()
            .map(|d| noise::fbm(d.as_dvec3() * 2.2, 4, seed as u32 ^ 0x77))
            .collect();
        let upwind = grid
            .out
            .par_iter()
            .zip(&wander)
            .map(|(d, w)| {
                let (east, north) = cube::tangent(d.as_dvec3());
                let lat = d.z.asin();
                // Trades blow west and toward the equator, westerlies east and toward the poles.
                let zonal = -(3.0 * lat).cos() + 0.25 * w;
                let polar = lat.signum() * (3.0 * lat.abs() + 0.2).sin() * -0.55 + 0.5 * w;
                -(east.as_vec3() * zonal + north.as_vec3() * polar).normalize_or(Vec3::X)
            })
            .collect();
        Self {
            warmth: vec![20.0; cells],
            rain: vec![0.5; cells],
            trees: vec![0.0; cells],
            grass: vec![0.0; cells],
            ice: vec![0.0; cells],
            vapour: vec![0.5; cells],
            upwind,
            wander,
            carbon_ppm: 100_000.0,
            mean_c: 40.0,
            white: 0.0,
            rained_out: 0.0,
        }
    }

    /// `height` is metres above the sea, `wet` the share of the oceans that has rained out.
    pub fn settle(&mut self, grid: &Grid, now: f32, dt: f32, height: &[f32], fire: f32, wet: f32) {
        let globe = 4.0 * std::f32::consts::PI;
        // Carbon: volcanoes give it, rain on warm land takes it, young mountains most of all.
        let mut taken = 0.02;
        for (i, &h) in height.iter().enumerate() {
            if h > 0.0 && self.ice[i] < 50.0 {
                let fresh = 0.5 + (h / 900.0).min(4.0);
                let plants = 1.0 + 0.45 * self.trees[i];
                taken += self.rain[i].min(3.0) * fresh * plants * grid.area[i] / globe
                    * ((self.warmth[i] - 14.0) / 16.0).exp().min(6.0);
            }
        }
        let balance = (fire * 0.44 / taken.max(1e-3)).ln().clamp(-1.0, 1.0);
        self.carbon_ppm =
            (self.carbon_ppm * (balance * 0.10 * dt.min(4.0)).exp()).clamp(120.0, 300_000.0);

        let sun = sunlight(now);
        // Methane and other gases kept the early planet from freezing over.
        let early = 16.0 * (1.0 - smoothstep(2000.0, 2500.0, now));
        let greenhouse = 4.2 * (self.carbon_ppm / 280.0).log2() + early;
        let glow = 420.0 * (-now / 45.0).exp();
        let goal = 14.5 + 78.0 * (sun - 1.0) + greenhouse + glow - 42.0 * (self.white - 0.07);
        self.mean_c += (goal - self.mean_c) * 0.35;
        // Cold planets have steeper climates; warm ones are mild to the poles.
        let steep = (40.0 + (14.0 - self.mean_c) * 1.1).clamp(16.0, 58.0);
        let mean = self.mean_c;
        let wander = &self.wander;
        self.warmth = grid
            .out
            .par_iter()
            .enumerate()
            .map(|(i, d)| {
                let s = d.z.abs();
                mean + steep * (1.0 / 3.0 - s * s) + wander[i] * 5.0 - 0.0062 * height[i].max(0.0)
            })
            .collect();

        for _ in 0..if now < 3.0 { 60 } else { 4 } {
            self.blow(grid, height, wet);
        }
        self.grow(now, height);
        // Ice sheets need cold and snow; sea ice only cold.
        let (warmth, rain) = (&self.warmth, &self.rain);
        self.ice = self
            .ice
            .par_iter()
            .enumerate()
            .map(|(i, &old)| {
                let cold = -warmth[i];
                let goal = if height[i] > 0.0 {
                    ((cold - 5.0) * 190.0).clamp(0.0, 3200.0) * smoothstep(0.0, 0.03, rain[i])
                } else {
                    ((cold - 9.0) / 2.0).clamp(0.0, 1.0) * 60.0 * wet
                };
                old + (goal - old) * 0.6
            })
            .collect();
        self.white = self
            .ice
            .iter()
            .zip(&grid.area)
            .map(|(ice, a)| (ice / 50.0).min(1.0) * a)
            .sum::<f32>()
            / globe;
    }

    /// Carry moist air inland. It dries with distance and at every range it crosses.
    fn blow(&mut self, grid: &Grid, height: &[f32], wet: f32) {
        let step = grid.step() * 1.3;
        let km = step * 6371.0;
        let (vapour, warmth, trees, wander) =
            (&self.vapour, &self.warmth, &self.trees, &self.wander);
        let upwind = &self.upwind;
        let next: Vec<(f32, f32)> = (0..grid.len())
            .into_par_iter()
            .map(|i| {
                let d = grid.out[i];
                let from = (d + upwind[i] * step).normalize();
                let mut air = 0.0;
                let mut low = 0.0;
                for (j, w) in grid.around(from) {
                    air += vapour[j] * w;
                    low += height[j].max(0.0) * w;
                }
                let lat = d.z.asin().to_degrees() + wander[i] * 20.0;
                let tropic = (-(lat / 14.0).powi(2)).exp();
                let middle = (-((lat.abs() - 50.0) / 15.0).powi(2)).exp();
                let climb = ((height[i].max(0.0) - low) / 1500.0).clamp(-0.5, 1.5);
                if height[i] <= 0.0 {
                    air += (wet - air) * 0.35;
                } else {
                    // Rain that falls on forest rises again, so wet belts reach further inland.
                    let reach = 3600.0 + 5500.0 * tropic + 3000.0 * middle + 3000.0 * trees[i];
                    air *= (1.0 - km / reach) * (1.0 - 0.16 * climb.max(0.0));
                }
                let warm = ((warmth[i] - 15.0) * 0.035).exp().clamp(0.25, 1.9);
                let belt = 0.50 + 2.4 * tropic + 1.75 * middle;
                let fall = belt * warm * air.max(0.0).powf(1.4) * (1.0 + 1.1 * climb);
                (air, fall)
            })
            .collect();
        let mut air: Vec<f32> = next.iter().map(|n| n.0).collect();
        // Storms stir moist air into dry, against the mean wind too.
        grid.spread(&mut air, 2, |_| true);
        self.vapour = air;
        for (i, (_, fall)) in next.into_iter().enumerate() {
            self.rain[i] += (fall - self.rain[i]) * 0.3;
        }
    }

    fn grow(&mut self, now: f32, height: &[f32]) {
        let [moss, forest] = greening(now);
        #[allow(clippy::needless_range_loop, reason = "cells index many fields")]
        for i in 0..self.rain.len() {
            let (t, r) = (self.warmth[i], self.rain[i]);
            if height[i] <= 0.0 || self.ice[i] > 40.0 {
                self.trees[i] = 0.0;
                self.grass[i] = 0.0;
                continue;
            }
            // Heat dries the ground.
            let thirst = r / (0.35 + 0.032 * t.max(0.0));
            let mild = smoothstep(-6.0, 5.0, t) * (1.0 - smoothstep(38.0, 48.0, t));
            let wood = smoothstep(0.42, 1.20, thirst) * mild * forest;
            let herb = smoothstep(0.08, 0.60, thirst) * smoothstep(-14.0, 0.0, t) * moss;
            self.trees[i] += (wood - self.trees[i]) * 0.5;
            self.grass[i] += (herb * (1.0 - 0.6 * wood) - self.grass[i]) * 0.5;
        }
    }
}
