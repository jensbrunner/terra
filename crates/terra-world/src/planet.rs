//! One living planet, a million years at a time. It has no beginning worth telling and no end: crust,
//! water, carbon and plates are each held near what Earth has, so it keeps changing and never wears out.

use std::io;

use glam::{DVec3, Quat};
use rayon::prelude::*;

use crate::{
    climate::Climate,
    grid::Grid,
    noise,
    noise::smoothstep,
    plates::{Edge, Plates, floats_at},
    record::{Cell, Moment, Shell},
    tape::Tape,
};

/// Million years per step.
pub const STEP: f32 = 1.0;
/// Million years lived before anyone looks, so that ranges, shelves and climate belong together.
pub const YOUTH: f32 = 300.0;
/// All water to begin with, as kilometres spread evenly over the globe.
const WATER_KM: f32 = 2.62;
/// Shares of the globe held in the long run: crust as thick as a continent, and dry land.
const CRUST: f32 = 0.37;
const LAND: f32 = 0.29;

pub struct Planet {
    pub grid: Grid,
    pub now: f32,
    pub plates: Plates,
    pub climate: Climate,
    /// Metres above the sea.
    pub height: Vec<f32>,
    sea_km: f32,
    /// Water on the surface. The mantle takes it up at trenches and gives it back at ridges.
    water_km: f32,
    steps: u32,
    seed: u32,
}

/// Broad shape of a continent's interior, km: swells, basins and rifts that failed to open but left
/// a trough, which the sea enters as a gulf or fills as an inland sea.
fn country(home: DVec3, seed: u32) -> f32 {
    let bent = home + noise::warp(home * 3.1, 3, seed) * 0.35;
    let swell = 2.7 * noise::fbm(bent * 2.7, 3, seed ^ 0x51) + 1.7 * noise::fbm(home * 6.5, 4, 91);
    let trough = 1.0 - smoothstep(0.02, 0.13, noise::noise(bent * 2.9, seed ^ 0x52).abs());
    let torn = smoothstep(-0.05, 0.22, noise::noise(bent * 2.1, seed ^ 0x53));
    swell - 2.1 * trough * torn
}

/// Share of the mud in a river that comes to rest in each cell it crosses, some 90 km.
const SETTLES: f32 = 0.05;

impl Planet {
    /// A planet at the end of its youth, at time zero.
    pub fn new(seed: i32, n: usize) -> Self {
        let mut planet = Self::young(seed, n);
        while planet.now < 0.0 {
            planet.step();
        }
        planet
    }

    /// Write the planet down so that [`Planet::recall`] lives on exactly as this one would.
    pub fn save(&mut self, out: &mut dyn io::Write) -> io::Result<()> {
        let mut head = [self.grid.n as u32, self.seed];
        let mut tape = Tape::Write(out);
        tape.one(&mut head)?;
        self.tape(&mut tape)
    }

    pub fn recall(input: &mut dyn io::Read) -> io::Result<Self> {
        let mut head = [0_u32; 2];
        let mut tape = Tape::Read(input);
        tape.one(&mut head)?;
        let [n, seed] = head;
        if !(8..=512).contains(&n) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"));
        }
        let mut planet = Self::young(seed as i32, n as usize);
        planet.plates.plates.clear();
        planet.tape(&mut tape)?;
        Ok(planet)
    }

    fn tape(&mut self, tape: &mut Tape) -> io::Result<()> {
        for value in [&mut self.now, &mut self.sea_km, &mut self.water_km] {
            tape.one(value)?;
        }
        tape.one(&mut self.steps)?;
        tape.list(&mut self.height)?;
        self.climate.tape(tape)?;
        self.plates.tape(tape)?;
        if self.height.len() == self.grid.len() && self.climate.rain.len() == self.grid.len() {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"))
        }
    }

    /// Continents as they were drawn, `YOUTH` before time zero.
    pub fn young(seed: i32, n: usize) -> Self {
        let grid = Grid::new(n);
        let plates = Plates::new(&grid, seed, -YOUTH);
        let climate = Climate::new(&grid, seed);
        let height = vec![0.0; grid.len()];
        let mut planet = Self {
            grid,
            now: -YOUTH,
            plates,
            climate,
            height,
            sea_km: 0.0,
            water_km: WATER_KM,
            steps: 0,
            seed: seed as u32,
        };
        planet.level();
        planet
            .climate
            .settle(&planet.grid, STEP, &planet.height, 1.0);
        planet
    }

    pub fn step(&mut self) {
        self.now += STEP;
        self.steps += 1;
        // Arcs make less new land once much of the globe is already covered.
        let share = self.plates.total_felsic / (4.0 * std::f32::consts::PI) / 35.0;
        let growth = (0.5 + (CRUST - share) / 0.04).clamp(0.0, 1.5);
        self.plates.step(&self.grid, self.now, STEP, growth);
        if self.steps.is_multiple_of(4) {
            self.plates.rearrange(&self.grid, self.now, 4.0 * STEP);
        }
        self.plates.compose(&self.grid);
        self.level();
        self.erode();
        self.climate
            .settle(&self.grid, STEP, &self.height, self.plates.fire);
        // Slow enough that seas still flood the plains for a while and leave them again.
        let land = self.land();
        self.water_km = (self.water_km + (land - LAND) * 0.035 * STEP).clamp(1.8, 3.6);
    }

    /// Water on the surface, as kilometres spread evenly over the globe.
    pub fn water_km(&self) -> f32 {
        self.water_km
    }

    /// Share of all continental crust in the largest piece, and how many pieces hold more than a
    /// twentieth of it.
    pub fn gathered(&self) -> (f32, usize) {
        let (grid, felsic) = (&self.grid, &self.plates.felsic);
        let mut seen: Vec<bool> = felsic.iter().map(|&f| f < 20.0).collect();
        let mut sizes = Vec::new();
        let mut stack = Vec::new();
        for start in 0..grid.len() {
            if seen[start] {
                continue;
            }
            seen[start] = true;
            stack.push(start);
            let mut size = 0.0;
            while let Some(i) = stack.pop() {
                size += grid.area[i];
                for &j in &grid.next[i] {
                    if !std::mem::replace(&mut seen[j as usize], true) {
                        stack.push(j as usize);
                    }
                }
            }
            sizes.push(size);
        }
        let all: f32 = sizes.iter().sum::<f32>().max(1e-6);
        let largest = sizes.iter().copied().fold(0.0, f32::max) / all;
        (largest, sizes.iter().filter(|s| **s > 0.05 * all).count())
    }

    /// Share of the globe above the sea.
    pub fn land(&self) -> f32 {
        let dry = self.height.iter().zip(&self.grid.area);
        dry.filter(|(h, _)| **h > 0.0).map(|(_, a)| a).sum::<f32>() / (4.0 * std::f32::consts::PI)
    }

    /// Float the crust, then pour in the water that is not locked up in ice.
    fn level(&mut self) {
        let p = &self.plates;
        let (now, seed) = (self.now, self.seed);
        let turns: Vec<Quat> = (0..p.terranes.len())
            .map(|t| p.turn_of(t as u16).conjugate().as_quat())
            .collect();
        let mut bed: Vec<f32> = (0..self.grid.len())
            .into_par_iter()
            .map(|i| {
                let age = (now - p.born[i]).max(0.0);
                let mut h = floats_at(p.felsic[i], age, p.lava[i]);
                if p.edge[i] == Edge::Trench && p.felsic[i] < 8.0 {
                    h -= 1.6 * p.vigour[i].min(1.0);
                }
                // Basins and swells inside the continents, which travel with the rock.
                let solid = smoothstep(14.0, 30.0, p.felsic[i]);
                if solid > 0.0 {
                    let home = turns[p.terrane[i] as usize] * self.grid.out[i];
                    h += solid * country(home.as_dvec3(), seed);
                }
                // Folding lifts young ranges beyond what their roots carry.
                h + 1.1 * p.fold[i] * smoothstep(14.0, 32.0, p.felsic[i])
            })
            .collect();
        let globe = 4.0 * std::f32::consts::PI;
        let frozen: f32 = self
            .climate
            .ice
            .iter()
            .zip(&self.grid.area)
            .zip(&self.height)
            .filter(|(_, h)| **h > 0.0)
            .map(|((ice, a), _)| ice * 0.0009 * a)
            .sum::<f32>()
            / globe;
        let water = (self.water_km - frozen).max(0.1) * globe;
        let (mut low, mut high) = (-9.0_f32, 6.0_f32);
        for _ in 0..22 {
            let level = 0.5 * (low + high);
            let held: f32 = bed
                .iter()
                .zip(&self.grid.area)
                .map(|(b, a)| (level - b).max(0.0) * a)
                .sum();
            if held < water {
                low = level
            } else {
                high = level
            }
        }
        self.sea_km = low;
        for b in &mut bed {
            *b = (*b - self.sea_km) * 1000.0;
        }
        self.height = bed;
    }

    /// Rain wears land down and rivers carry it to the shelf; very thick crust also flows apart.
    fn erode(&mut self) {
        let grid = &self.grid;
        let (height, felsic, rain) = (&self.height, &self.plates.felsic, &self.climate.rain);
        let ice = &self.climate.ice;
        let mut load: Vec<f32> = (0..grid.len())
            .into_par_iter()
            .map(|i| {
                let km = height[i] * 0.001;
                if km <= 0.0 {
                    return 0.0;
                }
                let wear = 0.25
                    + 0.5 * rain[i].min(2.5)
                    + (ice[i] / 1500.0).min(0.8)
                    // Steep high country falls apart fastest.
                    + 0.55 * (km - 1.2).clamp(0.0, 3.0);
                (0.075 * km * wear * STEP).min(felsic[i] * 0.2)
            })
            .collect();
        let mut change: Vec<f32> = load.iter().map(|l| -l).collect();
        // Down the rivers to the sea, from the top: a little settles on the way, most at the mouth. It is
        // the way the rivers of the finer land run, so both build the same coasts.
        let mut order: Vec<u32> = (0..grid.len() as u32).collect();
        order.par_sort_unstable_by(|a, b| {
            let of = |i: &u32| height[*i as usize];
            of(b).total_cmp(&of(a)).then(a.cmp(b))
        });
        for &i in &order {
            let i = i as usize;
            if load[i] <= 0.0 {
                continue;
            }
            let low = *grid.next[i]
                .iter()
                .min_by(|a, b| height[**a as usize].total_cmp(&height[**b as usize]))
                .expect("eight neighbours") as usize;
            // Under water a shelf fills to just below the surface before mud goes over its edge.
            let room = (-height[i] * 0.001 - 0.05).max(0.0) * 0.5;
            let stays = if height[low] >= height[i] {
                load[i]
            } else if height[i] > 0.0 {
                load[i] * SETTLES
            } else {
                load[i].min(room)
            };
            change[i] += stays;
            load[low] += (load[i] - stays) * grid.area[i] / grid.area[low];
        }
        for i in 0..grid.len() {
            for &j in &grid.next[i][..4] {
                let j = j as usize;
                // Thick crust creeps into thinner, and the very thickest out over the sea floor.
                let holds = if felsic[j].min(felsic[i]) > 9.0 {
                    37.0
                } else {
                    46.0
                };
                let excess = felsic[i].max(holds) - felsic[j].max(holds);
                if excess != 0.0 {
                    let flow = excess * 0.085 * STEP * (0.012_27 / grid.step()).powi(2);
                    change[i] -= flow;
                }
            }
        }
        self.plates.weather(grid, &change);
    }

    /// What the rest of the program sees of this instant.
    pub fn moment(&self) -> Moment {
        let p = &self.plates;
        let c = &self.climate;
        let mut slot = vec![u8::MAX; p.terranes.len()];
        let mut turns = Vec::new();
        let mut names = Vec::new();
        let mut cells = Vec::with_capacity(self.grid.len());
        for i in 0..self.grid.len() {
            let t = p.terrane[i] as usize;
            if slot[t] == u8::MAX && turns.len() < 255 {
                slot[t] = turns.len() as u8;
                turns.push(p.turn_of(t as u16).as_quat());
                names.push([p.terranes[t].name, p.terranes[t].parent]);
            }
            cells.push(Cell::pack(
                self.height[i],
                [p.fold[i], c.trees[i], c.grass[i]],
                c.warmth[i],
                c.rain[i],
                c.ice[i],
                slot[t].min(turns.len() as u8 - 1),
                p.owner[i] as u8,
                p.edge[i],
                p.vigour[i],
                self.now - p.born[i],
                p.felsic[i],
                p.grain[i],
            ));
        }
        Moment {
            now: self.now,
            n: self.grid.n,
            cells,
            turns,
            names,
            shells: p
                .plates
                .iter()
                .map(|p| Shell {
                    id: p.id,
                    omega: p.omega.as_vec3(),
                    center: p.center.as_vec3(),
                    area: p.area / (4.0 * std::f32::consts::PI),
                })
                .collect(),
            carbon_ppm: c.carbon_ppm,
            mean_c: c.mean_c,
            white: c.white,
            gathered: self.gathered().0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_lives_the_same_life() {
        let life = |seed| {
            let mut p = Planet::new(seed, 20);
            for _ in 0..50 {
                p.step();
            }
            p.moment()
        };
        let (a, b, c) = (life(3), life(3), life(4));
        assert!(a.cells == b.cells);
        assert!(a.cells != c.cells);
    }

    #[test]
    fn a_planet_read_back_lives_on_the_same() {
        let mut one = Planet::young(5, 20);
        for _ in 0..121 {
            one.step();
        }
        let mut file = Vec::new();
        one.save(&mut file).unwrap();
        let mut two = Planet::recall(&mut &file[..]).unwrap();
        for _ in 0..90 {
            one.step();
            two.step();
        }
        assert!(one.moment().cells == two.moment().cells);
        assert!(Planet::recall(&mut &file[..file.len() / 2]).is_err());
    }

    #[test]
    fn a_long_life_stays_whole() {
        let mut p = Planet::young(11, 24);
        for _ in 0..1500 {
            p.step();
            assert!(p.height.iter().all(|h| h.is_finite() && h.abs() < 15_000.0));
        }
        assert!(
            (4..40).contains(&p.plates.plates.len()),
            "{} plates",
            p.plates.plates.len()
        );
        let land = p.height.iter().filter(|h| **h > 0.0).count() as f32 / p.height.len() as f32;
        assert!((0.15..0.45).contains(&land), "land {land}");
        // The sea holds all the water there is.
        let held: f32 = p
            .height
            .iter()
            .zip(&p.grid.area)
            .map(|(h, a)| (-h).max(0.0) * a)
            .sum();
        let km = held / 1000.0 / (4.0 * std::f32::consts::PI);
        assert!((km - p.water_km).abs() < 0.4, "{km} km of water");
    }
}
