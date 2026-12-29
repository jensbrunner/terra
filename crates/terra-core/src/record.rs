//! A planet's life as a film: one packed picture of the world every few million years.

use std::io::{self, Read, Write};

use bytemuck::{Pod, Zeroable};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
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
    /// Million years since the planet formed.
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
}

/// A moment, deflated.
#[derive(Clone)]
pub struct Packed {
    pub now: f32,
    /// Share of land and of ice, for the timeline.
    pub land: f32,
    pub white: f32,
    pub mean_c: f32,
    bytes: Vec<u8>,
}

const PLANES: usize = size_of::<Cell>();

impl Packed {
    pub fn new(m: &Moment) -> Self {
        let raw: &[u8] = bytemuck::cast_slice(&m.cells);
        let mut planes = Vec::with_capacity(raw.len());
        for k in 0..PLANES {
            // Differences along a row are mostly tiny.
            let mut last = 0_u8;
            for v in raw[k..].iter().step_by(PLANES) {
                planes.push(v.wrapping_sub(last));
                last = *v;
            }
        }
        let mut out = DeflateEncoder::new(Vec::new(), Compression::fast());
        let head = [m.n as u32, m.turns.len() as u32, m.shells.len() as u32];
        let globals = [m.now, m.carbon_ppm, m.mean_c, m.white];
        let parts: [&[u8]; 6] = [
            bytemuck::cast_slice(&head),
            bytemuck::cast_slice(&globals),
            bytemuck::cast_slice(&m.turns),
            bytemuck::cast_slice(&m.names),
            bytemuck::cast_slice(&m.shells),
            &planes,
        ];
        for part in parts {
            out.write_all(part).expect("writing to memory cannot fail");
        }
        let land = m.cells.iter().filter(|c| c.height > 32_768).count();
        Self {
            now: m.now,
            land: land as f32 / m.cells.len() as f32,
            white: m.white,
            mean_c: m.mean_c,
            bytes: out.finish().expect("writing to memory cannot fail"),
        }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn unpack(&self) -> io::Result<Moment> {
        let mut input = DeflateDecoder::new(&self.bytes[..]);
        let mut head = [0_u32; 3];
        input.read_exact(bytemuck::cast_slice_mut(&mut head))?;
        let mut globals = [0.0_f32; 4];
        input.read_exact(bytemuck::cast_slice_mut(&mut globals))?;
        let n = head[0] as usize;
        if n > 1024 || head[1] > 256 || head[2] > 65_536 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a recorded moment",
            ));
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
        for (k, plane) in planes.chunks_exact(count).enumerate() {
            let mut last = 0_u8;
            for (to, v) in raw[k..].iter_mut().step_by(PLANES).zip(plane) {
                last = last.wrapping_add(*v);
                *to = last;
            }
        }
        let [now, carbon_ppm, mean_c, white] = globals;
        Ok(Moment {
            now,
            n,
            cells,
            turns,
            names,
            shells,
            carbon_ppm,
            mean_c,
            white,
        })
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let head = [self.now, self.land, self.white, self.mean_c];
        out.write_all(bytemuck::cast_slice(&head))?;
        out.write_all(&(self.bytes.len() as u32).to_le_bytes())?;
        out.write_all(&self.bytes)
    }

    /// The next moment of a film, or `None` at its end.
    pub fn read(input: &mut impl Read) -> io::Result<Option<Self>> {
        let mut head = [0.0_f32; 4];
        match input.read_exact(bytemuck::cast_slice_mut(&mut head)) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            other => other?,
        }
        let mut length = [0; 4];
        input.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length > 64 << 20 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a recorded moment",
            ));
        }
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes)?;
        let [now, land, white, mean_c] = head;
        Ok(Some(Self {
            now,
            land,
            white,
            mean_c,
            bytes,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::Planet;

    #[test]
    fn a_moment_survives_packing_and_a_file() {
        let mut planet = Planet::new(5, 16);
        for _ in 0..40 {
            planet.step();
        }
        let moment = planet.moment();
        let mut file = Vec::new();
        Packed::new(&moment).write(&mut file).unwrap();
        let mut input = &file[..];
        let back = Packed::read(&mut input).unwrap().unwrap().unpack().unwrap();
        assert!(back.cells == moment.cells);
        assert_eq!(back.turns, moment.turns);
        assert_eq!(back.names, moment.names);
        assert_eq!(back.shells, moment.shells);
        assert!(Packed::read(&mut input).unwrap().is_none());
    }
}
