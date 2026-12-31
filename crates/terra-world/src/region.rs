//! A trial: one piece of country worn down by running water, a hundred kilometres across, with a finer
//! piece in its middle.
//!
//! The planet's maps say how high the land lies, how mountainous it is, how wet and how hard. Here rock is
//! lifted, layer upon layer and gently folded, and every drop of rain that falls on it finds its way to the
//! edge and cuts as it goes. `terrain.wgsl` lays the result over the rest of the ground (`region_at`).
//! Everything is worked out on the processor, in a fixed order, so a place always comes out the same.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use glam::{DVec2, DVec3, Vec2};
use rayon::prelude::*;

use crate::{
    PLANET_RADIUS_M,
    carve::Maps,
    cube,
    noise::{fbm, noise, smoothstep},
    sphere::Padded,
};

/// Bump when what comes out changes.
const VERSION: u32 = 2;
/// Cells along an edge, of both pieces.
pub const SIDE: usize = 8192;
/// Edges of a cell, metres: of the whole region and of its middle.
pub const CELLS_M: [f64; 2] = [12.0, 2.0];
/// Cells of the height to one of the water's.
pub const COARSER: usize = 2;
/// What a cell away from water says of the distance to it, in cells of the water.
const FAR: f32 = 5.0;

/// The layers of rock, one metre an entry: how hard each is, 0..1.
const ROCKS: usize = 4096;
/// How the slope of a river falls with the land it drains.
const CONCAVE: f32 = 0.45;

/// One of the two pieces.
#[derive(Default)]
pub struct Piece {
    /// Metres above the sea, row by row from the south-west.
    pub height: Vec<f32>,
    /// Metres to the bank of the nearest water (negative in it), its width, its level, and log2 of the
    /// drained square metres. `COARSER` cells of the height to one of these.
    pub water: Vec<[f32; 4]>,
}

pub struct Region {
    /// Direction of its middle.
    pub center: DVec3,
    /// Cells of the height along an edge.
    pub side: usize,
    pub cells_m: [f64; 2],
    pub pieces: [Piece; 2],
}

/// What the planet says of the country, looked up at a few hundred metres and read smoothly.
struct Country {
    n: usize,
    long: f64,
    /// Height of the maps, relief, rain, hardness.
    known: Vec<[f32; 4]>,
    /// Lifts noise out of the plane, so that no two regions share theirs.
    luck: f64,
}

impl Country {
    fn new(maps: &Maps, center: DVec3, long: f64) -> Self {
        const N: usize = 257;
        let padded = Padded(maps.size);
        let relief: Vec<f32> = maps.climate.iter().map(|c| c.relief).collect();
        let rain: Vec<f32> = maps.climate.iter().map(|c| c.rain).collect();
        let hard: Vec<f32> = maps.ground.iter().map(|s| s.hardness).collect();
        let known = (0..N * N)
            .into_par_iter()
            .map(|i| {
                let at = DVec2::new((i % N) as f64, (i / N) as f64) / (N - 1) as f64 - 0.5;
                let d = place(center, at * long);
                [&maps.height, &relief, &rain, &hard].map(|f| padded.sample(f, d))
            })
            .collect();
        Self {
            n: N,
            long,
            known,
            luck: (center.x * 37.0 + center.y * 91.0 + center.z * 13.0) * 100.0,
        }
    }

    fn at(&self, p: DVec2) -> [f32; 4] {
        let q = (p / self.long + 0.5) * (self.n - 1) as f64;
        let q = q.clamp(DVec2::ZERO, DVec2::splat(self.n as f64 - 1.001));
        let b = q.floor();
        let f = (q - b).as_vec2();
        let i = b.y as usize * self.n + b.x as usize;
        std::array::from_fn(|k| {
            let v = |j: usize| self.known[j][k];
            let low = v(i) + (v(i + 1) - v(i)) * f.x;
            let high = v(i + self.n) + (v(i + self.n + 1) - v(i + self.n)) * f.x;
            low + (high - low) * f.y
        })
    }

    fn noise(&self, p: DVec2, wave: f64, octaves: u32, seed: u32) -> f32 {
        fbm((p / wave).extend(self.luck), octaves, seed)
    }

    /// How steeply rivers run here, how far the layers are folded up, how weak the rock is, and how far
    /// from level the soil may lie.
    fn ground(&self, p: DVec2, cell: f64) -> [f32; 3] {
        let [base, relief, rain, hardness] = self.at(p);
        if base < -2.0 {
            return [0.0, 0.0, -1.0];
        }
        let rugged = (relief * 1.25 - 0.05).clamp(0.0, 1.0);
        let bent = DVec2::new(
            f64::from(self.noise(p, 21e3, 3, 11)),
            f64::from(self.noise(p, 21e3, 3, 12)),
        ) * 9e3;
        let q = p + bent;
        // Blocks and swells of the ground, a few kilometres apart: nearer together than nature has them.
        let swell = self.noise(q, 13e3, 4, 21);
        let lift = (1.0 + 2.6 * swell).clamp(0.12, 2.4);
        let steep = (11.0 + 52.0 * rugged.powf(1.3)) * lift;
        // Folds run in long parallel waves.
        let along = noise((q / DVec2::new(26e3, 7.5e3)).extend(self.luck + 7.0), 31)
            + 0.4 * noise((q / DVec2::new(9e3, 3.2e3)).extend(self.luck + 9.0), 32);
        let arid = arid(rain);
        let fold = along * (90.0 + 420.0 * rugged) * (1.0 - 0.75 * arid);
        let joints = self.noise(q, 2.6e3, 5, 41);
        let weak = (1.0 + 1.5 * joints).clamp(0.35, 2.2) * (1.3 - 0.6 * hardness);
        if cell > 20.0 {
            return [steep, fold, weak];
        }
        // Close up no bed is level and no face is whole: joints a few dozen metres apart open into clefts.
        let cleft = 1.0 - 3.2 * self.noise(p, 74.0, 3, 91).abs();
        let uneven = self.noise(p, 160.0, 4, 92);
        [
            steep,
            fold + 16.0 * uneven,
            weak * (0.72 + 0.75 * cleft.max(0.0) + 0.5 * uneven).clamp(0.3, 1.8),
        ]
    }
}

fn arid(rain: f32) -> f32 {
    1.0 - smoothstep(0.25, 0.75, rain)
}

/// The direction of a place so many metres east and north of the middle.
fn place(center: DVec3, p: DVec2) -> DVec3 {
    let (east, north) = cube::tangent(center);
    let up = (PLANET_RADIUS_M * PLANET_RADIUS_M - p.length_squared()).sqrt();
    (center * up + east * p.x + north * p.y).normalize()
}

/// Hard and soft layers of uneven thickness.
fn layers() -> Vec<f32> {
    let hash = |k: usize, salt: u32| {
        let h = (k as u32 ^ salt.wrapping_mul(0x2c1b_3c6d)).wrapping_mul(0x9e37_79b9);
        ((h ^ (h >> 15)).wrapping_mul(0x297a_2d39) >> 12) as f32 / (1 << 20) as f32
    };
    let mut rocks = Vec::with_capacity(ROCKS);
    let mut k = 0;
    while rocks.len() < ROCKS {
        let thick = (12.0 + 78.0 * hash(k, 1) * hash(k, 2)) as usize;
        let hard = if k.is_multiple_of(2) {
            0.55 + 0.45 * hash(k, 3)
        } else {
            0.25 * hash(k, 3)
        };
        rocks.extend(std::iter::repeat_n(hard, thick));
        k += 1;
    }
    rocks.truncate(ROCKS);
    // No bed ends like a cut cake.
    (0..ROCKS)
        .map(|i| (0..5).map(|d| rocks[(i + d) % ROCKS]).sum::<f32>() / 5.0)
        .collect()
}

const AROUND: [(isize, isize, f32); 8] = [
    (1, 0, 1.0),
    (0, 1, 1.0),
    (-1, 0, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
];

fn chance(i: usize, k: usize, salt: u32) -> f32 {
    let mut h = (i as u32).wrapping_mul(0x8da6_b343)
        ^ (k as u32).wrapping_mul(0xd816_3841)
        ^ salt.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    ((h ^ (h >> 13)) >> 8) as f32 / (1 << 24) as f32
}

/// A square of land while it is being worn down.
struct Land {
    n: usize,
    cell: f32,
    height: Vec<f32>,
    /// Water that comes in over the edge: which cell, and how many square metres it has drained.
    inflow: Vec<(u32, f32)>,
    ground: Vec<[f32; 3]>,
    /// Where water leaves. None: all along the edge.
    outlets: Vec<u32>,
    /// How dry the country is, 0..1.
    arid: f32,
    /// From the lowest up: every cell comes after the one its water runs to.
    order: Vec<u32>,
    receiver: Vec<u32>,
    drained: Vec<f32>,
}

impl Land {
    fn new(country: &Country, n: usize, cell: f64, arid: f32, height: Vec<f32>) -> Self {
        let ground = (0..n * n)
            .into_par_iter()
            .map(|i| country.ground(spot(n, cell, i), cell))
            .collect();
        Self {
            n,
            cell: cell as f32,
            height,
            inflow: Vec::new(),
            outlets: Vec::new(),
            ground,
            arid,
            order: Vec::new(),
            receiver: Vec::new(),
            drained: vec![0.0; n * n],
        }
    }

    fn edge(&self, i: usize) -> bool {
        let (x, y) = (i % self.n, i / self.n);
        x == 0 || y == 0 || x == self.n - 1 || y == self.n - 1
    }

    /// Whether it never changes: the edge, and the sea, whose rock counts as less than weak.
    fn still(&self, i: usize) -> bool {
        self.edge(i) || self.ground[i][2] < 0.0
    }

    fn beside(&self, i: usize, k: usize) -> usize {
        let (dx, dy, _) = AROUND[k];
        (i as isize + dy * self.n as isize + dx) as usize
    }

    /// Find where all water runs: hollows fill until they spill (Barnes, priority flood).
    fn drain(&mut self) {
        let n = self.n;
        let h = &self.height;
        // Heights as whole numbers in the same order.
        let key = |v: f32| {
            let bits = v.to_bits();
            if bits >> 31 == 1 {
                !bits
            } else {
                bits | 1 << 31
            }
        };
        let mut order = Vec::with_capacity(n * n);
        let mut seen = vec![u32::MAX; n * n];
        let mut filled = h.clone();
        let mut open = BinaryHeap::with_capacity(8 * n);
        let mut pit = VecDeque::new();
        let mut leaves =
            vec![self.outlets.is_empty(); if self.outlets.is_empty() { 1 } else { n * n }];
        for i in &self.outlets {
            leaves[*i as usize] = true;
        }
        for i in 0..n * n {
            if self.still(i) {
                seen[i] = i as u32;
                if self.edge(i) && !leaves[i % leaves.len()] && self.ground[i][2] > 0.0 {
                    // A wall, as far as water goes.
                    filled[i] = f32::MAX;
                    order.push(i as u32);
                    continue;
                }
                open.push(Reverse((u64::from(key(h[i])) << 32) | i as u64));
            }
        }
        loop {
            let i = match pit.pop_front() {
                Some(i) => i,
                None => match open.pop() {
                    Some(Reverse(v)) => v as u32,
                    None => break,
                },
            };
            order.push(i);
            let i = i as usize;
            if self.edge(i) && n > 1 {
                // Water leaves here; but its inner neighbours are found from it.
                let (x, y) = (i % n, i / n);
                for (dx, dy, _) in AROUND {
                    let (x, y) = (x as isize + dx, y as isize + dy);
                    if x > 0 && y > 0 && x < n as isize - 1 && y < n as isize - 1 {
                        let j = y as usize * n + x as usize;
                        if seen[j] == u32::MAX {
                            seen[j] = i as u32;
                            if h[j] <= filled[i] {
                                filled[j] = filled[i];
                                pit.push_back(j as u32);
                            } else {
                                open.push(Reverse((u64::from(key(h[j])) << 32) | j as u64));
                            }
                        }
                    }
                }
                continue;
            }
            for k in 0..8 {
                let j = self.beside(i, k);
                if seen[j] == u32::MAX {
                    seen[j] = i as u32;
                    if h[j] <= filled[i] {
                        filled[j] = filled[i];
                        pit.push_back(j as u32);
                    } else {
                        open.push(Reverse((u64::from(key(h[j])) << 32) | j as u64));
                    }
                }
            }
        }
        // Straight down the steepest way where there is one; uneven, to keep channels off the axes.
        let land = &*self;
        let receiver = (0..n * n)
            .into_par_iter()
            .map(|i| {
                if land.still(i) {
                    return i as u32;
                }
                let mut best = (0.0, seen[i]);
                for (k, (_, _, run)) in AROUND.iter().enumerate() {
                    let j = land.beside(i, k);
                    let slope = (filled[i] - filled[j]) / run * (0.7 + 0.6 * chance(i, k, 7));
                    if slope > best.0 {
                        best = (slope, j as u32);
                    }
                }
                best.1
            })
            .collect();
        self.order = order;
        self.receiver = receiver;
        self.gather();
    }

    fn gather(&mut self) {
        let area = self.cell * self.cell;
        self.drained.par_iter_mut().for_each(|d| *d = area);
        for &(i, more) in &self.inflow {
            self.drained[i as usize] += more;
        }
        for &i in self.order.iter().rev() {
            let r = self.receiver[i as usize];
            if r != i {
                self.drained[r as usize] += self.drained[i as usize];
            }
        }
    }

    fn run(&self, i: usize, r: usize) -> f32 {
        let straight = i / self.n == r / self.n || i % self.n == r % self.n;
        self.cell
            * if straight {
                1.0
            } else {
                std::f32::consts::SQRT_2
            }
    }

    /// Let the land rise and wear for a while. `work` is what a year of water does times the years, and
    /// `before` how much of it has been done already, which is how far the rock has come up.
    fn wear(&mut self, rocks: &[f32], work: f32, before: f32) {
        let n = self.n;
        let contrast = 0.45 + 0.55 * self.arid;
        let rise = 1.0 - 0.72 * self.arid;
        for k in 0..self.order.len() {
            let i = self.order[k] as usize;
            if self.still(i) {
                continue;
            }
            let r = self.receiver[i] as usize;
            let run = self.run(i, r);
            let [steep, fold, weak] = self.ground[i];
            let mut h = self.height[i];
            let come_up = steep * rise * before;
            let hard = rocks[(h - come_up + fold + 1e4).max(0.0) as usize % ROCKS] * contrast;
            h += steep * rise * work;
            let below = self.height[r];
            if h > below {
                // Trickles do not cut; slopes there are the business of creep and of what falls.
                let a = self.drained[i];
                let a = a * a / (a + 9e3);
                let cut = work * a.powf(CONCAVE) * weak * (1.7 - 1.45 * hard) / run;
                h = (h + cut * below) / (1.0 + cut);
            } else {
                h += (below + 2e-4 * run - h) * 0.6;
            }
            // What stands too steep falls. Hard beds make cliffs, soft ones aprons.
            let stands = (0.15 + steep * 0.0095).min(0.72)
                * (0.62 + 2.3 * hard * hard)
                * (1.32 - 0.34 * weak.min(2.2));
            for (k, (_, _, run)) in AROUND.iter().enumerate() {
                let j = self.beside(i, k);
                let uneven = 0.75 + 0.5 * chance(i, k, 17);
                h = h.min(self.height[j] + stands * uneven * run * self.cell);
            }
            self.height[i] = h;
        }
        let _ = n;
    }

    /// Soil creeps downhill and rounds what stands between channels; bare hard rock keeps its edges.
    fn creep(&mut self, rounds: usize, rate: f32) {
        for _ in 0..rounds {
            let land = &*self;
            self.height = (0..land.n * land.n)
                .into_par_iter()
                .map(|i| {
                    if land.edge(i) {
                        return land.height[i];
                    }
                    let h = land.height[i];
                    let (mut sum, mut most) = (0.0, 0.0_f32);
                    for k in 0..8 {
                        let v = land.height[land.beside(i, k)];
                        sum += v;
                        most = most.max((v - h).abs());
                    }
                    let cliff = smoothstep(0.7, 1.3, most / land.cell);
                    h + (sum / 8.0 - h) * rate * (1.0 - cliff) / (1.0 + land.drained[i] / 2.5e4)
                })
                .collect();
        }
    }

    /// Rivers swing from side to side and plane off a floor, wider the more water they carry, with a bank
    /// where it ends and the rest of an older, higher floor beyond.
    fn widen(&mut self, country: &Country) {
        const LEAST: f32 = 2.5e5;
        let n = self.n;
        let mut owner = vec![u32::MAX; n * n];
        for &i in &self.order {
            let i = i as usize;
            owner[i] = if self.drained[i] > LEAST {
                i as u32
            } else {
                owner[self.receiver[i] as usize]
            };
        }
        let land = &*self;
        let cell = f64::from(land.cell);
        self.height = (0..n * n)
            .into_par_iter()
            .map(|i| {
                let h = land.height[i];
                if owner[i] == u32::MAX || land.still(i) {
                    return h;
                }
                let o = owner[i] as usize;
                let level = land.height[o];
                if h <= level || h > level + 60.0 {
                    return h;
                }
                let at = spot(n, cell, i);
                let away = (at - spot(n, cell, o)).length() as f32;
                let [steep, _, weak] = land.ground[o];
                let gentle = 1.0 - smoothstep(15.0, 110.0, steep);
                let floor = 7.0
                    * (land.drained[o] / 1e6).powf(0.40)
                    * (1.0 + 2.4 * gentle)
                    * (0.45 + 0.6 * weak);
                let ragged = 1.0 + 0.9 * country.noise(at, 420.0, 3, 61);
                let d = away / (floor * ragged.max(0.3));
                // The floor, a bank, a terrace, and the bluff behind it.
                let bank = (floor * 0.05).clamp(0.8, 5.0);
                let bench = 1.0 + 1.1 * smoothstep(-0.25, 0.3, country.noise(at, 1500.0, 2, 63));
                let beyond = (d - bench).max(0.0) * floor;
                let target = level
                    + 0.25
                    + d.min(1.0) * bank * 0.25
                    + smoothstep(0.92, 1.12, d) * bank
                    + smoothstep(bench, bench + 0.2, d) * bank * 1.4
                    + beyond * (0.25 + 0.0035 * steep);
                // Softly the lower of the two.
                let soft = 0.6 + bank * 0.3;
                let mix = (0.5 + 0.5 * (h - target) / soft).clamp(0.0, 1.0);
                h + (target - h) * mix - soft * mix * (1.0 - mix) * 0.5
            })
            .collect();
    }

    /// Twice as fine, a little uneven so that new small streams find ways of their own.
    fn finer(&self, country: &Country) -> Self {
        let (n, old) = (self.n * 2, self.n);
        let cell = f64::from(self.cell) * 0.5;
        let height = (0..n * n)
            .into_par_iter()
            .map(|i| {
                // Bent a little on the way, for water on a grid likes to run along it and across its corners.
                let p = spot(n, cell, i);
                let aside = |seed| f64::from(country.noise(p, cell * 22.0, 2, seed)) * 3.4;
                let q = DVec2::new((i % n) as f64, (i / n) as f64);
                let from_edge = q.min(DVec2::splat(n as f64 - 1.0) - q).min_element();
                let fade = (from_edge / 40.0).min(1.0);
                let q = (q - 0.5) * 0.5 + DVec2::new(aside(81), aside(82)) * fade;
                let q = q.clamp(DVec2::ZERO, DVec2::splat(old as f64 - 1.001));
                let b = q.floor();
                let f = (q - b).as_vec2();
                let j = b.y as usize * old + b.x as usize;
                let v = |d: usize| self.height[j + d];
                let low = v(0) + (v(1) - v(0)) * f.x;
                let mean = low + (v(old) + (v(old + 1) - v(old)) * f.x - low) * f.y;
                mean + country.noise(spot(n, cell, i), cell * 9.0, 3, 71)
                    * (cell * 0.32).min(9.0) as f32
            })
            .collect();
        let mut land = Self::new(country, n, cell, self.arid, height);
        // Water comes in and goes out at the outermost of the four.
        let far = |i: u32, edge: bool| {
            let (x, y) = (i as usize % old, i as usize / old);
            let far = |v: usize| if edge && v == old - 1 { n - 1 } else { 2 * v };
            let (x, y) = (far(x), far(y));
            let inner = |v: usize| if edge { v } else { v.clamp(1, n - 2) };
            (inner(y) * n + inner(x)) as u32
        };
        land.inflow = self
            .inflow
            .iter()
            .map(|&(i, more)| (far(i, false), more))
            .collect();
        land.outlets = self.outlets.iter().map(|&i| far(i, true)).collect();
        land
    }

    /// Where water shows: see [`Piece::water`].
    fn water(&self, country: &Country) -> Vec<[f32; 4]> {
        let n = self.n;
        let m = n / COARSER;
        let cell = self.cell * COARSER as f32;
        let far = FAR * cell;
        let mut out: Vec<[f32; 4]> = (0..m * m)
            .into_par_iter()
            .map(|i| {
                let j = (i / m * n + i % m) * COARSER;
                let most = [0, 1, n, n + 1]
                    .map(|d| self.drained[j + d])
                    .into_iter()
                    .fold(0.0, f32::max);
                [far, 0.0, 0.0, most.log2()]
            })
            .collect();
        // Twice the width nature gives them, as elsewhere, so that they read from the air.
        let wide: Vec<(u32, f32)> = self
            .order
            .iter()
            .filter(|i| !self.edge(**i as usize))
            .filter_map(|&i| {
                let rain = country.at(spot(n, f64::from(self.cell), i as usize))[2];
                let flow = self.drained[i as usize] * 1e-6 * rain * 0.45 / 31.5;
                let width = 10.0 * flow.sqrt();
                (width > 1.3).then_some((i, width))
            })
            .collect();
        // Smooth the steps of the grid out of their courses.
        let mut index = std::collections::HashMap::with_capacity(wide.len());
        for (k, (i, _)) in wide.iter().enumerate() {
            index.insert(*i, k as u32);
        }
        let next: Vec<u32> = wide
            .iter()
            .map(|(i, _)| *index.get(&self.receiver[*i as usize]).unwrap_or(&u32::MAX))
            .collect();
        let mut above = vec![(u32::MAX, 0.0); wide.len()];
        for (k, &r) in next.iter().enumerate() {
            if r != u32::MAX && wide[k].1 > above[r as usize].1 {
                above[r as usize] = (k as u32, wide[k].1);
            }
        }
        let mut at: Vec<Vec2> = wide
            .iter()
            .map(|(i, _)| Vec2::new((*i as usize % n) as f32, (*i as usize / n) as f32))
            .collect();
        for _ in 0..14 {
            at = (0..at.len())
                .map(|k| match (above[k].0, next[k]) {
                    (u32::MAX, _) | (_, u32::MAX) => at[k],
                    (a, b) => at[k] * 0.4 + (at[a as usize] + at[b as usize]) * 0.3,
                })
                .collect();
        }
        for (k, &(i, width)) in wide.iter().enumerate() {
            let r = next[k];
            if r == u32::MAX {
                continue;
            }
            let (a, b) = (at[k] / COARSER as f32, at[r as usize] / COARSER as f32);
            let level = [i, wide[r as usize].0].map(|i| self.height[i as usize]);
            let widths = [width, wide[r as usize].1];
            let reach = FAR + widths[1] * 0.5 / cell;
            let low = (a.min(b) - reach).max(Vec2::ZERO);
            let high = (a.max(b) + reach).min(Vec2::splat(m as f32 - 1.0));
            for y in low.y as usize..=high.y as usize {
                for x in low.x as usize..=high.x as usize {
                    // Centres of the coarser cells lie half a fine cell in.
                    let p = Vec2::new(x as f32, y as f32) + 0.25 * (COARSER - 1) as f32;
                    let run = b - a;
                    let t = ((p - a).dot(run) / run.length_squared().max(1e-6)).clamp(0.0, 1.0);
                    let width = widths[0] + (widths[1] - widths[0]) * t;
                    let bank = (p - a - run * t).length() * cell - width * 0.5;
                    let here = &mut out[y * m + x];
                    if bank < here[0] {
                        here[0] = bank;
                        here[1] = width;
                        here[2] =
                            level[0] + (level[1] - level[0]) * t - 0.3 - (width * 0.02).min(1.2);
                    }
                }
            }
        }
        out
    }

    fn mean_step(&self) -> f32 {
        let total: f64 = (0..self.n * self.n)
            .into_par_iter()
            .filter(|i| !self.edge(*i))
            .map(|i| {
                let r = self.receiver[i] as usize;
                f64::from((self.height[i] - self.height[r]).abs() / self.run(i, r))
            })
            .sum();
        (total / (self.n * self.n) as f64) as f32
    }
}

/// Metres east and north of the middle.
fn spot(n: usize, cell: f64, i: usize) -> DVec2 {
    let half = (n as f64 - 1.0) * 0.5;
    DVec2::new((i % n) as f64 - half, (i / n) as f64 - half) * cell
}

impl Region {
    /// Wear down the country around `center`. `side` is [`SIDE`], or less for a quick look at coarser land.
    pub fn carve(maps: &Maps, center: DVec3, side: usize, seed: i32) -> Self {
        let started = Instant::now();
        let shrink = SIDE as f64 / side as f64;
        let cells_m = CELLS_M.map(|c| c * shrink);
        let long = SIDE as f64 * CELLS_M[0];
        let mut country = Country::new(maps, center, long * 1.02);
        country.luck += f64::from(seed) * 3.7;
        let rocks = layers();
        let arid = arid(country.at(DVec2::ZERO)[2]);
        // All the water does, in the unit of `wear`: wet land has had time to forget what it was, dry has not.
        let work = 26.0 - 17.0 * arid;

        let mut n = side.min(512);
        let cell = long / n as f64;
        let height = (0..n * n)
            .into_par_iter()
            .map(|i| {
                let p = spot(n, cell, i);
                let base = country.at(p)[0];
                // Dry country starts as a high plain that canyons eat into from the edge.
                let inner = 1.0 - (p.abs().max_element() / (long * 0.5)) as f32;
                let plain = 330.0 * arid * smoothstep(0.02, 0.10, inner);
                base + plain + country.noise(p, 9e3, 6, 51) * 260.0
            })
            .collect();
        let mut land = Land::new(&country, n, cell, arid, height);
        enter(maps, &country, center, &mut land);
        let mut done = 0.0;
        loop {
            // Most of the work is done where it is quick; finer land only has its smaller streams to find.
            let (rounds, share) = match side / n {
                16.. => (90, 0.75),
                8 => (45, 0.75),
                4 => (24, 0.7),
                2 => (12, 0.5),
                _ => (6, 0.25),
            };
            for _ in 0..rounds {
                land.drain();
                let step = work * share / rounds as f32;
                land.wear(&rocks, step, done);
                done += step;
            }
            land.creep(3, 0.35);
            println!(
                "{n} cells of {:.0} m: {:.0?}, mean slope {:.2}",
                land.cell,
                started.elapsed(),
                land.mean_step()
            );
            if n == side {
                break;
            }
            land = land.finer(&country);
            n *= 2;
        }
        let outer = finish(&mut land, &country);
        let inner = middle(land, &country, &rocks, cells_m[1], done);
        println!("carved in {:.0?}", started.elapsed());
        Self {
            center,
            side,
            cells_m,
            pieces: [outer, inner],
        }
    }

    /// Where it is kept.
    pub fn path(name: &str) -> PathBuf {
        PathBuf::from("build/worlds").join(format!("region-{name}.v{VERSION}.bin"))
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        let mut out = io::BufWriter::new(fs::File::create(path)?);
        out.write_all(bytemuck::cast_slice(&self.center.to_array()))?;
        out.write_all(bytemuck::cast_slice(&self.cells_m))?;
        out.write_all(&(self.side as u64).to_le_bytes())?;
        for piece in &self.pieces {
            out.write_all(bytemuck::cast_slice(&piece.height))?;
            out.write_all(bytemuck::cast_slice(&piece.water))?;
        }
        out.flush()
    }

    pub fn read(path: &Path) -> io::Result<Self> {
        let mut file = io::BufReader::new(fs::File::open(path)?);
        let mut head = [0.0_f64; 5];
        file.read_exact(bytemuck::cast_slice_mut(&mut head))?;
        let mut side = [0; 8];
        file.read_exact(&mut side)?;
        let side = u64::from_le_bytes(side) as usize;
        if side > SIDE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut pieces = [Piece::default(), Piece::default()];
        for piece in &mut pieces {
            piece.height = vec![0.0; side * side];
            file.read_exact(bytemuck::cast_slice_mut(&mut piece.height))?;
            piece.water = vec![[0.0; 4]; (side / COARSER).pow(2)];
            file.read_exact(bytemuck::cast_slice_mut(&mut piece.water))?;
        }
        Ok(Self {
            center: DVec3::new(head[0], head[1], head[2]),
            side,
            cells_m: [head[3], head[4]],
            pieces,
        })
    }
}

/// Rivers of the planet's maps that cross the edge: those that come in bring their water, and the land they
/// leave by lies as low as they do.
fn enter(maps: &Maps, country: &Country, center: DVec3, land: &mut Land) {
    let (east, north) = cube::tangent(center);
    let half = f64::from(land.cell) * (land.n as f64 - 1.0) * 0.5;
    let flat = |p: [f32; 3]| {
        let p = DVec3::from_array(p.map(f64::from));
        (p.dot(center) > 0.0).then(|| DVec2::new(p.dot(east), p.dot(north)))
    };
    let padded = Padded(maps.size);
    for reach in &maps.rivers.reaches {
        let ([a, b], levels) = reach.ends();
        let (Some(a), Some(b)) = (flat(a), flat(b)) else {
            continue;
        };
        let out = |p: DVec2| p.abs().max_element() - half;
        if (out(a) > 0.0) == (out(b) > 0.0) || out(a).min(out(b)) < -20e3 {
            continue;
        }
        let t = out(a) / (out(a) - out(b));
        let p = a + (b - a) * t;
        let cell = |v: f64| (((v + half) / f64::from(land.cell)).round() as usize).min(land.n - 1);
        let i = cell(p.y) * land.n + cell(p.x);
        let level = levels[0] + (levels[1] - levels[0]) * t as f32;
        land.height[i] = land.height[i].min(level);
        if out(a) < 0.0 {
            land.outlets.push(i as u32);
        } else {
            let d = place(center, p);
            let (face, x, y) = {
                let (face, uv) = cube::locate(d);
                padded.split(padded.on_face(face, uv))
            };
            let _ = face;
            let known = (0..9)
                .map(|k| maps.drained[padded.at(face, x + k % 3 - 1, y + k / 3 - 1)])
                .fold(0.0, f32::max);
            let (x, y) = (i % land.n, i / land.n);
            let inner = |v: usize| v.clamp(1, land.n - 2);
            let i = inner(y) * land.n + inner(x);
            land.height[i] = land.height[i].min(level);
            land.inflow.push((i as u32, (known.exp2() - 1.0) * 1e6));
        }
    }
    // However dry it is, the lowest place on the edge lets water out.
    let lowest = (0..land.n * land.n)
        .filter(|i| land.edge(*i))
        .min_by(|a, b| land.height[*a].total_cmp(&land.height[*b]));
    land.outlets.extend(lowest.map(|i| i as u32));
    let _ = country;
}

/// The last touches at the finest size: floors of valleys, banks of brooks, and the water itself.
fn finish(land: &mut Land, country: &Country) -> Piece {
    land.drain();
    land.widen(country);
    land.drain();
    land.creep(2, 0.5);
    // Brooks too small for water that shows still have a bed.
    let bed: Vec<f32> = land
        .drained
        .par_iter()
        .map(|a| {
            let a = a / 1e4;
            let shown = (6.0 / land.cell).min(1.0);
            if a < 1.0 {
                0.0
            } else {
                (0.45 * a.powf(0.32)).min(2.4) * shown
            }
        })
        .collect();
    let height = &land.height;
    let n = land.n;
    let cut: Vec<f32> = (0..n * n)
        .into_par_iter()
        .map(|i| {
            if land.edge(i) {
                return height[i];
            }
            let beside = (0..4).map(|k| bed[land.beside(i, k)]).fold(0.0, f32::max);
            height[i] - bed[i].max(beside * 0.55)
        })
        .collect();
    land.height = cut;
    let water = land.water(country);
    Piece {
        height: std::mem::take(&mut land.height),
        water,
    }
    .restored(land)
}

impl Piece {
    /// Leave a copy of the height with the land, for its middle grows out of it.
    fn restored(self, land: &mut Land) -> Self {
        land.height.clone_from(&self.height);
        self
    }
}

/// The middle of the land once more, finer.
fn middle(land: Land, country: &Country, rocks: &[f32], cell_m: f64, done: f32) -> Piece {
    let side = land.n;
    let mut n = side / 4;
    let long = side as f64 * cell_m;
    let cell = long / n as f64;
    let from_ = |p: DVec2| p / f64::from(land.cell) + (side as f64 - 1.0) * 0.5;
    let height = (0..n * n)
        .into_par_iter()
        .map(|i| {
            let q = from_(spot(n, cell, i));
            let b = q.floor();
            let f = (q - b).as_vec2();
            let j = b.y as usize * side + b.x as usize;
            let v = |d: usize| land.height[j + d];
            let low = v(0) + (v(1) - v(0)) * f.x;
            low + (v(side) + (v(side + 1) - v(side)) * f.x - low) * f.y
        })
        .collect();
    let mut inner = Land::new(country, n, cell, land.arid, height);
    // Every stream that comes in over its edge.
    let half = long * 0.5;
    let inside = |i: usize| spot(side, f64::from(land.cell), i).abs().max_element() < half;
    for &i in &land.order {
        let (i, r) = (i as usize, land.receiver[i as usize] as usize);
        if land.drained[i] > 2e3 && !inside(i) && inside(r) {
            let p = spot(side, f64::from(land.cell), r);
            let to = |v: f64| (((v + half) / cell) as usize).min(n - 1);
            let (x, y) = (to(p.x), to(p.y));
            // One cell in, for the edge itself lies still.
            let (x, y) = (x.clamp(1, n - 2), y.clamp(1, n - 2));
            inner.inflow.push(((y * n + x) as u32, land.drained[i]));
        }
    }
    drop(land);
    loop {
        for _ in 0..5 {
            inner.drain();
            inner.wear(rocks, 0.35, done);
        }
        inner.creep(4, 0.4);
        println!(
            "{n} cells of {:.0} m, mean slope {:.2}",
            inner.cell,
            inner.mean_step()
        );
        if n == side {
            break;
        }
        inner = inner.finer(country);
        n *= 2;
    }
    finish(&mut inner, country)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> (Country, Land) {
        let country = Country {
            n: 2,
            long: 1e5,
            known: vec![[300.0, 0.4, 0.8, 0.5]; 4],
            luck: 3.0,
        };
        let (n, cell) = (128, 400.0);
        let height = (0..n * n)
            .map(|i| 300.0 + country.noise(spot(n, cell, i), 9e3, 4, 1) * 90.0)
            .collect();
        let land = Land::new(&country, n, cell, 0.0, height);
        (country, land)
    }

    #[test]
    fn all_water_reaches_the_edge() {
        let (_, mut land) = small();
        let rocks = layers();
        for _ in 0..20 {
            land.drain();
            land.wear(&rocks, 0.5, 0.0);
        }
        land.drain();
        let out: f32 = (0..land.n * land.n)
            .filter(|i| land.edge(*i))
            .map(|i| land.drained[i])
            .sum();
        let all = (land.n as f32 * land.cell).powi(2);
        assert!((out / all - 1.0).abs() < 1e-3, "{out} of {all}");
        assert!(land.height.iter().all(|h| h.is_finite() && *h < 4000.0));
    }

    #[test]
    fn every_cell_comes_after_the_one_it_runs_to() {
        let (_, mut land) = small();
        land.drain();
        let mut rank = vec![0; land.n * land.n];
        for (k, i) in land.order.iter().enumerate() {
            rank[*i as usize] = k;
        }
        assert_eq!(land.order.len(), rank.len());
        for i in 0..rank.len() {
            let r = land.receiver[i] as usize;
            assert!(r == i || rank[r] < rank[i], "{i} runs to {r}");
        }
    }
}
