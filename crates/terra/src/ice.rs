//! Glaciers: snow that outlasts the summer, flows downhill as ice, wears its bed and drops the
//! rubble where it melts.
//!
//! It runs on the grid the rivers are carved on, by the same downhill routing. Snow and melt follow
//! `terra_core::climate::snow_left`, the rule the planet's own ice sheets obey. What the ice leaves
//! behind is ground like any other: the rivers, lakes, coasts and woods of `bake.rs` follow from it.

use rayon::prelude::*;
use terra_core::climate;

use crate::bake::{direction_of, neighbor};

/// Metres one cell of ice stands above the next where it only just moves, times the distance: the
/// ice yields at about 1 bar.
const YIELD: f32 = 11.0;
/// Rock worn away for every metre the ice slides over it.
const WEAR: f32 = 1.6e-5;
/// Share of the rubble that stays as till; meltwater takes the rest to the sea.
const STAYS: f32 = 0.05;
/// Ice this much thicker than the water is deep stays on the ground.
const FLOATS: f32 = 1.12;
/// Deepest sea floor a glacier can cross, metres.
const SHELF: f32 = 500.0;
/// Years in which the crust, freed of the rock worn off it, rises most of the way back. Marks of
/// old ice ages fade while new ones are made, so ice never grinds a land flat.
const RISES: f32 = 700e3;
/// Metres of bed worn by ice that make a valley fully U-shaped.
pub const SHAPED: f32 = 60.0;

pub struct Glaciers {
    pub size: usize,
    /// Rock and rubble, metres above the sea of a mild age.
    pub bed: Vec<f32>,
    /// Where the crust would hold the bed if nothing wore it.
    rest: Vec<f32>,
    pub ice: Vec<f32>,
    /// Bed worn by ice so far, metres.
    pub worn: Vec<f32>,
    /// Rubble left lying, metres.
    pub till: Vec<f32>,
    /// How far the sea stands above that of a mild age, metres. The ice comes out of it.
    pub sea: f32,
    /// Ice that found its hollow full, metres over the cell it is in.
    waiting: Vec<(u32, f32)>,
    /// Yearly mean at sea level, and how far from the equator, as a sine.
    pub warmth: Vec<f32>,
    pub rain: Vec<f32>,
    pub hardness: Vec<f32>,
    slant: Vec<f32>,
    /// Ice of a mild age, as metres over a cell each.
    usual: Option<f64>,
    seas: f64,
}

impl Glaciers {
    /// `warmth` is that of the ground, not of the sea level below it.
    pub fn new(
        size: usize,
        bed: Vec<f32>,
        warmth: &[f32],
        rain: Vec<f32>,
        hardness: Vec<f32>,
    ) -> Self {
        let count = bed.len();
        Self {
            size,
            rest: bed.clone(),
            ice: vec![0.0; count],
            worn: vec![0.0; count],
            till: vec![0.0; count],
            sea: 0.0,
            waiting: Vec::new(),
            warmth: warmth
                .par_iter()
                .zip(&bed)
                .map(|(t, h)| t + climate::LAPSE * h.max(0.0))
                .collect(),
            rain,
            hardness,
            slant: (0..count)
                .into_par_iter()
                .map(|i| direction_of(size, i).z.abs() as f32)
                .collect(),
            usual: None,
            seas: bed.par_iter().filter(|h| **h <= 0.0).count().max(1) as f64,
            bed,
        }
    }

    /// Call the ice of this moment that of a mild age: the sea stands at zero with it.
    pub fn settle_sea(&mut self) {
        self.usual = Some(self.volume());
        self.sea = 0.0;
    }

    fn volume(&self) -> f64 {
        self.ice.par_iter().map(|h| f64::from(*h)).sum()
    }

    /// Snow less melt at the surface, metres of ice a year.
    fn balance(&self, i: usize, surface: f32, chill: f32) -> f32 {
        let air = self.warmth[i]
            - climate::LAPSE * (surface - self.sea).max(0.0)
            - climate::chill_at(chill, self.slant[i]);
        climate::snow_left(air, self.rain[i], self.slant[i])
    }

    /// Let `years` pass, `chill` degrees colder than a mild age.
    pub fn step(&mut self, chill: f32, years: f32, cell_m: f32) {
        let count = self.bed.len();
        let size = self.size;
        // Ice stands where it stood, reaches where it can flow, and starts where snow stays.
        let mut order: Vec<u32> = (0..count as u32)
            .into_par_iter()
            .filter(|&i| {
                let i = i as usize;
                let floor = self.bed[i];
                self.ice[i] > 0.0 || floor > self.sea && self.balance(i, floor, chill) > 0.0
            })
            .collect();
        let mut near = vec![false; count];
        for &i in &order {
            near[i as usize] = true;
        }
        let mut edge = 0;
        for _ in 0..(years / 700.0).ceil().clamp(1.0, 4.0) as usize {
            let end = order.len();
            for at in edge..end {
                for k in 0..8 {
                    let j = neighbor(size, order[at] as usize, k);
                    if !near[j] && self.bed[j] > self.sea - SHELF {
                        near[j] = true;
                        order.push(j as u32);
                    }
                }
            }
            edge = end;
        }
        let surface: Vec<f32> = self
            .bed
            .par_iter()
            .zip(&self.ice)
            .map(|(b, h)| (b + h).max(self.sea))
            .collect();
        order.par_sort_unstable_by(|a, b| {
            surface[*b as usize]
                .total_cmp(&surface[*a as usize])
                .then(a.cmp(b))
        });
        // Where the ice of each cell goes, how far that is, and its snow or melt.
        let plan: Vec<(u32, f32, f32)> = order
            .par_iter()
            .map(|&i| {
                let i = i as usize;
                // In a hollow this ends up as the lowest way out.
                let mut best = (f32::NEG_INFINITY, i, 1.0_f32);
                for k in 0..8 {
                    let j = neighbor(size, i, k);
                    let run = if k < 4 { 1.0 } else { std::f32::consts::SQRT_2 };
                    let slope = (surface[i] - surface[j]) / run;
                    if slope > best.0 {
                        best = (slope, j, run);
                    }
                }
                let gain = self.balance(i, surface[i], chill) * years;
                (best.1 as u32, best.2, gain)
            })
            .collect();
        // From the margin up: how thick ice must be to move on. It yields once thickness times slope
        // is enough, so it is thin on steep ground and rises to a dome on flat.
        let mut level = surface.clone();
        let mut limit = vec![0.0_f32; order.len()];
        for (at, (&i, &(next, run, gain))) in order.iter().zip(&plan).enumerate().rev() {
            let (i, next) = (i as usize, next as usize);
            let thick = if surface[next] < surface[i] {
                let drop = self.bed[i] - level[next];
                (-drop + (drop * drop + 4.0 * YIELD * cell_m * run).sqrt()) * 0.5
            } else {
                // A hollow fills to its brim.
                (surface[next] - self.bed[i] + 30.0).max(0.0)
            };
            limit[at] = thick;
            level[i] = (self.bed[i] + thick.min(self.ice[i] + gain.max(0.0) + 300.0)).max(self.sea);
        }
        // From the top down: what a cell cannot hold moves on, and carries its rubble along.
        let mut moving = vec![0.0_f32; count];
        let mut rubble = vec![0.0_f32; count];
        for (i, ice) in self.waiting.drain(..) {
            moving[i as usize] += ice;
        }
        for ((&i, &(next, _, gain)), &holds) in order.iter().zip(&plan).zip(&limit) {
            let (i, next) = (i as usize, next as usize);
            let supply = self.ice[i] + moving[i];
            let left = (supply + gain).max(0.0);
            let mut stays = left.min(holds);
            let mut leaves = left - stays;
            // The sea lifts thin ice off its bed and breaks it up.
            let deep = self.sea - self.bed[i];
            if deep > 0.0 && stays < deep * FLOATS {
                stays = 0.0;
                leaves = 0.0;
            }
            let mut load = rubble[i];
            if leaves > 0.0 {
                let speed = leaves * cell_m / (stays.max(20.0) * years);
                let soft = 1.6 - 1.2 * self.hardness[i];
                // In deep cold it is frozen to its bed and hardly slides.
                let air = self.warmth[i]
                    - climate::LAPSE * (self.bed[i] + stays - self.sea).max(0.0)
                    - climate::chill_at(chill, self.slant[i]);
                let slides = ((air + 26.0) / 14.0).clamp(0.05, 1.0);
                let wear = (WEAR * speed.min(500.0) * slides * soft * years).min(20.0);
                let mut floor = self.bed[i] - wear;
                // The sea fills what lies below it only where it can get in.
                if floor <= 0.0
                    && self.bed[i] > 0.0
                    && !(0..8).any(|k| self.bed[neighbor(size, i, k)] <= 0.0)
                {
                    floor = self.bed[i].min(1.0);
                }
                let wear = self.bed[i] - floor;
                self.bed[i] = floor;
                self.till[i] = (self.till[i] - wear).max(0.0);
                self.worn[i] += wear;
                load += wear;
            }
            if load > 0.0 {
                // Rubble drops out with the ice that melts around it.
                let melted = if supply > 0.0 {
                    (-gain / supply).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let drops = (load * melted * STAYS)
                    .min((90.0 - self.till[i]).max(0.0))
                    .min(if stays > 0.0 { 6.0 } else { 40.0 });
                self.bed[i] += drops;
                self.till[i] += drops;
                if leaves > 0.0 {
                    rubble[next] += load * (1.0 - melted);
                }
            }
            self.ice[i] = stays;
            if surface[next] < surface[i] {
                moving[next] += leaves;
            } else {
                // The hollow is full now; the rest finds its way out next time.
                self.waiting.push((i as u32, leaves));
            }
        }
        let share = years / RISES;
        self.bed
            .par_iter_mut()
            .zip(&mut self.worn)
            .zip(&mut self.till)
            .zip(&self.rest)
            .filter(|(((_, worn), till), _)| **worn > 0.0 || **till > 0.0)
            .for_each(|(((bed, worn), till), rest)| {
                *bed += (rest - *bed) * share;
                *worn -= *worn * share;
                *till -= *till * share;
            });
        if let Some(usual) = self.usual {
            self.sea = (-(self.volume() - usual) * 0.9 / self.seas).clamp(-160.0, 40.0) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cold ridge across a warm plain, with sea on one side of it.
    fn world() -> (usize, Glaciers) {
        let size = 32;
        let count = 6 * size * size;
        let bed: Vec<f32> = (0..count)
            .map(|i| {
                let d = direction_of(size, i);
                if d.z < -0.2 {
                    return -900.0;
                }
                (2600.0 - 5200.0 * (d.z - 0.45).abs() as f32).max(20.0) + (d.x * 90.0) as f32
            })
            .map(|h: f32| if h < 0.0 { h } else { h.max(5.0) })
            .collect();
        let warmth: Vec<f32> = bed
            .iter()
            .map(|h| 14.0 - climate::LAPSE * h.max(0.0))
            .collect();
        (
            size,
            Glaciers::new(size, bed, &warmth, vec![1.0; count], vec![0.5; count]),
        )
    }

    #[test]
    fn ice_comes_and_goes_and_leaves_its_marks() {
        let (_, mut world) = world();
        world.settle_sea();
        let before = world.bed.clone();
        for _ in 0..40 {
            world.step(14.0, 1000.0, 40e3);
        }
        assert!(world.volume() > 0.0);
        assert!(
            world.sea < 0.0,
            "the ice comes out of the sea: {}",
            world.sea
        );
        for _ in 0..60 {
            world.step(-6.0, 1000.0, 40e3);
        }
        assert!(
            world.volume() < 1.0,
            "warmth melts it all: {}",
            world.volume()
        );
        let deeper = before.iter().zip(&world.bed).any(|(a, b)| a - b > 20.0);
        let higher = before.iter().zip(&world.bed).any(|(a, b)| b - a > 1.0);
        assert!(deeper && higher, "valleys are deeper, moraines stand");
        assert!(world.bed.iter().all(|h| h.is_finite()));
    }

    #[test]
    fn a_hundred_ice_ages_do_not_grind_the_land_away() {
        let (_, mut world) = world();
        world.settle_sea();
        let mean = |bed: &[f32]| {
            let land: Vec<f32> = bed.iter().copied().filter(|h| *h > 0.0).collect();
            (land.len(), land.iter().sum::<f32>() / land.len() as f32)
        };
        let (cells, height) = mean(&world.bed);
        for k in 0..2000 {
            let chill = crate::pace::chill(f64::from(k) / 20.0) as f32;
            world.step(chill * 1.5, 5000.0, 40e3);
        }
        let (now, still) = mean(&world.bed);
        assert!(now as f32 > cells as f32 * 0.97, "{cells} {now}");
        assert!(still > height * 0.85, "{height} {still}");
    }
}
