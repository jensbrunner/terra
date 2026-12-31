//! Eroded mountain landscapes, one for each kind of mountains, that tile in both directions.
//!
//! The maps stop at 10 km; noise below that never looks like drained land. This
//! grows a real river network with stream-power slopes and talus limits, and
//! `terrain.wgsl` lays turned copies of it over the planet, scaled by local relief.

use std::{fs, io::Write, path::Path, time::Instant};

use rayon::prelude::*;

/// Cells along one edge, and the edge of a cell in metres. Both match `terrain.wgsl`.
pub const SIZE: usize = 1024;
pub const CELL_M: f32 = 48.0;
const VERSION: u32 = 5;

/// `[height m, log2 of drained cells]` per cell.
pub type Massif = Vec<[f32; 2]>;

/// What makes one kind of mountains unlike another. All share their trunk valleys, so that where one
/// kind passes into the next the valleys run on.
pub struct Kind {
    pub name: &'static str,
    /// Steepest slope that stands, and how much it varies from rock to rock.
    talus: f32,
    grain: f32,
    /// How steep rivers run.
    steep: f32,
    /// Rounds of creep, which rounds what stands between channels.
    creep: usize,
    /// Level beds, hard and soft in turn, under a hard cap at some height.
    cap: Option<f32>,
}

/// In the order of the layers `kinds_at` in `terrain.wgsl` chooses from.
pub const KINDS: [Kind; 4] = [
    // Young and cold: horns and sharp crests.
    Kind {
        name: "alpine",
        talus: 1.0,
        grain: 1.0,
        steep: 900.0,
        creep: 5,
        cap: None,
    },
    // Worn for long ages: broad backs, wide hollows.
    Kind {
        name: "old",
        talus: 0.42,
        grain: 0.5,
        steep: 420.0,
        creep: 40,
        cap: None,
    },
    // Dry and level-bedded: tables, steps and canyons.
    Kind {
        name: "tables",
        talus: 1.0,
        grain: 0.5,
        steep: 1000.0,
        creep: 1,
        cap: Some(620.0),
    },
    // Drenched and overgrown: knife-edged ribs, close together, steep down to the stream.
    Kind {
        name: "ribs",
        talus: 1.05,
        grain: 0.25,
        steep: 520.0,
        creep: 2,
        cap: None,
    },
];

/// Thickness of a hard and a soft bed together, metres.
const BEDS_M: f32 = 210.0;

pub fn load(kind: usize) -> Massif {
    let path = Path::new("build/worlds").join(format!("massif.v{VERSION}.{kind}.bin"));
    if let Ok(bytes) = fs::read(&path)
        && bytes.len() == SIZE * SIZE * 8
    {
        return bytemuck::pod_collect_to_vec(&bytes);
    }
    let started = Instant::now();
    let massif = grow(&KINDS[kind]);
    println!(
        "{} mountains grown in {:.1?}",
        KINDS[kind].name,
        started.elapsed()
    );
    // A missing cache only costs the next start a few seconds.
    let _ = fs::create_dir_all("build/worlds");
    if let Ok(mut file) = fs::File::create(&path) {
        let _ = file.write_all(bytemuck::cast_slice(&massif));
    }
    massif
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// Gradient noise with `n` cells per period; `x` and `y` run over `0..1`.
fn noise(x: f32, y: f32, n: i32, seed: u32) -> f32 {
    let (px, py) = (x * n as f32, y * n as f32);
    let (cx, cy) = (px.floor(), py.floor());
    let (fx, fy) = (px - cx, py - cy);
    let at = |i: i32, j: i32| {
        let angle = hash(
            (cx as i32 + i).rem_euclid(n),
            (cy as i32 + j).rem_euclid(n),
            seed,
        ) * std::f32::consts::TAU;
        angle.cos() * (fx - i as f32) + angle.sin() * (fy - j as f32)
    };
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fy));
    let row = |j| at(0, j) * (1.0 - u) + at(1, j) * u;
    (row(0) * (1.0 - v) + row(1) * v) * 1.4
}

fn fbm(x: f32, y: f32, n: i32, octaves: i32, seed: u32) -> f32 {
    (0..octaves)
        .map(|o| noise(x, y, n << o, seed + o as u32) * 0.5_f32.powi(o + 1))
        .sum()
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

fn beside(n: usize, i: usize, k: usize) -> usize {
    let wrap = |a: usize, d: isize| (a as isize + d).rem_euclid(n as isize) as usize;
    wrap(i / n, AROUND[k].1) * n + wrap(i % n, AROUND[k].0)
}

fn grow(kind: &Kind) -> Massif {
    let mut n = SIZE / 8;
    let mut height: Vec<f32> = Vec::new();
    loop {
        let cell = CELL_M * (SIZE / n) as f32;
        // Trunk valleys follow the zero lines of a slow noise and are held at zero.
        let fields: Vec<[f32; 4]> = (0..n * n)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (
                    ((i % n) as f32 + 0.5) / n as f32,
                    ((i / n) as f32 + 0.5) / n as f32,
                );
                let wx = x + fbm(x, y, 5, 5, 71) * 0.10;
                let wy = y + fbm(x, y, 5, 5, 72) * 0.10;
                let trunk = noise(wx, wy, 3, 5).abs() / 3.0;
                let lift = (1.0 + 1.5 * fbm(x, y, 5, 4, 31)).clamp(0.35, 1.9);
                // Weak and strong rock down to a few hundred metres, or crests come out level.
                let grain = 1.0 + kind.grain * 0.9 * fbm(wx, wy, 56, 4, 53);
                let rock = 0.80 + kind.grain * 0.75 * fbm(wx, wy, 14, 5, 47);
                let hard = kind.talus * rock.clamp(0.5, 1.15) * grain.clamp(0.45, 1.6);
                let start = trunk * 4000.0 + fbm(x, y, 12, 6, 13) * 300.0;
                [trunk, lift, hard, start]
            })
            .collect();
        // About 250 m of flat floor either side.
        let floor = 0.0045_f32.max(0.75 / n as f32);
        let mut h: Vec<f32> = if height.is_empty() {
            fields.iter().map(|f| f[3]).collect()
        } else {
            let old = n / 2;
            (0..n * n)
                .into_par_iter()
                .map(|i| {
                    // Bilinear, plus jitter to keep channels off the axes.
                    let (x, y) = (i % n, i / n);
                    let (ax, ay) = (x / 2, y / 2);
                    let (bx, by) = (
                        (ax + if x % 2 == 0 { old - 1 } else { 1 }) % old,
                        (ay + if y % 2 == 0 { old - 1 } else { 1 }) % old,
                    );
                    let v = height[ay * old + ax] * 0.5625
                        + (height[ay * old + bx] + height[by * old + ax]) * 0.1875
                        + height[by * old + bx] * 0.0625;
                    v + hash(x as i32, y as i32, 99) * cell * 0.15
                })
                .collect()
        };
        for (h, f) in h.iter_mut().zip(&fields) {
            if f[0] < floor {
                *h = 0.0;
            }
        }
        let passes = (128 * 80 / n).max(8);
        let mut drained = vec![0.0_f32; n * n];
        for _ in 0..passes {
            let mut order: Vec<u32> = (0..(n * n) as u32).collect();
            order.par_sort_unstable_by(|a, b| h[*a as usize].total_cmp(&h[*b as usize]));
            let receiver: Vec<(u32, f32)> = (0..n * n)
                .into_par_iter()
                .map(|i| {
                    let mut best = (0.0, i as u32, 1.0);
                    for (k, (_, _, run)) in AROUND.iter().enumerate() {
                        let j = beside(n, i, k);
                        // A fixed bias per edge breaks up grid-aligned channels.
                        let bias = 0.75 + 0.5 * hash(i as i32, k as i32, 7);
                        let slope = (h[i] - h[j]) / run * bias;
                        if slope > best.0 {
                            best = (slope, j as u32, *run);
                        }
                    }
                    (best.1, best.2)
                })
                .collect();
            drained.fill(1.0);
            for &i in order.iter().rev() {
                let r = receiver[i as usize].0;
                if r != i {
                    drained[r as usize] += drained[i as usize];
                }
            }
            for &i in &order {
                let i = i as usize;
                let [trunk, lift, hard, _] = fields[i];
                if trunk < floor {
                    h[i] = 0.0;
                    continue;
                }
                let (r, run) = receiver[i];
                let mut talus = hard * cell;
                if kind.cap.is_some() {
                    // Cliffs in hard beds, aprons of rubble on soft ones.
                    let bed = (h[r as usize] / BEDS_M).fract();
                    talus *= if bed > 0.55 { 2.6 } else { 0.55 };
                }
                if r as usize != i {
                    // Steady rivers: slope falls with the root of drained area.
                    let slope = lift * kind.steep * (drained[i] * cell * cell).powf(-0.6);
                    h[i] = h[r as usize] + (slope * cell).min(talus) * run;
                } else {
                    // Pits fill until they spill.
                    let lowest = (0..8)
                        .map(|k| h[beside(n, i, k)])
                        .fold(f32::INFINITY, f32::min);
                    h[i] = h[i].max(lowest + 0.01 * cell);
                }
                for (k, (_, _, run)) in AROUND.iter().enumerate() {
                    // Uneven by direction, so slopes do not turn into eight-sided facets.
                    let uneven = 0.65 + 0.7 * hash(i as i32, k as i32, 17);
                    h[i] = h[i].min(h[beside(n, i, k)] + talus * uneven * run);
                }
                if let Some(cap) = kind.cap {
                    // Tables of two or three heights, a little uneven on top.
                    let high = cap + ((lift - 1.0) * 3.0).round() * BEDS_M;
                    h[i] = h[i].min(high.max(BEDS_M) + (hard - 0.8) * 40.0);
                }
            }
        }
        if n == SIZE {
            // Creep rounds the slopes between channels.
            for _ in 0..kind.creep {
                h = (0..n * n)
                    .into_par_iter()
                    .map(|i| {
                        let mean = (0..8).map(|k| h[beside(n, i, k)]).sum::<f32>() / 8.0;
                        let creep = 0.6 / (1.0 + drained[i] / 60.0);
                        h[i] + (mean - h[i]) * creep
                    })
                    .collect();
            }
            return h
                .iter()
                .zip(&drained)
                .map(|(h, a)| [h.max(0.0), a.log2()])
                .collect();
        }
        height = h;
        n *= 2;
    }
}

/// Hillshades of all kinds, for judging them on their own. Each goes to `massif-<kind>.png` in `folder`.
pub fn pictures(folder: &Path) {
    for (kind, k) in KINDS.iter().enumerate() {
        picture(kind, &folder.join(format!("massif-{}.png", k.name)));
    }
}

fn picture(kind: usize, path: &Path) {
    let massif = load(kind);
    let pixels: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let dx = massif[beside(SIZE, i, 0)][0] - massif[beside(SIZE, i, 2)][0];
            let dy = massif[beside(SIZE, i, 1)][0] - massif[beside(SIZE, i, 3)][0];
            let n = glam::Vec3::new(-dx, -dy, 2.0 * CELL_M).normalize();
            let light = n.dot(glam::Vec3::new(-0.5, -0.6, 0.62)).max(0.0) * 220.0 + 20.0;
            let river = ((massif[i][1] - 11.0) * 0.3).clamp(0.0, 1.0);
            [
                (light * (1.0 - river)) as u8,
                light as u8,
                (light + river * 60.0).min(255.0) as u8,
                255,
            ]
        })
        .collect();
    let top = massif.iter().map(|m| m[0]).fold(0.0, f32::max);
    let mean = massif.iter().map(|m| m[0]).sum::<f32>() / massif.len() as f32;
    println!("{}: highest {top:.0} m, mean {mean:.0} m", KINDS[kind].name);
    crate::photo::write_png(path, [SIZE as u32; 2], &pixels).expect("write picture");
}

/// Every mip level, coarsest last, box filtered.
pub fn mips(mut level: Massif) -> Vec<[f32; 2]> {
    let mut all = level.clone();
    let mut n = SIZE;
    while n > 1 {
        let half = n / 2;
        level = (0..half * half)
            .map(|i| {
                let at = (i / half) * 2 * n + (i % half) * 2;
                let [a, b, c, d] = [at, at + 1, at + n, at + n + 1].map(|j| level[j]);
                [0, 1].map(|k| (a[k] + b[k] + c[k] + d[k]) * 0.25)
            })
            .collect();
        all.extend_from_slice(&level);
        n = half;
    }
    all
}
