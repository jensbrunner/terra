//! What the simulation shows of itself: one compact picture of the world every few million years.

use std::io::{self, Read, Write};

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};

use crate::plates::Edge;

/// One cell, as the shaders read it. Bytes, so that neighbours differ little and pack well.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct Cell {
    /// Metres above the sea, offset by 32768.
    pub height: u16,
    pub fold: u8,
    /// Two steps a degree, from -64 °C.
    pub warmth: u8,
    /// 32 steps a metre a year.
    pub rain: u8,
    pub trees: u8,
    pub grass: u8,
    /// Square root of metres, four steps a unit.
    pub ice: u8,
    pub terrane: u8,
    pub plate: u8,
    /// Kind of edge times 32, plus how hard it works.
    pub edge: u8,
    /// Sea floor: age in million years. Continent: 255.
    pub age: u8,
    /// Which way folds run: twice the angle from east toward north, cosine and sine, around 128.
    pub grain: [u8; 2],
    pub spare: [u8; 2],
}

impl Cell {
    #[allow(clippy::too_many_arguments, reason = "one argument per packed field")]
    pub fn pack(
        height: f32,
        [fold, trees, grass]: [f32; 3],
        warmth: f32,
        rain: f32,
        ice: f32,
        terrane: u8,
        plate: u8,
        edge: Edge,
        vigour: f32,
        age: f32,
        felsic: f32,
        grain: [f32; 2],
    ) -> Self {
        let byte = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u8;
        Self {
            height: (height + 32_768.5).clamp(0.0, 65_535.0) as u16,
            fold: byte(fold * 255.0),
            warmth: byte((warmth + 64.0) * 2.0),
            rain: byte(rain * 32.0),
            trees: byte(trees * 255.0),
            grass: byte(grass * 255.0),
            ice: byte(ice.max(0.0).sqrt() * 4.0),
            terrane,
            plate,
            edge: edge as u8 * 32 + (vigour.clamp(0.0, 1.0) * 31.0) as u8,
            age: if felsic >= crate::plates::BUOYANT {
                255
            } else {
                byte(age.min(250.0))
            },
            grain: grain.map(|g| byte(128.0 + g * 127.0)),
            spare: [0; 2],
        }
    }

    /// Kind of plate edge here, if any, as [`Edge`] numbers them.
    pub fn edge_kind(self) -> u8 {
        self.edge / 32
    }
    pub fn height_m(self) -> f32 {
        f32::from(self.height) - 32_768.0
    }
    pub fn warmth_c(self) -> f32 {
        f32::from(self.warmth) * 0.5 - 64.0
    }
    pub fn rain_m(self) -> f32 {
        f32::from(self.rain) / 32.0
    }
    pub fn ice_m(self) -> f32 {
        (f32::from(self.ice) / 4.0).powi(2)
    }
}

/// A plate as a whole.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Shell {
    pub omega: Vec3,
    pub id: u32,
    pub center: Vec3,
    /// Share of the globe.
    pub area: f32,
}

#[derive(Clone, Debug)]
pub struct Moment {
    /// Million years since the planet was first seen.
    pub now: f32,
    pub n: usize,
    pub cells: Vec<Cell>,
    /// How far each terrane has turned since it formed; [`Cell::terrane`] points here.
    pub turns: Vec<Quat>,
    /// Name and parent of each terrane, to follow it from one moment to the next.
    pub names: Vec<[u32; 2]>,
    /// [`Cell::plate`] points here.
    pub shells: Vec<Shell>,
    pub carbon_ppm: f32,
    pub mean_c: f32,
    pub white: f32,
    /// Share of all continental crust that hangs together in one piece.
    pub gathered: f32,
}

const PLANES: usize = size_of::<Cell>();

impl Moment {
    /// Write it down in an order that packs well: byte by byte, as differences along rows.
    pub fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        let head = [self.n, self.turns.len(), self.shells.len()].map(|v| v as u32);
        out.write_all(bytemuck::cast_slice(&head))?;
        let globals = [
            self.now,
            self.carbon_ppm,
            self.mean_c,
            self.white,
            self.gathered,
        ];
        out.write_all(bytemuck::cast_slice(&globals))?;
        out.write_all(bytemuck::cast_slice(&self.turns))?;
        out.write_all(bytemuck::cast_slice(&self.names))?;
        out.write_all(bytemuck::cast_slice(&self.shells))?;
        let raw: &[u8] = bytemuck::cast_slice(&self.cells);
        let mut planes = Vec::with_capacity(raw.len());
        for k in 0..PLANES {
            let mut last = 0_u8;
            for v in raw[k..].iter().step_by(PLANES) {
                planes.push(v.wrapping_sub(last));
                last = *v;
            }
        }
        out.write_all(&planes)
    }

    pub fn read(input: &mut dyn Read) -> io::Result<Self> {
        let mut head = [0_u32; 3];
        input.read_exact(bytemuck::cast_slice_mut(&mut head))?;
        let mut globals = [0.0_f32; 5];
        input.read_exact(bytemuck::cast_slice_mut(&mut globals))?;
        let n = head[0] as usize;
        if n > 1024 || head[1] > 256 || head[2] > 256 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a moment"));
        }
        let mut turns = vec![Quat::IDENTITY; head[1] as usize];
        input.read_exact(bytemuck::cast_slice_mut(&mut turns))?;
        let mut names = vec![[0_u32; 2]; head[1] as usize];
        input.read_exact(bytemuck::cast_slice_mut(&mut names))?;
        let mut shells = vec![Shell::zeroed(); head[2] as usize];
        input.read_exact(bytemuck::cast_slice_mut(&mut shells))?;
        let count = 6 * n * n;
        let mut planes = vec![0_u8; count * PLANES];
        input.read_exact(&mut planes)?;
        let mut cells = vec![Cell::default(); count];
        let raw: &mut [u8] = bytemuck::cast_slice_mut(&mut cells);
        for (k, plane) in planes.chunks_exact(count.max(1)).enumerate() {
            let mut last = 0_u8;
            for (to, v) in raw[k..].iter_mut().step_by(PLANES).zip(plane) {
                last = last.wrapping_add(*v);
                *to = last;
            }
        }
        // Whoever draws this looks these up without asking again.
        let sound = cells
            .iter()
            .all(|c| usize::from(c.terrane) < turns.len() && usize::from(c.plate) < shells.len());
        if !sound {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a moment"));
        }
        let [now, carbon_ppm, mean_c, white, gathered] = globals;
        Ok(Self {
            now,
            n,
            cells,
            turns,
            names,
            shells,
            carbon_ppm,
            mean_c,
            white,
            gathered,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::Planet;

    #[test]
    fn a_moment_survives_being_written_down() {
        let mut planet = Planet::young(5, 16);
        for _ in 0..40 {
            planet.step();
        }
        let moment = planet.moment();
        let mut file = Vec::new();
        moment.write(&mut file).unwrap();
        let mut input = &file[..];
        let back = Moment::read(&mut input).unwrap();
        assert!(back.cells == moment.cells);
        assert_eq!(back.turns, moment.turns);
        assert_eq!(back.names, moment.names);
        assert_eq!(back.shells, moment.shells);
        assert_eq!(back.gathered, moment.gathered);
        assert!(input.is_empty());
        assert!(Moment::read(&mut &file[..file.len() - 1]).is_err());
    }
}
