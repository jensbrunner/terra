//! Turns one simulation snapshot into planet-wide surface maps.
//!
//! The simulation resolves ~145 km cells. The bake refines it onto a ~10 km
//! cube-sphere grid, adds unresolved relief guided by plate boundaries, then lets
//! rainfall-weighted rivers cut the land with an implicit stream-power solver.
//! Everything the GPU later adds below 10 km hangs off these drainage networks.

use std::{cmp::Reverse, collections::BinaryHeap};

use glam::{DVec2, DVec3};
use rayon::prelude::*;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSnapshot, tectonics::Boundary};

use crate::{
    cube,
    noise::{fbm, noise, ridged, warp},
    rivers::{self, Rivers},
};

/// Texels outside each face edge, so filtered lookups never see a seam.
pub const GUTTER: usize = 2;

/// Channels of [`Bake::climate`] and [`Bake::ground`] are documented at the push site.
pub struct Bake {
    /// Interior texels per face edge.
    pub size: usize,
    /// Eroded bed height in metres above sea level, with gutter.
    pub height: Vec<f32>,
    /// `[temperature °C, precipitation m/yr, log2(1 + drained km²), relief 0..1]`.
    pub climate: Vec<[f32; 4]>,
    /// `[tree cover, grass cover, ice thickness m, rock hardness 0..1]`.
    pub ground: Vec<[f32; 4]>,
    pub rivers: Rivers,
}

impl Bake {
    /// Texel nearest to a point on a face.
    pub fn index(&self, face: usize, uv: DVec2) -> usize {
        let stride = self.size + 2 * GUTTER;
        let texel = |v: f64| {
            let t = (v * 0.5 + 0.5) * self.size as f64;
            (t.max(0.0) as usize).min(self.size - 1) + GUTTER
        };
        (face * stride + texel(uv.y)) * stride + texel(uv.x)
    }
}

/// A cube-sphere scalar map with gutters.
pub struct Map {
    pub size: usize,
    pub data: Vec<f32>,
}

impl Map {
    fn build(size: usize, f: impl Fn(DVec3) -> f32 + Sync) -> Self {
        let stride = size + 2 * GUTTER;
        let data = (0..6 * stride * stride)
            .into_par_iter()
            .map(|i| f(gutter_direction(size, i)))
            .collect();
        Self { size, data }
    }

    /// Uniform cubic B-spline; smooth to the second derivative.
    pub fn sample(&self, d: DVec3) -> f32 {
        let (face, uv) = cube::locate(d);
        let stride = self.size + 2 * GUTTER;
        let p = (uv * 0.5 + 0.5) * self.size as f64 - 0.5;
        let base = p.floor();
        let f = (p - base).as_vec2();
        let weights = |t: f32| {
            let s = 1.0 - t;
            [
                s * s * s / 6.0,
                (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
                (3.0 * s * s * s - 6.0 * s * s + 4.0) / 6.0,
                t * t * t / 6.0,
            ]
        };
        let (wx, wy) = (weights(f.x), weights(f.y));
        let mut sum = 0.0;
        for (j, wy) in wy.iter().enumerate() {
            for (i, wx) in wx.iter().enumerate() {
                let x = (base.x as isize - 1 + i as isize + GUTTER as isize)
                    .clamp(0, stride as isize - 1) as usize;
                let y = (base.y as isize - 1 + j as isize + GUTTER as isize)
                    .clamp(0, stride as isize - 1) as usize;
                sum += wx * wy * self.data[(face * stride + y) * stride + x];
            }
        }
        sum
    }
}

fn gutter_direction(size: usize, index: usize) -> DVec3 {
    let stride = size + 2 * GUTTER;
    let (x, y, face) = (
        index % stride,
        index / stride % stride,
        index / (stride * stride),
    );
    let at = |i: usize| (i as f64 - GUTTER as f64 + 0.5) / size as f64 * 2.0 - 1.0;
    cube::direction(face, DVec2::new(at(x), at(y)))
}

pub(crate) fn direction_of(size: usize, index: usize) -> DVec3 {
    let (x, y, face) = (index % size, index / size % size, index / (size * size));
    let at = |i: usize| (i as f64 + 0.5) / size as f64 * 2.0 - 1.0;
    cube::direction(face, DVec2::new(at(x), at(y)))
}

pub(crate) fn index_of(size: usize, d: DVec3) -> usize {
    let (face, uv) = cube::locate(d);
    let at = |t: f64| (((t * 0.5 + 0.5) * size as f64) as usize).min(size - 1);
    (face * size + at(uv.y)) * size + at(uv.x)
}

const OFFSETS: [(isize, isize); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

fn neighbor(size: usize, index: usize, k: usize) -> usize {
    let (x, y, face) = (
        (index % size) as isize + OFFSETS[k].0,
        (index / size % size) as isize + OFFSETS[k].1,
        index / (size * size),
    );
    let n = size as isize;
    if x >= 0 && y >= 0 && x < n && y < n {
        return (face * size + y as usize) * size + x as usize;
    }
    let at = |i: isize| (i as f64 + 0.5) / size as f64 * 2.0 - 1.0;
    index_of(size, cube::direction(face, DVec2::new(at(x), at(y))))
}

/// Flow routing over filled depressions.
pub(crate) struct Flow {
    /// Land cells in ascending filled height; every receiver precedes its donors.
    pub order: Vec<u32>,
    pub receiver: Vec<u32>,
    /// Rain-weighted upstream area in km².
    pub drained: Vec<f32>,
}

fn route(size: usize, height: &[f32], rain: &[f32]) -> Flow {
    let count = height.len();
    let mut filled = height.to_vec();
    let mut receiver: Vec<u32> = (0..count as u32).collect();
    let mut seen = vec![false; count];
    let mut order = Vec::with_capacity(count / 2);
    // Heights are non-negative here, so their bit patterns sort numerically.
    let mut heap: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::new();
    for i in 0..count {
        if height[i] <= 0.0 {
            seen[i] = true;
            if (0..8).any(|k| height[neighbor(size, i, k)] > 0.0) {
                heap.push(Reverse((0, i as u32)));
            }
        }
    }
    while let Some(Reverse((_, i))) = heap.pop() {
        let here = i as usize;
        if height[here] > 0.0 {
            order.push(i);
        }
        let level = filled[here].max(0.0);
        for k in 0..8 {
            let j = neighbor(size, here, k);
            if !seen[j] {
                seen[j] = true;
                filled[j] = height[j].max(level + 0.02);
                receiver[j] = i;
                heap.push(Reverse((filled[j].to_bits(), j as u32)));
            }
        }
    }
    // Prefer the steepest descent over the flood parent; ascending order still holds.
    let steepest: Vec<u32> = (0..count)
        .into_par_iter()
        .map(|i| {
            if height[i] <= 0.0 {
                return i as u32;
            }
            let mut best = (0.0, receiver[i]);
            for k in 0..8 {
                let j = neighbor(size, i, k);
                let run = if k < 4 { 1.0 } else { std::f32::consts::SQRT_2 };
                let slope = (filled[i] - filled[j].max(0.0)) / run;
                if slope > best.0 {
                    best = (slope, j as u32);
                }
            }
            best.1
        })
        .collect();
    let cell_km2 =
        (4.0 * std::f64::consts::PI * (PLANET_RADIUS_M / 1000.0).powi(2) / count as f64) as f32;
    let mut drained: Vec<f32> = rain.iter().map(|r| r * cell_km2).collect();
    for &i in order.iter().rev() {
        let r = steepest[i as usize];
        if r != i {
            drained[r as usize] += drained[i as usize];
        }
    }
    Flow {
        order,
        receiver: steepest,
        drained,
    }
}

/// Bilinear upsampling between grid sizes.
fn resize(size: usize, data: &[f32], to: usize) -> Vec<f32> {
    let map = with_gutter(size, data);
    (0..6 * to * to)
        .into_par_iter()
        .map(|i| map.sample(direction_of(to, i)))
        .collect()
}

fn with_gutter(size: usize, data: &[f32]) -> Map {
    let stride = size + 2 * GUTTER;
    let data = (0..6 * stride * stride)
        .into_par_iter()
        .map(|i| {
            let (x, y, face) = (i % stride, i / stride % stride, i / (stride * stride));
            let inside = |a: usize| (GUTTER..GUTTER + size).contains(&a);
            if inside(x) && inside(y) {
                return data[(face * size + y - GUTTER) * size + x - GUTTER];
            }
            let (face, uv) = cube::locate(gutter_direction(size, i));
            let p = ((uv * 0.5 + 0.5) * size as f64 - 0.5)
                .clamp(DVec2::ZERO, DVec2::splat(size as f64 - 1.0));
            let b = p.floor().min(DVec2::splat(size as f64 - 2.0));
            let f = (p - b).as_vec2();
            let at = |dx: usize, dy: usize| {
                data[(face * size + b.y as usize + dy) * size + b.x as usize + dx]
            };
            let row = |dy| at(0, dy) * (1.0 - f.x) + at(1, dy) * f.x;
            row(0) * (1.0 - f.y) + row(1) * f.y
        })
        .collect();
    Map { size, data }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth parents of the simulation's cell fields.
struct Parents {
    bed: Map,
    belt: Map,
    rift: Map,
    temperature: Map,
    rain: Map,
    trees: Map,
    grass: Map,
    ice: Map,
}

impl Parents {
    fn new(world: &WorldSnapshot) -> Self {
        const SIZE: usize = 160;
        // Seven taps hide the triangular cells before the B-spline takes over.
        let smooth = |f: &(dyn Fn(usize) -> f64 + Sync), radius_m: f64| {
            Map::build(SIZE, |d| {
                let (east, north) = cube::tangent(d);
                let mut sum = 2.0 * world.surface.interpolate(d, f).unwrap();
                for k in 0..6 {
                    let (s, c) = (k as f64 * std::f64::consts::FRAC_PI_3).sin_cos();
                    let q = d + (east * c + north * s) * (radius_m / PLANET_RADIUS_M);
                    sum += world.surface.interpolate(q, f).unwrap();
                }
                (sum / 8.0) as f32
            })
        };
        let c = &world.climate;
        let g = &world.geology;
        Self {
            bed: smooth(&|i| world.bed_m[i], 45_000.0),
            belt: smooth(
                &|i| {
                    f64::from(matches!(
                        g[i].boundary,
                        Boundary::Collision | Boundary::Subduction
                    ))
                },
                130_000.0,
            ),
            rift: smooth(
                &|i| f64::from(matches!(g[i].boundary, Boundary::Spreading)),
                70_000.0,
            ),
            temperature: smooth(&|i| c[i].annual_temperature_c, 90_000.0),
            rain: smooth(&|i| c[i].annual_precipitation_mm / 1000.0, 90_000.0),
            trees: smooth(&|i| c[i].tree_fraction, 90_000.0),
            grass: smooth(&|i| c[i].grass_fraction, 90_000.0),
            ice: smooth(&|i| c[i].grounded_ice_m, 60_000.0),
        }
    }
}

pub fn bake(world: &WorldSnapshot, size: usize) -> Bake {
    let seed = world.settings.seed as u32;
    let parents = Parents::new(world);
    let shifted = |d: DVec3| {
        // Fractal displacement of the lookup gives coasts and ranges natural outlines.
        (d + warp(d * 9.0, 7, seed) * 0.045).normalize()
    };

    let start = size / 4;
    let mut n = start;
    let mut height: Vec<f32> = Vec::new();
    let mut hardness: Vec<f32> = Vec::new();
    let mut relief: Vec<f32> = Vec::new();
    let mut flow = None;
    while n <= size {
        // Uplift target: what the land would look like if rivers did nothing.
        let fields: Vec<[f32; 4]> = (0..6 * n * n)
            .into_par_iter()
            .map(|i| {
                let d = direction_of(n, i);
                let q = shifted(d);
                let bed = parents.bed.sample(q);
                let belt = parents.belt.sample(q).clamp(0.0, 1.0);
                let rift = parents.rift.sample(q).clamp(0.0, 1.0);
                let land = smoothstep(-300.0, 500.0, bed);
                let upland = smoothstep(500.0, 3200.0, bed);
                let ranges = ridged(d * 34.0 + warp(d * 14.0, 3, seed ^ 7) * 1.6, 6, seed ^ 11);
                let hills = fbm(d * 60.0, 8, seed ^ 23);
                let relief = (0.10 + 0.25 * noise(d * 11.0, seed ^ 5) + 0.9 * belt + 0.8 * upland)
                    .clamp(0.04, 1.0)
                    * land;
                let mountains = (ranges - 0.32) * 5200.0 * relief;
                let coast = fbm(d * 40.0, 9, seed ^ 41) * 420.0 * (1.0 - upland);
                let shelf = if bed < 0.0 {
                    // Broad shallow shelf before the slope.
                    bed * smoothstep(0.0, -900.0, bed).max(0.12)
                } else {
                    bed
                };
                let target = shelf + mountains + coast + hills * (180.0 + 900.0 * relief)
                    - rift * land * 700.0;
                let hard = (0.5 + 0.9 * fbm(d * 75.0, 5, seed ^ 61)).clamp(0.0, 1.0);
                let rain = parents.rain.sample(q).max(0.02);
                [target, hard, rain, relief]
            })
            .collect();
        let target: Vec<f32> = fields.iter().map(|f| f[0]).collect();
        let rain: Vec<f32> = fields.iter().map(|f| f[2]).collect();
        hardness = fields.iter().map(|f| f[1]).collect();
        relief = fields.iter().map(|f| f[3]).collect();
        height = if height.is_empty() {
            target.clone()
        } else {
            // Keep the coarse valleys and add only the new octave of the target.
            let coarse = resize(n / 2, &height, n);
            coarse
                .par_iter()
                .zip(&target)
                .map(|(c, t)| {
                    if *t <= 0.0 {
                        *t
                    } else {
                        c.max(1.0) * 0.8 + t * 0.2
                    }
                })
                .collect()
        };
        let km = (PLANET_RADIUS_M * std::f64::consts::FRAC_PI_2 / n as f64 / 1000.0) as f32;
        let passes = if n == start { 24 } else { 8 };
        for _ in 0..passes {
            let f = route(n, &height, &rain);
            for &i in &f.order {
                let i = i as usize;
                let r = f.receiver[i] as usize;
                let base = height[r].max(0.0);
                // Steady balance of uplift toward the target and incision toward the receiver.
                let k = 0.030 * (1.6 - 1.2 * hardness[i]);
                let cut = k * f.drained[i].sqrt() / km * 6.0;
                height[i] = ((target[i].max(2.0) + cut * base) / (1.0 + cut)).max(base + 0.05);
            }
            flow = Some(f);
        }
        n *= 2;
    }
    let flow = flow.expect("bake size is at least 4");
    let drained = with_gutter(
        size,
        &flow
            .drained
            .par_iter()
            .zip(&height)
            .map(|(a, h)| if *h > 0.0 { (1.0 + a).log2() } else { 0.0 })
            .collect::<Vec<_>>(),
    );
    let bed = with_gutter(size, &height);
    let rivers = rivers::trace(size, &height, &bed, &flow);
    let relief = with_gutter(size, &relief);
    let hardness = with_gutter(size, &hardness);
    let stride = size + 2 * GUTTER;
    let maps: Vec<([f32; 4], [f32; 4])> = (0..6 * stride * stride)
        .into_par_iter()
        .map(|i| {
            let q = shifted(gutter_direction(size, i));
            let lapse = 0.0062 * (bed.data[i].max(0.0) - parents.bed.sample(q).max(0.0));
            (
                [
                    parents.temperature.sample(q) - lapse,
                    parents.rain.sample(q).max(0.0),
                    drained.data[i],
                    relief.data[i],
                ],
                [
                    parents.trees.sample(q),
                    parents.grass.sample(q),
                    parents.ice.sample(q).max(0.0),
                    hardness.data[i],
                ],
            )
        })
        .collect();
    Bake {
        size,
        height: bed.data,
        climate: maps.iter().map(|m| m.0).collect(),
        ground: maps.iter().map(|m| m.1).collect(),
        rivers,
    }
}
