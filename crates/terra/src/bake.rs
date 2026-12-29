//! Turns one instant of the film into the world one can land on.
//!
//! The film resolves about 10 km and knows nothing of rivers. The bake starts from the same land and
//! lets rainfall-weighted rivers cut it with an implicit stream-power solver, coarse to fine. Then
//! an ice age passes over it (`ice.rs`), and water finds its way over what that leaves.
//! Everything the GPU later adds below 10 km hangs off these drainage networks.

use std::{cmp::Reverse, collections::BinaryHeap};

use glam::DVec2;
use rayon::prelude::*;
use terra_core::{
    PLANET_RADIUS_M, climate,
    sphere::{Cells, Padded},
};

use crate::{
    film::Fields,
    ice::{Glaciers, SHAPED},
    pace,
    rivers::{self, Rivers},
};

/// Channels of [`Bake::climate`] and [`Bake::ground`] are documented at the push site.
pub struct Bake {
    /// Interior texels per face edge.
    pub size: usize,
    /// Eroded bed height in metres above sea level, with gutter. Lakes are filled to the brim.
    pub height: Vec<f32>,
    /// `[temperature °C, precipitation m/yr, how far ice has shaped it 0..1, relief 0..1]`.
    pub climate: Vec<[f32; 4]>,
    /// log2(1 + drained km²).
    pub drained: Vec<f32>,
    /// `[tree cover, grass cover, ice thickness m, rock hardness 0..1]`.
    pub ground: Vec<[f32; 4]>,
    pub rivers: Rivers,
}

impl Bake {
    /// A world of nothing but sea, to stand in until the first real one.
    pub fn blank() -> Self {
        let size = 16;
        let count = Padded(size).count();
        Self {
            size,
            height: vec![-4000.0; count],
            climate: vec![[10.0, 0.7, 0.0, 0.0]; count],
            drained: vec![0.0; count],
            ground: vec![[0.0; 4]; count],
            rivers: Rivers {
                bins: vec![0; 6 * size * size + 1],
                ..Default::default()
            },
        }
    }

    /// One number for each of its maps, to tell whether two bakes are the same.
    pub fn digests(&self, digest: fn(&[u8]) -> u64) -> [(&'static str, u64); 5] {
        let rivers = [
            digest(bytemuck::cast_slice(&self.rivers.reaches)),
            digest(bytemuck::cast_slice(&self.rivers.bins)),
            digest(bytemuck::cast_slice(&self.rivers.lists)),
        ];
        [
            ("height", digest(bytemuck::cast_slice(&self.height))),
            ("climate", digest(bytemuck::cast_slice(&self.climate))),
            ("ground", digest(bytemuck::cast_slice(&self.ground))),
            ("drained", digest(bytemuck::cast_slice(&self.drained))),
            ("rivers", digest(bytemuck::cast_slice(&rivers))),
        ]
    }

    /// Where the texel nearest to a point on a face is stored.
    pub fn index(&self, face: usize, uv: DVec2) -> usize {
        Padded(self.size).on_face(face, uv)
    }
}

/// Flow routing over filled depressions.
pub(crate) struct Flow {
    /// Land cells in ascending filled height; every receiver precedes its donors.
    pub order: Vec<u32>,
    pub receiver: Vec<u32>,
    /// Rain-weighted upstream area in km².
    pub drained: Vec<f32>,
    /// Height with every hollow full of water.
    pub filled: Vec<f32>,
}

/// Fill every hollow to its brim, one cell after the other from the coast up. Returns the filled
/// height, where the water that filled it came from, and the order it came in.
fn flood(cells: Cells, height: &[f32]) -> (Vec<f32>, Vec<u32>, Vec<u32>) {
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
            if (0..8).any(|k| height[cells.neighbor(i, k)] > 0.0) {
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
            let j = cells.neighbor(here, k);
            if !seen[j] {
                seen[j] = true;
                filled[j] = height[j].max(level + 0.02);
                receiver[j] = i;
                heap.push(Reverse((filled[j].to_bits(), j as u32)));
            }
        }
    }
    (filled, receiver, order)
}

/// Where water runs. `carved` land has been through this before: it has no hollows left, so sorting
/// it by height does what the flood would, on all threads.
fn route(cells: Cells, height: &[f32], rain: &[f32], carved: bool) -> Flow {
    let count = height.len();
    let (filled, receiver, order) = if carved {
        let mut order: Vec<u32> = (0..count as u32)
            .into_par_iter()
            .filter(|&i| height[i as usize] > 0.0)
            .collect();
        order.par_sort_unstable_by_key(|&i| (height[i as usize].to_bits(), i));
        (height.to_vec(), (0..count as u32).collect(), order)
    } else {
        flood(cells, height)
    };
    // Prefer the steepest descent over the flood parent; ascending order still holds.
    let steepest: Vec<u32> = (0..count)
        .into_par_iter()
        .map(|i| {
            if height[i] <= 0.0 {
                return i as u32;
            }
            let mut best = (0.0, receiver[i]);
            for k in 0..8 {
                let j = cells.neighbor(i, k);
                let run = if k < 4 { 1.0 } else { std::f32::consts::SQRT_2 };
                let slope = (filled[i] - filled[j].max(0.0)) / run;
                if slope > best.0 {
                    best = (slope, j as u32);
                }
            }
            best.1
        })
        .collect();
    let cell_km2 = cells.mean_km2();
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
        filled,
    }
}

pub fn bake(land: &Fields) -> Bake {
    let size = land.size;
    // What the land would look like if rivers did nothing; how hard it is; how much it rains.
    let channel = |maps: &[[f32; 4]], k: usize| -> Vec<f32> { maps.iter().map(|m| m[k]).collect() };
    let mut levels = vec![[
        land.height.clone(),
        channel(&land.ground, 3),
        channel(&land.climate, 1),
    ]];
    while levels.len() < 3 {
        let last = levels.last().expect("starts with one");
        let n = size >> (levels.len() - 1);
        let next = [0, 1, 2].map(|k: usize| Cells(n).halve(&last[k]));
        levels.push(next);
    }
    let mut height: Vec<f32> = Vec::new();
    for (level, [target, hardness, rain]) in levels.iter().enumerate().rev() {
        let n = size >> level;
        height = if height.is_empty() {
            target.clone()
        } else {
            // Keep the coarse valleys and add only the new octave of the target.
            let coarse = Cells(n / 2).resize(&height, Cells(n));
            coarse
                .par_iter()
                .zip(target)
                .map(|(c, t)| {
                    if *t <= 0.0 {
                        *t
                    } else {
                        c.max(1.0) * 0.8 + t * 0.2
                    }
                })
                .collect()
        };
        let km = (Cells(n).width_m() / 1000.0) as f32;
        // Large valleys are found on the small grid, where a pass costs next to nothing.
        for pass in 0..[4, 8, 24][level] {
            let f = route(Cells(n), &height, rain, pass > 0);
            for &i in &f.order {
                let i = i as usize;
                let r = f.receiver[i] as usize;
                let base = height[r].max(0.0);
                // Steady balance of uplift toward the target and incision toward the receiver.
                let k = 0.030 * (1.6 - 1.2 * hardness[i]);
                let cut = k * f.drained[i].sqrt() / km * 6.0;
                height[i] = ((target[i].max(2.0) + cut * base) / (1.0 + cut)).max(base + 0.05);
            }
        }
    }
    let warmth: Vec<f32> = (0..height.len())
        .into_par_iter()
        .map(|i| {
            land.climate[i][0] - climate::LAPSE * (height[i].max(0.0) - land.height[i].max(0.0))
        })
        .collect();
    let glaciers = Glaciers::new(
        size,
        height,
        &warmth,
        channel(&land.climate, 1),
        channel(&land.ground, 3),
    );
    let mut land = Country {
        glaciers,
        cover: [
            channel(&land.climate, 3),
            channel(&land.ground, 0),
            channel(&land.ground, 1),
        ],
    };
    // The last ice age, from one mild spell to the next.
    const STEPS: u32 = 40;
    for k in 0..STEPS {
        let share = (f64::from(k) + 0.5) / f64::from(STEPS);
        let years = pace::ICE_AGE / f64::from(STEPS);
        land.live(pace::chill(share) as f32, years as f32);
    }
    // Let what is left come to rest.
    for _ in 0..4 {
        land.live(0.0, 2500.0);
    }
    land.glaciers.settle_sea();
    land.draw_up()
}

/// Land that goes on living while ice comes and goes.
pub struct Country {
    glaciers: Glaciers,
    /// Relief, trees and grass, as in the maps.
    cover: [Vec<f32>; 3],
}

impl Country {
    /// Take up a carved world where it stands, in a mild age.
    pub fn of(bake: &Bake) -> Self {
        let padded = Padded(bake.size);
        let inside = |at: &(dyn Fn(usize) -> f32 + Sync)| -> Vec<f32> {
            let all: Vec<f32> = (0..padded.count()).into_par_iter().map(at).collect();
            padded.strip(&all)
        };
        let mut glaciers = Glaciers::new(
            bake.size,
            inside(&|i| bake.height[i]),
            &inside(&|i| bake.climate[i][0]),
            inside(&|i| bake.climate[i][1]),
            inside(&|i| bake.ground[i][3]),
        );
        glaciers.ice = inside(&|i| bake.ground[i][2]);
        glaciers.worn = inside(&|i| bake.climate[i][2] * SHAPED);
        glaciers.settle_sea();
        Self {
            glaciers,
            cover: [
                inside(&|i| bake.climate[i][3]),
                inside(&|i| bake.ground[i][0]),
                inside(&|i| bake.ground[i][1]),
            ],
        }
    }

    /// Let `years` pass, `chill` degrees colder than a mild age.
    pub fn live(&mut self, chill: f32, years: f32) {
        let across = PLANET_RADIUS_M * std::f64::consts::FRAC_PI_2;
        self.glaciers
            .step(chill, years, (across / self.glaciers.size as f64) as f32);
    }

    /// Its maps as they are now.
    pub fn draw_up(&self) -> Bake {
        finish(&self.glaciers, self.cover.clone())
    }

    /// The ground without ice or water, metres above the sea of a mild age.
    pub fn bed(&self) -> &[f32] {
        &self.glaciers.bed
    }

    /// How far the sea stands above that of a mild age, metres.
    pub fn sea(&self) -> f32 {
        self.glaciers.sea
    }
}

/// Let water run over the land as the ice has left it, and draw up its maps.
fn finish(land: &Glaciers, [relief, trees, grass]: [Vec<f32>; 3]) -> Bake {
    let size = land.size;
    let count = land.bed.len();
    // Water runs over the ice as over the ground.
    let top: Vec<f32> = (0..count)
        .into_par_iter()
        .map(|i| land.bed[i] + land.ice[i] - land.sea)
        .collect();
    let flow = route(Cells(size), &top, &land.rain, false);
    let lakes: Vec<f32> = (0..count)
        .into_par_iter()
        .map(|i| {
            let deep = flow.filled[i] - top[i];
            if top[i] > 0.0 && land.ice[i] < 1.0 && deep > 2.0 {
                deep
            } else {
                0.0
            }
        })
        .collect();
    let height: Vec<f32> = (0..count)
        .into_par_iter()
        .map(|i| land.bed[i] - land.sea + lakes[i])
        .collect();
    let logs: Vec<f32> = flow
        .drained
        .par_iter()
        .zip(&height)
        .map(|(a, h)| if *h > 0.0 { (1.0 + a).log2() } else { 0.0 })
        .collect();
    let bed = Padded(size).pad(&height);
    let rivers = rivers::trace(size, &height, &bed, &flow, &land.ice, &lakes);
    // The valleys are lower, and so warmer, than the land they were cut into.
    let warmth: Vec<f32> = (0..count)
        .into_par_iter()
        .map(|i| land.warmth[i] - climate::LAPSE * height[i].max(0.0))
        .collect();
    let shaped = land
        .worn
        .par_iter()
        .map(|w| (w / SHAPED).min(1.0))
        .collect();
    let join = |parts: [Vec<f32>; 4]| -> Vec<[f32; 4]> {
        let maps = parts.map(|p| Padded(size).pad(&p));
        (0..maps[0].len())
            .into_par_iter()
            .map(|i| [maps[0][i], maps[1][i], maps[2][i], maps[3][i]])
            .collect()
    };
    Bake {
        size,
        climate: join([warmth, land.rain.clone(), shaped, relief]),
        drained: Padded(size).pad(&logs),
        ground: join([trees, grass, land.ice.clone(), land.hardness.clone()]),
        height: bed,
        rivers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    /// A cone of an island with a deep pit near its top.
    fn island(size: usize) -> Vec<f32> {
        (0..6 * size * size)
            .map(|i| {
                let d = Cells(size).direction(i);
                let away = d.dot(DVec3::X).clamp(-1.0, 1.0).acos() as f32;
                let pit = (d - DVec3::new(1.0, 0.25, 0.0).normalize()).length() < 0.12;
                if pit { 50.0 } else { 3000.0 * (0.8 - away) }
            })
            .collect()
    }

    #[test]
    fn courses_run_downhill_to_the_sea() {
        let size = 64;
        let height = island(size);
        let rain = vec![1.0; height.len()];
        let flow = route(Cells(size), &height, &rain, false);
        let bed = Padded(size).pad(&height);
        let none = vec![0.0; height.len()];
        let rivers = rivers::trace(size, &height, &bed, &flow, &none, &none);
        assert!(!rivers.reaches.is_empty());
        assert!(rivers.reaches.iter().all(|r| r.falls()));
        assert_eq!(rivers.bins.len(), height.len() + 1);
        assert!(rivers.bins.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(rivers.bins[height.len()] as usize, rivers.lists.len());
    }

    #[test]
    fn water_fills_hollows_and_reaches_the_sea() {
        let size = 32;
        let height = island(size);
        let flow = route(Cells(size), &height, &vec![1.0; height.len()], false);
        assert!(flow.order.len() > 100);
        let lake = height
            .iter()
            .zip(&flow.filled)
            .any(|(h, f)| *f - *h > 100.0);
        assert!(lake, "the pit holds water");
        let mut done = vec![false; height.len()];
        for &i in &flow.order {
            let r = flow.receiver[i as usize] as usize;
            assert!(height[r] <= 0.0 || done[r], "receivers come first");
            done[i as usize] = true;
        }
        // All the rain that fell on land ends in the sea.
        let cell = Cells(size).mean_km2();
        let fell = cell * flow.order.len() as f32;
        let arrived: f32 = flow
            .order
            .iter()
            .filter(|&&i| height[flow.receiver[i as usize] as usize] <= 0.0)
            .map(|&i| flow.drained[i as usize])
            .sum();
        assert!((arrived / fell - 1.0).abs() < 1e-3, "{arrived} of {fell}");
    }
}
