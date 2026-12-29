//! Turns one instant of the globe into the world one can land on.
//!
//! The globe resolves about 10 km and knows nothing of rivers. It starts from the same land and
//! lets rainfall-weighted rivers cut it with an implicit stream-power solver, coarse to fine. Then
//! an ice age passes over it (`ice.rs`), and water finds its way over what that leaves.
//! Everything the GPU later adds below 10 km hangs off these drainage networks.

use std::{cmp::Reverse, collections::BinaryHeap};

use crate::{
    climate,
    sphere::{Cells, Padded},
};
use glam::DVec2;
use rayon::prelude::*;

use crate::{
    land::{Land, Start},
    rivers::Rivers,
};

/// Texels along a cube face edge of the maps a land is carved at.
pub const SIZE: usize = 1024;

/// Interior texels of the target land, before rivers cut it.
pub struct Fields {
    pub size: usize,
    pub height: Vec<f32>,
    pub climate: Vec<Climate>,
    pub ground: Vec<Soil>,
}

/// A texel of the climate map; `Climate` in `maps.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Climate {
    /// Mean temperature of the ground in °C.
    pub warmth: f32,
    /// Precipitation in m a year.
    pub rain: f32,
    /// How far ice has shaped it, 0..1.
    pub shaped: f32,
    /// 0..1.
    pub relief: f32,
}

/// A texel of the ground map; `Soil` in `maps.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Soil {
    /// Cover, 0..1.
    pub trees: f32,
    /// Cover, 0..1.
    pub grass: f32,
    /// Thickness in m.
    pub ice: f32,
    /// Of the rock, 0..1.
    pub hardness: f32,
}

pub struct Maps {
    /// Interior texels per face edge.
    pub size: usize,
    /// Eroded bed height in metres above sea level, with gutter. Lakes are filled to the brim.
    pub height: Vec<f32>,
    pub climate: Vec<Climate>,
    /// log2(1 + drained km²).
    pub drained: Vec<f32>,
    pub ground: Vec<Soil>,
    pub rivers: Rivers,
}

impl Maps {
    /// A world of nothing but sea, to stand in until the first real one.
    pub fn blank() -> Self {
        let size = 16;
        let count = Padded(size).count();
        Self {
            size,
            height: vec![-4000.0; count],
            // Warm at the waist, cold at the poles, and dry in between, for the weather over the globe.
            climate: (0..count)
                .map(|i| {
                    let (face, x, y) = Padded(size).split(i);
                    let high = Cells(size).direction_at(face, x, y).z.abs() as f32;
                    Climate {
                        warmth: 28.0 - 48.0 * high.powi(2),
                        rain: 0.4 + 1.6 * (high * 5.0).cos().max(0.0) * (1.0 - high * 0.4),
                        ..Default::default()
                    }
                })
                .collect(),
            drained: vec![0.0; count],
            ground: vec![Soil::default(); count],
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
pub(crate) fn route(cells: Cells, height: &[f32], rain: &[f32], carved: bool) -> Flow {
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

pub fn carve(land: &Fields) -> Land {
    let size = land.size;
    // What the land would look like if rivers did nothing; how hard it is; how much it rains.
    let climate_map =
        |of: fn(&Climate) -> f32| -> Vec<f32> { land.climate.iter().map(of).collect() };
    let soil_map = |of: fn(&Soil) -> f32| -> Vec<f32> { land.ground.iter().map(of).collect() };
    let mut levels = vec![[
        land.height.clone(),
        soil_map(|s| s.hardness),
        climate_map(|c| c.rain),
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
            land.climate[i].warmth - climate::LAPSE * (height[i].max(0.0) - land.height[i].max(0.0))
        })
        .collect();
    let mut land = Land::new(Start {
        size,
        bed: height,
        warmth,
        rain: climate_map(|c| c.rain),
        hardness: soil_map(|s| s.hardness),
        relief: climate_map(|c| c.relief),
        trees: soil_map(|s| s.trees),
        grass: soil_map(|s| s.grass),
    });
    // The last ice age, from one mild spell to the next.
    const STEPS: u32 = 40;
    for k in 0..STEPS {
        let share = (f64::from(k) + 0.5) / f64::from(STEPS);
        let years = climate::ICE_AGE / f64::from(STEPS);
        land.live(climate::chill(share) as f32, years as f32);
    }
    // Let what is left come to rest.
    for _ in 0..4 {
        land.live(0.0, 2500.0);
    }
    land.settle_sea();
    land.years = 0.0;
    land
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rivers;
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
