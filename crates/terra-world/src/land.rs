//! The land one can stand on, as it is: rock, rubble and ice, and what the sky does to them.
//!
//! Processes change it (`ice.rs`, and the rivers that first carve it in `maps.rs`). Its maps
//! ([`Land::maps`]) are drawn from it for the graphics card and can be thrown away; the file on
//! disk is the land itself, so a changed land is still changed when one comes back to it.

use std::io;

use crate::{
    climate,
    sphere::{Cells, Padded},
    tape::Tape,
};
use rayon::prelude::*;

use crate::{
    carve::{self, Climate, Maps, Soil},
    ice::SHAPED,
    rivers,
};

/// Every field is one value per cell of [`Cells`], without gutter.
pub struct Land {
    /// Cells along a face edge.
    pub size: usize,
    /// Rock and rubble, metres above the sea of a mild age.
    pub bed: Vec<f32>,
    /// Where the crust would hold the bed if nothing wore it.
    pub(crate) rest: Vec<f32>,
    pub ice: Vec<f32>,
    /// Bed worn by ice so far, metres.
    pub worn: Vec<f32>,
    /// Rubble left lying, metres.
    pub till: Vec<f32>,
    /// How far the sea stands above that of a mild age, metres. The ice comes out of it.
    pub sea: f32,
    /// Ice that found its hollow full, metres over the cell it is in.
    pub(crate) waiting: Vec<(u32, f32)>,
    /// Yearly mean at sea level, °C.
    pub warmth: Vec<f32>,
    /// Metres a year.
    pub rain: Vec<f32>,
    pub hardness: Vec<f32>,
    /// Mountainousness, trees and grass, 0..1.
    pub relief: Vec<f32>,
    pub trees: Vec<f32>,
    pub grass: Vec<f32>,
    /// Share of the trees of a mild age that stand now.
    pub wood: Vec<f32>,
    /// How far from the equator each cell is, as a sine.
    pub(crate) slant: Vec<f32>,
    /// Ice of a mild age, as metres over a cell each.
    pub(crate) usual: Option<f64>,
    /// Cells of sea when the land was made.
    pub(crate) seas: f64,
    /// Years lived since it was carved.
    pub years: f64,
}

/// What a new land is made of; `warmth` is that of the ground, not of the sea level below it.
pub struct Start {
    pub size: usize,
    pub bed: Vec<f32>,
    pub warmth: Vec<f32>,
    pub rain: Vec<f32>,
    pub hardness: Vec<f32>,
    pub relief: Vec<f32>,
    pub trees: Vec<f32>,
    pub grass: Vec<f32>,
}

/// Two numbers from 0 to 1 that belong to a cell and a time.
fn luck(cell: u32, when: u32) -> [f32; 2] {
    let mut h = cell.wrapping_mul(0x9e37_79b9) ^ when.wrapping_mul(0x85eb_ca6b);
    [0x2c1b_3c6d_u32, 0x297a_2d39].map(|k| {
        h = (h ^ (h >> 15)).wrapping_mul(k);
        h ^= h >> 13;
        h as f32 / u32::MAX as f32
    })
}

fn slant(size: usize) -> Vec<f32> {
    let cells = Cells(size);
    (0..cells.count())
        .into_par_iter()
        .map(|i| cells.direction(i).z.abs() as f32)
        .collect()
}

impl Land {
    pub fn new(start: Start) -> Self {
        let Start {
            size,
            bed,
            warmth,
            rain,
            hardness,
            relief,
            trees,
            grass,
        } = start;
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
            relief,
            trees,
            grass,
            wood: vec![1.0; count],
            slant: slant(size),
            usual: None,
            seas: bed.par_iter().filter(|h| **h <= 0.0).count().max(1) as f64,
            years: 0.0,
            bed,
        }
    }

    /// Let `years` pass, `chill` degrees colder than a mild age.
    pub fn live(&mut self, chill: f32, years: f32) {
        self.flow_ice(chill, years, Cells(self.size).width_m() as f32);
        self.grow_woods(chill, years);
        self.years += f64::from(years);
    }

    /// Woods follow the climate within a few centuries. They burn, the more often the drier they stand,
    /// and grow again, so that old and young ones lie side by side.
    fn grow_woods(&mut self, chill: f32, years: f32) {
        let when = (self.years / 10.0) as u32;
        let warm = |mean: f32| ((mean + 5.0) / 7.0).clamp(0.05, 1.0);
        self.wood.par_iter_mut().enumerate().for_each(|(i, wood)| {
            if self.trees[i] <= 0.0 {
                return;
            }
            let mean = self.warmth[i] - climate::LAPSE * self.bed[i].max(0.0);
            let cooler = climate::chill_at(chill, self.slant[i]);
            // Cold air is dry air, too.
            let full = (warm(mean - cooler) / warm(mean) * (1.0 - 0.035 * cooler)).clamp(0.0, 1.0);
            *wood += (full - *wood) * (1.0 - (-years / 250.0).exp());
            let between = 500.0 + 1500.0 * self.rain[i].min(2.0);
            let [luck, moment] = luck(i as u32, when);
            if luck < 1.0 - (-years / between).exp() {
                let since = moment * years.min(between);
                *wood = (*wood).min(full * (1.0 - (-since / 130.0).exp()));
            }
        });
    }

    /// The maps of it as it is now: water runs over what the ice has left, hollows fill to lakes,
    /// and the rivers find their courses.
    pub fn maps(&self) -> Maps {
        let size = self.size;
        let count = self.bed.len();
        // Water runs over the ice as over the ground.
        let top: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| self.bed[i] + self.ice[i] - self.sea)
            .collect();
        let flow = carve::route(Cells(size), &top, &self.rain, false);
        let lakes: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| {
                let deep = flow.filled[i] - top[i];
                if top[i] > 0.0 && self.ice[i] < 1.0 && deep > 2.0 {
                    deep
                } else {
                    0.0
                }
            })
            .collect();
        let height: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| self.bed[i] - self.sea + lakes[i])
            .collect();
        let logs: Vec<f32> = flow
            .drained
            .par_iter()
            .zip(&height)
            .map(|(a, h)| if *h > 0.0 { (1.0 + a).log2() } else { 0.0 })
            .collect();
        let padded = Padded(size);
        let bed = padded.pad(&height);
        let rivers = rivers::trace(size, &height, &bed, &flow, &self.ice, &lakes, self.years);
        // The valleys are lower, and so warmer, than the land they were cut into.
        let warmth: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| self.warmth[i] - climate::LAPSE * height[i].max(0.0))
            .collect();
        let shaped: Vec<f32> = self
            .worn
            .par_iter()
            .map(|w| (w / SHAPED).min(1.0))
            .collect();
        let [warmth, rain, shaped, relief] =
            [&warmth, &self.rain, &shaped, &self.relief].map(|p| padded.pad(p));
        // Where woods are gone grass comes, if it is not too cold for that as well.
        let trees: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| self.trees[i] * self.wood[i])
            .collect();
        let grass: Vec<f32> = (0..count)
            .into_par_iter()
            .map(|i| (self.grass[i] + 0.8 * (self.trees[i] - trees[i])).min(1.0))
            .collect();
        let [trees, grass, ice, hardness] =
            [&trees, &grass, &self.ice, &self.hardness].map(|p| padded.pad(p));
        Maps {
            size,
            climate: (0..padded.count())
                .into_par_iter()
                .map(|i| Climate {
                    warmth: warmth[i],
                    rain: rain[i],
                    shaped: shaped[i],
                    relief: relief[i],
                })
                .collect(),
            drained: padded.pad(&logs),
            ground: (0..padded.count())
                .into_par_iter()
                .map(|i| Soil {
                    trees: trees[i],
                    grass: grass[i],
                    ice: ice[i],
                    hardness: hardness[i],
                })
                .collect(),
            height: bed,
            rivers,
        }
    }

    /// Write the land down, or read back into an empty one, by one description of it.
    fn tape(&mut self, tape: &mut Tape) -> io::Result<()> {
        let mut size = self.size as u64;
        tape.one(&mut size)?;
        self.size = size as usize;
        for field in [
            &mut self.bed,
            &mut self.rest,
            &mut self.ice,
            &mut self.worn,
            &mut self.till,
            &mut self.warmth,
            &mut self.rain,
            &mut self.hardness,
            &mut self.relief,
            &mut self.trees,
            &mut self.grass,
            &mut self.wood,
        ] {
            tape.list(field)?;
        }
        tape.one(&mut self.sea)?;
        tape.one(&mut self.seas)?;
        tape.one(&mut self.years)?;
        let mut usual = self.usual.unwrap_or(f64::NAN);
        tape.one(&mut usual)?;
        self.usual = (!usual.is_nan()).then_some(usual);
        let (mut cells, mut ice): (Vec<u32>, Vec<f32>) = self.waiting.iter().copied().unzip();
        tape.list(&mut cells)?;
        tape.list(&mut ice)?;
        self.waiting = cells.into_iter().zip(ice).collect();
        Ok(())
    }

    pub fn write(&mut self, out: &mut impl io::Write) -> io::Result<()> {
        self.tape(&mut Tape::Write(out))
    }

    pub fn read(input: &mut impl io::Read, size: usize) -> io::Result<Self> {
        let mut land = Self {
            size,
            bed: Vec::new(),
            rest: Vec::new(),
            ice: Vec::new(),
            worn: Vec::new(),
            till: Vec::new(),
            sea: 0.0,
            waiting: Vec::new(),
            warmth: Vec::new(),
            rain: Vec::new(),
            hardness: Vec::new(),
            relief: Vec::new(),
            trees: Vec::new(),
            grass: Vec::new(),
            wood: Vec::new(),
            slant: Vec::new(),
            usual: None,
            seas: 1.0,
            years: 0.0,
        };
        land.tape(&mut Tape::Read(input))?;
        let count = Cells(size).count();
        let whole = land.size == size
            && [&land.bed, &land.rest, &land.ice, &land.worn, &land.till]
                .iter()
                .chain(&[&land.warmth, &land.rain, &land.hardness, &land.relief])
                .chain(&[&land.trees, &land.grass, &land.wood])
                .all(|f| f.len() == count);
        if !whole {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a land"));
        }
        land.slant = slant(size);
        Ok(land)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    /// A warm island with a deep pit near its top.
    fn island(size: usize) -> Land {
        let cells = Cells(size);
        let pit = DVec3::new(1.0, 0.25, 0.0).normalize();
        let bed: Vec<f32> = (0..cells.count())
            .map(|i| {
                let d = cells.direction(i);
                let away = d.dot(DVec3::X).clamp(-1.0, 1.0).acos() as f32;
                if (d - pit).length() < 0.12 {
                    50.0
                } else {
                    3000.0 * (0.8 - away)
                }
            })
            .collect();
        let all = |v| vec![v; cells.count()];
        let mut land = Land::new(Start {
            size,
            warmth: all(20.0),
            rain: all(1.0),
            hardness: all(0.5),
            relief: all(0.5),
            trees: all(0.5),
            grass: all(0.5),
            bed,
        });
        land.settle_sea();
        land
    }

    /// How deep the water stands in the pit, as the maps show it.
    fn lake(land: &Land) -> f32 {
        let pit = Cells(land.size).index(DVec3::new(1.0, 0.25, 0.0).normalize());
        let (face, x, y) = Cells(land.size).split(pit);
        let at = Padded(land.size).at(face, x as isize, y as isize);
        land.maps().height[at] - land.bed[pit]
    }

    #[test]
    fn a_land_keeps_its_lakes_while_it_lives_and_on_disk() {
        let mut land = island(32);
        assert!(lake(&land) > 100.0, "{}", lake(&land));
        for _ in 0..4 {
            land.live(0.0, 500.0);
        }
        assert!(lake(&land) > 100.0, "{}", lake(&land));
        let mut bytes = Vec::new();
        land.write(&mut bytes).expect("write");
        let mut back = Land::read(&mut bytes.as_slice(), 32).expect("read");
        assert_eq!(back.bed, land.bed);
        assert_eq!(back.years, 2000.0);
        // It goes on exactly as it would have.
        land.live(5.0, 1000.0);
        back.live(5.0, 1000.0);
        assert_eq!((back.bed, back.ice), (land.bed, land.ice));
    }
}
