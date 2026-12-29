//! Plates: rigid shells of crust that turn about poles, pulled by the slabs they lose.
//!
//! Each plate keeps its crust on its own copy of the grid and only ever changes its rotation, so
//! moving never blurs anything. The world grid is a view: the top plate over each cell. Whatever
//! passes between plates goes through smooth fields on the world grid.

use std::io;

use bytemuck::{Pod, Zeroable};
use glam::{DQuat, DVec3, Mat3, Vec3};
use rayon::prelude::*;

use crate::{cube, grid::Grid, noise, tape::Tape};

/// Felsic crust thicker than this floats and cannot be subducted, km.
pub const BUOYANT: f32 = 13.0;
const NOBODY: u16 = u16::MAX;
/// Pieces of crust that may keep a landscape of their own. The smallest beyond that lose theirs.
const TERRANES: usize = 150;

#[derive(Clone, Copy, Debug, Default)]
pub struct Crust {
    pub here: bool,
    /// Light continental rock, km.
    pub felsic: f32,
    /// When the sea floor froze, million years.
    pub born: f32,
    /// How freshly folded, 0 plain to 1 young range.
    pub fold: f32,
    /// Lava piled up by a hot spot, km.
    pub lava: f32,
    /// Which way its folds run: twice the angle from east toward north, as cosine and sine, in the
    /// frame of its plate. Its length says how sure that is.
    pub grain: [f32; 2],
    /// How long another plate has lain on top, million years.
    pub under: f32,
    /// Index into [`Plates::terranes`].
    pub terrane: u16,
}

/// Crust that has moved as one piece since it formed. Landscape detail hangs on this, so it
/// survives when plates merge or split.
#[derive(Clone, Copy, Debug)]
pub struct Terrane {
    /// Never used again for another one.
    pub name: u32,
    /// What it was part of before a rift, or itself.
    pub parent: u32,
    pub plate: u32,
    pub offset: DQuat,
}

pub struct Plate {
    pub id: u32,
    pub rotation: DQuat,
    /// Radians per million years.
    pub omega: DVec3,
    pub born: f32,
    pub crust: Vec<Crust>,
    pub center: DVec3,
    /// Cosine of the angle from the centre to the farthest crust.
    reach: f32,
    pub area: f32,
    pub land: f32,
    /// Mean age of its sea floor, slowly followed so that who sinks does not flicker.
    age: f32,
    home: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Edge {
    #[default]
    None,
    Ridge,
    Trench,
    Collision,
    Slide,
}

/// A place where the mantle rises (or sinks, if negative) and drags plates along.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Swell {
    at: Vec3,
    strength: f32,
    born: f32,
    life: f32,
}

impl From<u8> for Edge {
    fn from(kind: u8) -> Self {
        [
            Self::None,
            Self::Ridge,
            Self::Trench,
            Self::Collision,
            Self::Slide,
        ]
        .get(usize::from(kind))
        .copied()
        .unwrap_or_default()
    }
}

/// What a plate's own copy of the grid holds at one cell, for writing down.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Written {
    cell: u32,
    terrane: u32,
    /// Felsic, born, fold, lava, under and the two of the grain.
    values: [f32; 7],
}

impl Plate {
    fn empty(cells: usize) -> Self {
        Self {
            id: 0,
            rotation: DQuat::IDENTITY,
            omega: DVec3::ZERO,
            born: 0.0,
            crust: vec![Crust::default(); cells],
            center: DVec3::Z,
            reach: 0.0,
            area: 0.0,
            land: 0.0,
            age: 0.0,
            home: 0,
        }
    }

    fn tape(&mut self, tape: &mut Tape) -> io::Result<()> {
        tape.one(&mut self.id)?;
        tape.one(&mut self.rotation)?;
        tape.one(&mut self.omega)?;
        tape.one(&mut self.center)?;
        tape.one(&mut self.home)?;
        for value in [
            &mut self.born,
            &mut self.reach,
            &mut self.area,
            &mut self.land,
            &mut self.age,
        ] {
            tape.one(value)?;
        }
        let here = self.crust.iter().enumerate().filter(|(_, c)| c.here);
        let mut written: Vec<Written> = here
            .map(|(l, c)| Written {
                cell: l as u32,
                terrane: u32::from(c.terrane),
                values: [
                    c.felsic, c.born, c.fold, c.lava, c.under, c.grain[0], c.grain[1],
                ],
            })
            .collect();
        tape.list(&mut written)?;
        for w in written {
            let Some(c) = self.crust.get_mut(w.cell as usize) else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"));
            };
            let [felsic, born, fold, lava, under, gx, gy] = w.values;
            *c = Crust {
                here: true,
                felsic,
                born,
                fold,
                lava,
                under,
                grain: [gx, gy],
                terrane: w.terrane as u16,
            };
        }
        Ok(())
    }
}

/// A continent being pulled apart along a line, before the two halves are plates of their own.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Rift {
    plate: u32,
    salt: u32,
    born: f32,
    /// In the frame of the plate.
    normal: Vec3,
}

/// Million years from the first crack to an ocean.
const TEARING: f32 = 26.0;

impl Rift {
    /// Signed distance from the ragged line of the rift, about radians.
    fn side(&self, d: Vec3) -> f32 {
        d.dot(self.normal) + noise::fbm(d.as_dvec3() * 2.6, 6, self.salt) * 0.42
    }
}

/// The same grain seen from a frame turned by `turn`.
fn turned_grain(grain: [f32; 2], at: Vec3, turn: &Mat3) -> [f32; 2] {
    let size = grain[0].hypot(grain[1]);
    if size < 1e-3 {
        return [0.0; 2];
    }
    let (s, c) = (0.5 * grain[1].atan2(grain[0])).sin_cos();
    let (east, north) = cube::tangent(at.as_dvec3());
    let axis = *turn * (east.as_vec3() * c + north.as_vec3() * s);
    let (east, north) = cube::tangent((*turn * at).as_dvec3());
    let (s, c) = (2.0 * axis.dot(north.as_vec3()).atan2(axis.dot(east.as_vec3()))).sin_cos();
    [c * size, s * size]
}

pub struct Plates {
    pub plates: Vec<Plate>,
    pub terranes: Vec<Terrane>,
    pub owner: Vec<u16>,
    local: Vec<u32>,
    pub edge: Vec<Edge>,
    /// How hard the edge works, 0..1.
    pub vigour: Vec<f32>,
    pub felsic: Vec<f32>,
    pub born: Vec<f32>,
    pub fold: Vec<f32>,
    pub lava: Vec<f32>,
    pub grain: Vec<[f32; 2]>,
    pub terrane: Vec<u16>,
    swells: Vec<Swell>,
    rifts: Vec<Rift>,
    plumes: Vec<Vec3>,
    flow: Vec<Vec3>,
    next_id: u32,
    next_name: u32,
    now: f32,
    random: Random,
    pub total_felsic: f32,
    /// Rate at which arcs and ridges bring up gas; about 1 today.
    pub fire: f32,
}

/// SplitMix64: small, fast, and the same everywhere.
#[repr(transparent)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: i32) -> Self {
        Self(seed as u64 ^ 0x5851_f42d_4c95_7f2d)
    }

    pub fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1_u64 << 24) as f32
    }

    pub fn direction(&mut self) -> Vec3 {
        let z = self.unit() * 2.0 - 1.0;
        let a = self.unit() * std::f32::consts::TAU;
        let r = (1.0 - z * z).sqrt();
        Vec3::new(r * a.cos(), r * a.sin(), z)
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Height in km of crust floating on the mantle, before any water is poured on.
pub fn floats_at(felsic: f32, age: f32, lava: f32) -> f32 {
    let floor = -2.55 - 0.34 * age.clamp(0.0, 95.0).sqrt();
    let excess = felsic - 35.0;
    let land = 0.45
        + if excess > 0.0 {
            0.15 * excess
        } else {
            0.17 * excess
        };
    let s = smoothstep(3.0, BUOYANT, felsic);
    floor + (land - floor) * s + lava
}

/// Thickness of light rock for a planet's first continents: ragged blocks around a few old cores,
/// covering as much of the globe as Earth's do.
fn continents(grid: &Grid, random: &mut Random, seed: u32) -> Vec<f32> {
    let cores: Vec<(Vec3, f32)> = (0..7)
        .map(|_| (random.direction(), 0.55 + 0.45 * random.unit()))
        .collect();
    let score: Vec<f32> = grid
        .out
        .par_iter()
        .map(|d| {
            let near = cores
                .iter()
                .map(|(at, size)| size - d.distance(*at))
                .fold(f32::NEG_INFINITY, f32::max);
            near + 0.9 * noise::fbm(d.as_dvec3() * 1.9, 6, seed ^ 0x21)
        })
        .collect();
    let mut order: Vec<usize> = (0..grid.len()).collect();
    order.sort_by(|&a, &b| score[b].total_cmp(&score[a]));
    let mut left = 0.38 * 4.0 * std::f32::consts::PI;
    let mut shore = 0.0;
    for i in order {
        left -= grid.area[i];
        shore = score[i];
        if left < 0.0 {
            break;
        }
    }
    score
        .iter()
        .map(|s| 38.0 * smoothstep(shore - 0.07, shore + 0.07, *s))
        .collect()
}

fn matrix(q: DQuat) -> Mat3 {
    Mat3::from_quat(q.as_quat())
}

impl Plates {
    /// Continents and sea floor of mixed ages, already broken into plates, at the time `now`.
    pub fn new(grid: &Grid, seed: i32, now: f32) -> Self {
        let mut random = Random::new(seed);
        let count = 14;
        let mut seeds: Vec<(Vec3, f32)> = Vec::new();
        while seeds.len() < count {
            let d = random.direction();
            if seeds.iter().all(|s| s.0.dot(d) < 0.80) {
                seeds.push((d, random.unit() * 0.25));
            }
        }
        let wild = seed as u32;
        let member: Vec<usize> = grid
            .out
            .par_iter()
            .map(|d| {
                let bent =
                    (*d + noise::warp(d.as_dvec3() * 2.5, 5, wild).as_vec3() * 0.55).normalize();
                let score = |s: &(Vec3, f32)| s.0.dot(bent) + s.1;
                (0..count)
                    .max_by(|&a, &b| score(&seeds[a]).total_cmp(&score(&seeds[b])))
                    .unwrap_or(0)
            })
            .collect();
        let felsic = continents(grid, &mut random, wild);
        let plates = (0..count)
            .map(|p| Plate {
                id: p as u32,
                rotation: DQuat::IDENTITY,
                omega: DVec3::ZERO,
                born: now - 120.0 * random.unit(),
                crust: member
                    .iter()
                    .zip(&grid.out)
                    .zip(&felsic)
                    .map(|((&m, d), &felsic)| Crust {
                        here: m == p,
                        felsic,
                        born: now - 60.0 - 70.0 * noise::fbm(d.as_dvec3() * 3.0, 4, wild ^ 5),
                        terrane: p as u16,
                        ..Default::default()
                    })
                    .collect(),
                center: DVec3::Z,
                reach: -1.0,
                area: 0.0,
                land: 0.0,
                age: 50.0,
                home: p as u16,
            })
            .collect();
        let terranes = (0..count as u32)
            .map(|p| Terrane {
                name: p,
                parent: p,
                plate: p,
                offset: DQuat::IDENTITY,
            })
            .collect();
        let cells = grid.len();
        let plumes = (0..14).map(|_| random.direction()).collect();
        let mut state = Self {
            plates,
            terranes,
            owner: vec![NOBODY; cells],
            local: vec![0; cells],
            edge: vec![Edge::None; cells],
            vigour: vec![0.0; cells],
            felsic: vec![0.0; cells],
            born: vec![0.0; cells],
            fold: vec![0.0; cells],
            lava: vec![0.0; cells],
            grain: vec![[0.0; 2]; cells],
            terrane: vec![0; cells],
            swells: Vec::new(),
            rifts: Vec::new(),
            plumes,
            flow: vec![Vec3::ZERO; cells],
            next_id: count as u32,
            next_name: count as u32,
            now,
            random,
            total_felsic: 0.0,
            fire: 1.0,
        };
        state.measure(grid, now);
        state.project(grid);
        state.compose(grid);
        state
    }

    /// Write all of it down, or read it back.
    pub fn tape(&mut self, tape: &mut Tape) -> io::Result<()> {
        let cells = self.owner.len();
        let count = tape.count(self.plates.len())?;
        for p in 0..count {
            if tape.reading() {
                self.plates.push(Plate::empty(cells));
            }
            self.plates[p].tape(tape)?;
        }
        let count = tape.count(self.terranes.len())?;
        let none = Terrane {
            name: 0,
            parent: 0,
            plate: 0,
            offset: DQuat::IDENTITY,
        };
        self.terranes.resize(count, none);
        for t in &mut self.terranes {
            for value in [&mut t.name, &mut t.parent, &mut t.plate] {
                tape.one(value)?;
            }
            tape.one(&mut t.offset)?;
        }
        tape.list(&mut self.owner)?;
        tape.list(&mut self.local)?;
        tape.list(&mut self.terrane)?;
        for field in [
            &mut self.vigour,
            &mut self.felsic,
            &mut self.born,
            &mut self.fold,
            &mut self.lava,
        ] {
            tape.list(field)?;
        }
        let mut edges: Vec<u8> = self.edge.iter().map(|e| *e as u8).collect();
        tape.list(&mut edges)?;
        self.edge = edges.into_iter().map(Edge::from).collect();
        tape.list(&mut self.swells)?;
        tape.list(&mut self.rifts)?;
        tape.list(&mut self.grain)?;
        tape.list(&mut self.plumes)?;
        tape.list(&mut self.flow)?;
        tape.one(&mut self.next_id)?;
        tape.one(&mut self.next_name)?;
        tape.one(&mut self.random)?;
        for value in [&mut self.now, &mut self.total_felsic, &mut self.fire] {
            tape.one(value)?;
        }
        let whole = self.owner.len() == cells
            && self
                .owner
                .iter()
                .all(|&o| usize::from(o) < self.plates.len())
            && self.local.iter().all(|&l| (l as usize) < cells)
            && self
                .terrane
                .iter()
                .chain(self.plates.iter().map(|p| &p.home))
                .chain(
                    self.plates
                        .iter()
                        .flat_map(|p| p.crust.iter().map(|c| &c.terrane)),
                )
                .all(|&t| usize::from(t) < self.terranes.len());
        if whole {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"))
        }
    }

    fn slot(&self, id: u32) -> Option<usize> {
        self.plates.iter().position(|p| p.id == id)
    }

    /// World rotation of a terrane.
    pub fn turn_of(&self, terrane: u16) -> DQuat {
        let t = self.terranes[terrane as usize];
        self.slot(t.plate)
            .map_or(DQuat::IDENTITY, |p| self.plates[p].rotation * t.offset)
    }

    /// One step of motion, burial and new sea floor. `now` is the time at its end.
    pub fn step(&mut self, grid: &Grid, now: f32, dt: f32, growth: f32) {
        self.now = now;
        self.stir(grid, now);
        self.drive(grid, now, dt);
        self.stretch(grid, dt);
        for plate in &mut self.plates {
            let turn = DQuat::from_scaled_axis(plate.omega * f64::from(dt));
            plate.rotation = (turn * plate.rotation).normalize();
        }
        self.measure(grid, now);
        self.project(grid);
        self.bury(grid, now, dt, growth);
        self.fill(grid, now);
    }

    /// Thin the crust along every rift: first a valley, then an arm of the sea.
    fn stretch(&mut self, grid: &Grid, dt: f32) {
        for rift in &self.rifts {
            let Some(plate) = self.plates.iter_mut().find(|p| p.id == rift.plate) else {
                continue;
            };
            plate
                .crust
                .par_iter_mut()
                .zip(&grid.out)
                .filter(|(c, _)| c.here && c.felsic > 8.0)
                .for_each(|(c, d)| {
                    let near = 1.0 - smoothstep(0.0, 0.055, rift.side(*d).abs());
                    c.felsic *= (-0.75 * near * dt / TEARING).exp();
                });
        }
    }

    /// Slow convection under the plates.
    fn stir(&mut self, grid: &Grid, now: f32) {
        self.swells.retain(|s| now < s.born + s.life);
        while self.swells.len() < 9 {
            let sign = if self.random.unit() < 0.5 { 1.0 } else { -1.0 };
            let at = self.random.direction();
            let strength = sign * (0.4 + 0.8 * self.random.unit());
            let life = 120.0 + 260.0 * self.random.unit();
            self.swells.push(Swell {
                at,
                strength,
                born: now,
                life,
            });
        }
        if !(now as i64).rem_euclid(4).eq(&0) {
            return;
        }
        let swells = &self.swells;
        self.flow = grid
            .out
            .par_iter()
            .map(|r| {
                swells
                    .iter()
                    .map(|s| {
                        let c = r.dot(s.at);
                        let away = *r * c - s.at;
                        let age = (now - s.born) / s.life;
                        let pulse = (age.max(0.0) * std::f32::consts::PI).sin();
                        // Strongest about 45 degrees out, gone on the far side.
                        away * (s.strength * pulse * 0.0055 * (-1.4 * (1.0 - c)).exp())
                    })
                    .sum()
            })
            .collect();
    }

    /// Balance drag from the mantle against pull, push and collision at the edges.
    fn drive(&mut self, grid: &Grid, now: f32, dt: f32) {
        let count = self.plates.len();
        let mut torque = vec![DVec3::ZERO; count];
        let mut drag = vec![glam::DMat3::ZERO; count];
        for i in 0..grid.len() {
            let p = self.owner[i] as usize;
            if p >= count {
                continue;
            }
            let r = grid.out[i].as_dvec3();
            // Continents have deep roots that hold on to the mantle.
            let grip = 1.0 + 1.6 * f64::from(smoothstep(5.0, 30.0, self.felsic[i]));
            let w = grip * f64::from(grid.area[i]);
            torque[p] += r.cross(self.flow[i].as_dvec3()) * w;
            let outer = glam::DMat3::from_cols(r * r.x, r * r.y, r * r.z);
            drag[p] += (glam::DMat3::IDENTITY - outer) * w;
        }
        self.edge.fill(Edge::None);
        self.vigour.fill(0.0);
        let length = f64::from(grid.step());
        let mut ridges = 0.0_f32;
        let mut trenches = 0.0_f32;
        for i in 0..grid.len() {
            for &j in &grid.next[i][..4] {
                let j = j as usize;
                let (p, q) = (self.owner[i] as usize, self.owner[j] as usize);
                if j <= i || p == q || p >= count || q >= count {
                    continue;
                }
                let r = (grid.out[i] + grid.out[j]).as_dvec3().normalize();
                let across = (grid.out[j] - grid.out[i]).as_dvec3();
                let across = (across - r * r.dot(across)).normalize();
                let closing = (self.plates[p].omega - self.plates[q].omega)
                    .cross(r)
                    .dot(across);
                let speed = (closing.abs() / 0.008).min(1.0) as f32;
                let solid = |i: usize| self.felsic[i] >= BUOYANT;
                let kind = if closing < -0.0007 {
                    let push = r.cross(across) * (0.0010 * length);
                    torque[p] -= push;
                    torque[q] += push;
                    ridges += speed;
                    Edge::Ridge
                } else if closing > 0.0007 && solid(i) && solid(j) {
                    let hold = r.cross(across) * (closing * 3.0 * length);
                    torque[p] -= hold;
                    torque[q] += hold;
                    Edge::Collision
                } else if closing > 0.0007 {
                    let first = !solid(i) && (solid(j) || self.plates[p].age >= self.plates[q].age);
                    let (low, down, up, sign) = if first {
                        (i, p, q, 1.0)
                    } else {
                        (j, q, p, -1.0)
                    };
                    let age = f64::from((now - self.born[low]).clamp(0.0, 110.0));
                    let pull = r.cross(across) * (sign * 0.0062 * (age / 80.0).sqrt() * length);
                    torque[down] += pull;
                    // The slab also draws the upper plate toward the trench.
                    torque[up] -= pull * 0.20;
                    trenches += speed;
                    Edge::Trench
                } else {
                    Edge::Slide
                };
                for cell in [i, j] {
                    let strength = if kind == Edge::Slide {
                        0.02
                    } else {
                        speed + 0.05
                    };
                    if strength > self.vigour[cell] {
                        self.vigour[cell] = strength;
                        self.edge[cell] = kind;
                    }
                }
            }
        }
        let scale = grid.step() / std::f32::consts::TAU;
        self.fire = ((ridges + trenches) * scale / 5.0).clamp(0.2, 4.0);
        let follow = 1.0 - (-f64::from(dt) / 6.0).exp();
        for (p, plate) in self.plates.iter_mut().enumerate() {
            let ease = glam::DMat3::from_diagonal(DVec3::splat(0.02));
            let goal = (drag[p] + ease).inverse() * torque[p];
            plate.omega += (goal - plate.omega) * follow;
            let fastest = 0.014;
            plate.omega *= (fastest / plate.omega.length().max(1e-9)).min(1.0);
        }
    }

    fn measure(&mut self, grid: &Grid, now: f32) {
        self.plates.par_iter_mut().for_each(|plate| {
            let (mut area, mut land, mut sea, mut age) = (0.0, 0.0, 0.0, 0.0);
            let mut center = Vec3::ZERO;
            for (i, c) in plate.crust.iter().enumerate() {
                if !c.here {
                    continue;
                }
                let a = grid.area[i];
                area += a;
                center += grid.out[i] * a;
                if c.felsic >= BUOYANT {
                    land += a;
                } else {
                    sea += a;
                    age += (now - c.born).min(200.0) * a;
                }
            }
            let center = center.normalize_or(Vec3::Z);
            let near = plate
                .crust
                .iter()
                .zip(&grid.out)
                .filter(|(c, _)| c.here)
                .map(|(_, d)| d.dot(center))
                .fold(1.0, f32::min);
            plate.reach = near - 2.0 * grid.step();
            plate.center = plate.rotation * center.as_dvec3();
            plate.area = area;
            plate.land = land;
            if sea > 0.0 {
                plate.age += (age / sea - plate.age) * 0.04;
            }
        });
        self.plates.retain(|p| p.area > 0.0);
    }

    fn project(&mut self, grid: &Grid) {
        let views: Vec<(Mat3, Vec3)> = self
            .plates
            .iter()
            .map(|p| (matrix(p.rotation.conjugate()), p.center.as_vec3()))
            .collect();
        let plates = &self.plates;
        let top: Vec<(u16, u32)> = grid
            .out
            .par_iter()
            .map(|d| {
                let mut best = (f32::NEG_INFINITY, NOBODY, 0);
                for (p, plate) in plates.iter().enumerate() {
                    if d.dot(views[p].1) < plate.reach {
                        continue;
                    }
                    let l = grid.index(views[p].0 * *d);
                    let c = &plate.crust[l];
                    if !c.here {
                        continue;
                    }
                    // Light crust rides over heavy, the young warm sea floor over the old.
                    let score = if c.felsic >= BUOYANT {
                        1000.0 + plate.land
                    } else {
                        -plate.age
                    } + plate.id as f32 * 1e-4;
                    if score > best.0 {
                        best = (score, p as u16, l as u32);
                    }
                }
                (best.1, best.2)
            })
            .collect();
        for (i, (p, l)) in top.into_iter().enumerate() {
            self.owner[i] = p;
            self.local[i] = l;
        }
    }

    /// Crust under another plate melts into arcs or is crushed into mountains.
    fn bury(&mut self, grid: &Grid, now: f32, dt: f32, growth: f32) {
        let owner = &self.owner;
        type Rising = Vec<(u32, f32, f32)>;
        let omegas: Vec<Vec3> = self.plates.iter().map(|p| p.omega.as_vec3()).collect();
        // Which plates have crust below the one on top, to know how that one is squeezed.
        let mut squeezed = vec![[0.0_f32; 2]; grid.len()];
        let rising: Vec<Rising> = self
            .plates
            .par_iter_mut()
            .enumerate()
            .map(|(p, plate)| {
                let turn = matrix(plate.rotation);
                let mut rising = Vec::new();
                for (l, c) in plate.crust.iter_mut().enumerate() {
                    if !c.here {
                        continue;
                    }
                    let w = grid.index(turn * grid.out[l]);
                    if owner[w] as usize == p || owner[w] == NOBODY {
                        c.under = 0.0;
                        continue;
                    }
                    c.under += dt;
                    let area = grid.area[l];
                    if c.felsic >= BUOYANT * 0.6 {
                        // Light rock is scraped off and piled onto the plate above.
                        let part = (dt / 5.0).min(1.0);
                        let moved = if c.felsic * (1.0 - part) < 6.0 {
                            c.felsic
                        } else {
                            c.felsic * part
                        };
                        c.felsic -= moved;
                        rising.push((w as u32, moved * area, 0.0));
                        c.here = c.felsic > 0.0;
                    } else {
                        let wet = smoothstep(1.5, 3.0, c.under);
                        let melt = 0.42 * growth * dt * wet;
                        // Sediment riding on the slab is mostly scraped off too.
                        let scraped = if c.under <= dt { c.felsic * 0.8 } else { 0.0 };
                        rising.push((w as u32, scraped * area, melt * area));
                        c.here = c.under < 6.0;
                    }
                }
                rising
            })
            .collect();
        let mut pile = vec![0.0_f32; grid.len()];
        let mut melt = vec![0.0_f32; grid.len()];
        for (p, list) in rising.into_iter().enumerate() {
            for (w, a, b) in list {
                let w = w as usize;
                pile[w] += a / grid.area[w];
                melt[w] += b / grid.area[w];
                // Folds run across the way the two plates close.
                let r = grid.out[w];
                let push = (omegas[p] - omegas[owner[w] as usize]).cross(r);
                let (east, north) = cube::tangent(r.as_dvec3());
                let along = push.dot(east.as_vec3()).atan2(-push.dot(north.as_vec3()));
                let (s, c) = (2.0 * along).sin_cos();
                let weight = (a + 0.3 * b) / grid.area[w];
                squeezed[w][0] += c * weight;
                squeezed[w][1] += s * weight;
            }
        }
        // How far a collision reaches inland depends on kilometres, not on the grid.
        let reach = |km: f32| ((km / 6371.0 / grid.step()).powi(2) / 0.4).round().max(1.0) as usize;
        let felsic = &self.felsic;
        grid.spread(&mut pile, reach(210.0), |i| felsic[i] > 9.0);
        grid.spread(&mut melt, reach(80.0), |_| true);
        let mut grain = [0, 1].map(|k| squeezed.iter().map(|g| g[k]).collect::<Vec<f32>>());
        for g in &mut grain {
            grid.spread(g, reach(240.0), |_| true);
        }
        let mut fold = pile.iter().map(|p| p * 0.16).collect::<Vec<f32>>();
        for (f, m) in fold.iter_mut().zip(&melt) {
            *f += m * 0.10;
        }
        // Lava rises through whatever passes over a plume and leaves a chain of islands.
        // So do volcanoes over a sinking slab: an arc of islands along the trench.
        let mut lava: Vec<f32> = melt
            .iter()
            .zip(felsic)
            .map(|(m, f)| m * (0.75 - 0.60 * smoothstep(4.0, 26.0, *f)))
            .collect();
        let wide = (1.6 * grid.step()).max(0.02);
        for (k, plume) in self.plumes.iter().enumerate() {
            let pulse = 0.5 + 0.5 * (now / (9.0 + k as f32) + k as f32 * 2.0).sin();
            for (i, d) in grid.out.iter().enumerate() {
                let r = d.distance(*plume) / wide;
                if r < 2.5 {
                    lava[i] += (-r * r).exp() * pulse * dt * 0.85;
                }
            }
        }
        self.deposit(grid, dt, [&pile, &melt, &fold, &lava], &grain);
    }

    /// Add world fields to the crust lying on top.
    fn deposit(
        &mut self,
        grid: &Grid,
        dt: f32,
        [pile, melt, fold, lava]: [&[f32]; 4],
        grain: &[Vec<f32>; 2],
    ) {
        let owner = &self.owner;
        self.plates
            .par_iter_mut()
            .enumerate()
            .for_each(|(p, plate)| {
                let turn = matrix(plate.rotation);
                let back = turn.transpose();
                for (l, c) in plate.crust.iter_mut().enumerate() {
                    if !c.here {
                        continue;
                    }
                    let d = turn * grid.out[l];
                    let w = grid.index(d);
                    if owner[w] as usize != p {
                        continue;
                    }
                    let push = [grain[0][w], grain[1][w]];
                    let size = push[0].hypot(push[1]);
                    if size > 1e-3 {
                        let own = turned_grain(push.map(|g| g / size), grid.out[w], &back);
                        let part = (size * 0.25).min(0.25);
                        for (g, new) in c.grain.iter_mut().zip(own) {
                            *g += (new - *g) * part;
                        }
                    }
                    let mut sum = [0.0; 4];
                    for (i, w) in grid.around(d) {
                        for (s, f) in sum.iter_mut().zip([pile, melt, fold, lava]) {
                            *s += f[i] * w;
                        }
                    }
                    let thin = 1.0 - smoothstep(38.0, 58.0, c.felsic);
                    c.felsic = (c.felsic + sum[0] + sum[1] * thin).min(75.0);
                    c.fold = (c.fold + sum[2]).min(1.0) * (-dt / 95.0).exp();
                    c.lava = (c.lava + sum[3] * (1.0 - c.lava / 7.5).max(0.0)) * (-dt / 45.0).exp();
                }
            });
    }

    /// New sea floor where plates have parted.
    fn fill(&mut self, grid: &Grid, now: f32) {
        let mut open: Vec<usize> = (0..grid.len())
            .filter(|&i| self.owner[i] == NOBODY)
            .collect();
        while !open.is_empty() {
            let mut found = Vec::new();
            open.retain(|&i| {
                let mut votes: [(u16, u32); 8] = [(NOBODY, 0); 8];
                let mut born = f32::NEG_INFINITY;
                for (k, &j) in grid.next[i].iter().enumerate() {
                    let o = self.owner[j as usize];
                    if o == NOBODY {
                        continue;
                    }
                    born = born.max(self.born[j as usize]);
                    if let Some(v) = votes.iter_mut().find(|v| v.0 == o || v.0 == NOBODY) {
                        *v = (o, v.1 + if k < 4 { 3 } else { 2 });
                    }
                }
                let (first, second) = (votes[0].0, votes[1].0);
                let Some(best) = votes
                    .iter()
                    .filter(|v| v.0 != NOBODY)
                    .max_by_key(|v| (v.1, v.0))
                else {
                    return true;
                };
                let parting = second != NOBODY && {
                    let r = grid.out[i].as_dvec3();
                    let w = self.plates[first as usize].omega - self.plates[second as usize].omega;
                    w.cross(r).length() > 0.0015
                };
                found.push((i, best.0, if parting { now } else { born.min(now) }));
                false
            });
            if found.is_empty() {
                break;
            }
            for (i, p, born) in found {
                let plate = &mut self.plates[p as usize];
                let l = grid.index(matrix(plate.rotation.conjugate()) * grid.out[i]);
                self.owner[i] = p;
                self.local[i] = l as u32;
                if !plate.crust[l].here {
                    plate.crust[l] = Crust {
                        here: true,
                        born,
                        terrane: plate.home,
                        ..Default::default()
                    };
                }
            }
        }
    }

    /// Read smooth world fields off the plates on top.
    pub fn compose(&mut self, grid: &Grid) {
        let turns: Vec<Mat3> = self
            .plates
            .iter()
            .map(|p| matrix(p.rotation.conjugate()))
            .collect();
        let (plates, owner, local) = (&self.plates, &self.owner, &self.local);
        let cells: Vec<([f32; 4], u16)> = (0..grid.len())
            .into_par_iter()
            .map(|i| {
                let p = owner[i] as usize;
                let crust = &plates[p].crust;
                let mut sum = [0.0; 4];
                let mut total = 0.0;
                for (l, w) in grid.around(turns[p] * grid.out[i]) {
                    let c = &crust[l];
                    if c.here && w > 0.0 {
                        total += w;
                        for (s, v) in sum.iter_mut().zip([c.felsic, c.born, c.fold, c.lava]) {
                            *s += v * w;
                        }
                    }
                }
                let c = crust[local[i] as usize];
                if total < 1e-3 {
                    return ([c.felsic, c.born, c.fold, c.lava], c.terrane);
                }
                (sum.map(|s| s / total), c.terrane)
            })
            .collect();
        self.grain = (0..grid.len())
            .into_par_iter()
            .map(|i| {
                let p = owner[i] as usize;
                let l = local[i] as usize;
                let turn = turns[p].transpose();
                turned_grain(plates[p].crust[l].grain, grid.out[l], &turn)
            })
            .collect();
        self.total_felsic = 0.0;
        for (i, (v, terrane)) in cells.into_iter().enumerate() {
            [self.felsic[i], self.born[i], self.fold[i], self.lava[i]] = v;
            self.terrane[i] = terrane;
            self.total_felsic += v[0] * grid.area[i];
        }
    }

    /// Change the thickness of the crust on top by a world field, km.
    pub fn weather(&mut self, grid: &Grid, change: &[f32]) {
        let owner = &self.owner;
        self.plates
            .par_iter_mut()
            .enumerate()
            .for_each(|(p, plate)| {
                let turn = matrix(plate.rotation);
                for (l, c) in plate.crust.iter_mut().enumerate() {
                    if !c.here {
                        continue;
                    }
                    let d = turn * grid.out[l];
                    if owner[grid.index(d)] as usize == p {
                        c.felsic = (c.felsic + grid.sample(change, d)).max(0.0);
                    }
                }
            });
    }

    /// Hand scraps cut off from their plate to the plate around them.
    fn tidy(&mut self, grid: &Grid) {
        let cells = grid.len();
        let mut seen = vec![false; cells];
        let mut heir = vec![NOBODY; cells];
        let mut patches: Vec<(u16, Vec<usize>)> = Vec::new();
        for start in 0..cells {
            if seen[start] {
                continue;
            }
            let p = self.owner[start];
            let mut patch = vec![start];
            seen[start] = true;
            let mut head = 0;
            while head < patch.len() {
                for &j in &grid.next[patch[head]] {
                    let j = j as usize;
                    if !seen[j] && self.owner[j] == p {
                        seen[j] = true;
                        patch.push(j);
                    }
                }
                head += 1;
            }
            patches.push((p, patch));
        }
        let mut largest = vec![0; self.plates.len()];
        for (p, patch) in &patches {
            largest[*p as usize] = largest[*p as usize].max(patch.len());
        }
        let small = cells / 250;
        let mut any = false;
        for (p, patch) in patches {
            if patch.len() > small || patch.len() == largest[p as usize] {
                continue;
            }
            let mut votes = vec![0_u32; self.plates.len()];
            for &i in &patch {
                for &j in &grid.next[i] {
                    votes[self.owner[j as usize] as usize] += 1;
                }
            }
            votes[p as usize] = 0;
            let Some(q) = (0..votes.len()).max_by_key(|&q| votes[q]) else {
                continue;
            };
            for i in patch {
                heir[i] = q as u16;
            }
            any = true;
        }
        if !any {
            return;
        }
        let owner = self.owner.clone();
        let old: Vec<(Mat3, Mat3)> = self
            .plates
            .iter()
            .map(|p| (matrix(p.rotation), matrix(p.rotation.conjugate())))
            .collect();
        for q in 0..self.plates.len() {
            for l in 0..cells {
                let d = old[q].0 * grid.out[l];
                let w = grid.index(d);
                if heir[w] as usize != q {
                    continue;
                }
                let p = owner[w] as usize;
                let from = grid.index(old[p].1 * d);
                let gift = self.plates[p].crust[from];
                if !gift.here {
                    continue;
                }
                // Scraps are too small to keep a landscape of their own.
                let terrane = self.plates[q].home;
                self.plates[q].crust[l] = Crust {
                    terrane,
                    under: 0.0,
                    grain: turned_grain(gift.grain, grid.out[from], &(old[q].1 * old[p].0)),
                    ..gift
                };
            }
        }
        for (p, plate) in self.plates.iter_mut().enumerate() {
            for (l, c) in plate.crust.iter_mut().enumerate() {
                if c.here {
                    let w = grid.index(old[p].0 * grid.out[l]);
                    if heir[w] != NOBODY && owner[w] as usize == p {
                        c.here = false;
                    }
                }
            }
        }
        self.measure(grid, self.now);
        self.settle(grid);
    }

    /// Join plates that have stopped colliding, and break up those that have grown stale.
    pub fn rearrange(&mut self, grid: &Grid, now: f32, dt: f32) {
        self.tidy(grid);
        let count = self.plates.len();
        let mut touch = vec![[0.0_f32; 2]; count * count];
        for i in 0..grid.len() {
            for &j in &grid.next[i][..4] {
                let (p, q) = (self.owner[i] as usize, self.owner[j as usize] as usize);
                if p == q {
                    continue;
                }
                let solid = self.felsic[i] >= BUOYANT && self.felsic[j as usize] >= BUOYANT;
                touch[p * count + q][0] += 1.0;
                touch[p * count + q][1] += f32::from(u8::from(solid));
            }
        }
        let step = grid.step();
        let mut join = None;
        for p in 0..count {
            for q in 0..count {
                let [all, solid] = touch[p * count + q].map(|t| t * step);
                if p == q || all == 0.0 {
                    continue;
                }
                let (a, b) = (&self.plates[p], &self.plates[q]);
                let apart = (a.omega - b.omega).length();
                let welded = solid > 0.18 && solid > all * 0.25 && apart < 0.0022;
                let tiny =
                    a.area < 0.035 && (0..count).all(|k| touch[p * count + k][0] * step <= all);
                let ripe = now - a.born > 25.0 && now - b.born > 25.0;
                if (welded && ripe || tiny) && a.area <= b.area {
                    join = Some((p, q));
                }
            }
        }
        if let Some((p, q)) = join {
            self.merge(grid, p, q);
            return;
        }
        self.rifts
            .retain(|r| self.plates.iter().any(|p| p.id == r.plate));
        if let Some(k) = self.rifts.iter().position(|r| now - r.born > TEARING) {
            let rift = self.rifts.remove(k);
            if let Some(p) = self.slot(rift.plate) {
                self.divide(grid, p, now, |_, d| rift.side(d) > 0.0);
            }
            return;
        }
        for p in 0..count {
            let plate = &self.plates[p];
            let age = now - plate.born;
            if age < 60.0 {
                continue;
            }
            let crowd = (count as f32 / 13.0).powi(3);
            // Heat builds up under a large continent until it tears.
            let land = plate.land / 12.566;
            let tear = (land / 0.10).powi(2) * smoothstep(60.0, 220.0, age) * dt / 90.0 / crowd;
            let tearing = self.rifts.iter().any(|r| r.plate == plate.id);
            if land > 0.035 && !tearing && self.random.unit() < tear {
                let axis = self.random.direction();
                self.split(grid, p, axis, now, true);
                return;
            }
            // Old, cold sea floor founders along the edge of the continent it is attached to.
            let old = smoothstep(75.0, 150.0, plate.age) * (plate.area / 12.566 / 0.10).min(2.0);
            if plate.area > 0.7 && self.random.unit() < old * dt / 110.0 / crowd {
                let axis = self.random.direction();
                let shore = plate.land > 0.15;
                if shore {
                    self.founder(grid, p, now)
                } else {
                    self.split(grid, p, axis, now, false)
                }
                return;
            }
        }
    }

    fn merge(&mut self, grid: &Grid, gone: usize, kept: usize) {
        let lost = self.plates.remove(gone);
        let kept = if kept > gone { kept - 1 } else { kept };
        let keeper = &mut self.plates[kept];
        let across = lost.rotation.conjugate() * keeper.rotation;
        let turn = matrix(across);
        keeper
            .crust
            .par_iter_mut()
            .zip(&grid.out)
            .for_each(|(c, d)| {
                let from = grid.index(turn * *d);
                let mut other = lost.crust[from];
                if !other.here {
                    return;
                }
                other.grain = turned_grain(other.grain, grid.out[from], &turn.transpose());
                if c.here && c.felsic >= other.felsic {
                    c.felsic = (c.felsic + other.felsic * 0.7).min(75.0);
                } else {
                    let below = if c.here { c.felsic * 0.7 } else { 0.0 };
                    *c = Crust {
                        felsic: (other.felsic + below).min(75.0),
                        under: 0.0,
                        ..other
                    };
                }
            });
        let (a, b) = (f64::from(keeper.area), f64::from(lost.area));
        keeper.omega = (keeper.omega * a + lost.omega * b) / (a + b);
        for t in self.terranes.iter_mut().filter(|t| t.plate == lost.id) {
            t.offset = across.conjugate() * t.offset;
            t.plate = keeper.id;
        }
        self.settle(grid);
    }

    /// Cut a plate in two along a ragged great circle through its middle. A rift only starts here.
    fn split(&mut self, grid: &Grid, p: usize, hint: Vec3, now: f32, rift: bool) {
        let plate = &self.plates[p];
        let mass = |c: &Crust| {
            if rift {
                f32::from(u8::from(c.felsic >= BUOYANT))
            } else {
                1.0
            }
        };
        let mut heart = Vec3::ZERO;
        for (c, d) in plate.crust.iter().zip(&grid.out) {
            if c.here {
                heart += *d * mass(c);
            }
        }
        let heart = heart.normalize_or(Vec3::Z);
        // Of several cuts take the shortest through thick crust that leaves two fair halves.
        let salt = self.next_id;
        let mut best: Option<(f32, Vec3, Vec3)> = None;
        for k in 0..12 {
            let angle = k as f32 * 0.2618 + hint.x;
            let side = heart.any_orthonormal_vector();
            let normal = side * angle.cos() + heart.cross(side) * angle.sin();
            let (mut left, mut right, mut cut) = (0.0, 0.0, 0.0);
            for (c, d) in plate.crust.iter().zip(&grid.out) {
                if !c.here {
                    continue;
                }
                let s = d.dot(normal);
                if s > 0.0 {
                    left += mass(c)
                } else {
                    right += mass(c)
                }
                if s.abs() < grid.step() {
                    cut += c.felsic + 4.0;
                }
            }
            let fair = f32::min(left, right) / f32::max(left, right).max(1.0);
            let cost = cut / fair.max(0.02);
            if best.is_none_or(|b| cost < b.0) {
                best = Some((cost, normal, heart));
            }
        }
        let Some((_, normal, heart)) = best else {
            return;
        };
        if rift {
            self.rifts.push(Rift {
                plate: plate.id,
                salt,
                born: now,
                normal,
            });
            // Next to no crust crosses the line by then, and the mantle pushes the halves apart.
            self.swells.push(Swell {
                at: plate.rotation.as_quat() * heart,
                strength: 2.6,
                born: now + TEARING - 20.0,
                life: 130.0,
            });
            return;
        }
        self.divide(grid, p, now, |_, d| {
            d.dot(normal) + noise::fbm(d.as_dvec3() * 2.6, 6, salt) * 0.30 > 0.0
        });
    }

    /// Break a plate where its sea floor meets its continent.
    fn founder(&mut self, grid: &Grid, p: usize, now: f32) {
        let plate = &self.plates[p];
        let mut near: Vec<bool> = plate
            .crust
            .iter()
            .map(|c| c.here && c.felsic > 8.0)
            .collect();
        for _ in 0..(0.05 / grid.step()).ceil() as usize {
            near = (0..grid.len())
                .into_par_iter()
                .map(|i| near[i] || grid.next[i].iter().any(|&j| near[j as usize]))
                .collect();
        }
        let mut k = 0;
        self.divide(grid, p, now, |_, _| {
            k += 1;
            !near[k - 1]
        });
    }

    fn divide(
        &mut self,
        grid: &Grid,
        p: usize,
        now: f32,
        mut leaves: impl FnMut(&mut Crust, Vec3) -> bool,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        let old = &mut self.plates[p];
        old.born = now;
        let mut crust = vec![Crust::default(); old.crust.len()];
        let mut moved: Vec<(u16, u16)> = Vec::new();
        for (l, c) in old.crust.iter_mut().enumerate() {
            // Called for every cell, so callers may count.
            let leaves = leaves(c, grid.out[l]);
            if !c.here || !leaves {
                continue;
            }
            let terrane = match moved.iter().find(|m| m.0 == c.terrane) {
                Some(m) => m.1,
                None => {
                    let whole = self.terranes[c.terrane as usize];
                    let copy = Terrane {
                        name: self.next_name,
                        parent: whole.name,
                        plate: id,
                        ..whole
                    };
                    self.next_name += 1;
                    self.terranes.push(copy);
                    let new = self.terranes.len() as u16 - 1;
                    moved.push((c.terrane, new));
                    new
                }
            };
            crust[l] = Crust { terrane, ..*c };
            c.here = false;
        }
        let name = self.next_name;
        self.next_name += 1;
        self.terranes.push(Terrane {
            name,
            parent: name,
            plate: id,
            offset: DQuat::IDENTITY,
        });
        let new = Plate {
            id,
            crust,
            home: self.terranes.len() as u16 - 1,
            ..*old
        };
        self.plates.push(new);
        self.measure(grid, now);
        self.settle(grid);
    }

    /// Give the smallest terranes beyond [`TERRANES`] to the plate they ride on. Without this a
    /// planet that lives for ever ends up in crumbs. Returns who inherits each one.
    fn absorb(&self, used: &mut [bool]) -> Vec<u16> {
        let mut heirs: Vec<u16> = (0..used.len() as u16).collect();
        let mut sizes = vec![0_u32; used.len()];
        for plate in &self.plates {
            for c in plate.crust.iter().filter(|c| c.here) {
                sizes[usize::from(c.terrane)] += 1;
            }
        }
        let home = |t: usize| {
            let plate = self.terranes[t].plate;
            self.plates.iter().find(|p| p.id == plate).map(|p| p.home)
        };
        let mut small: Vec<usize> = (0..used.len()).filter(|&t| used[t]).collect();
        let excess = small.len().saturating_sub(TERRANES);
        small.sort_by_key(|&t| (sizes[t], t));
        let small = small
            .into_iter()
            .filter_map(|t| home(t).filter(|&h| usize::from(h) != t).map(|h| (t, h)));
        for (t, heir) in small.take(excess) {
            heirs[t] = heir;
            used[t] = false;
        }
        heirs
    }

    /// Bring the world view and the list of terranes up to date after a change of plates.
    fn settle(&mut self, grid: &Grid) {
        let mut used = vec![false; self.terranes.len()];
        for plate in &self.plates {
            used[plate.home as usize] = true;
            for c in plate.crust.iter().filter(|c| c.here) {
                used[c.terrane as usize] = true;
            }
        }
        let heirs = self.absorb(&mut used);
        let mut names = vec![0_u16; used.len()];
        let mut kept = Vec::new();
        for (i, t) in self.terranes.iter().enumerate() {
            if used[i] {
                names[i] = kept.len() as u16;
                kept.push(*t);
            }
        }
        for (i, &heir) in heirs.iter().enumerate() {
            names[i] = names[usize::from(heir)];
        }
        self.terranes = kept;
        for plate in &mut self.plates {
            plate.home = names[plate.home as usize];
            for c in &mut plate.crust {
                c.terrane = names[c.terrane as usize];
            }
        }
        self.project(grid);
        // A cell may have lost its cover by a rounding error; it borrows until the next step.
        for i in 0..grid.len() {
            if self.owner[i] == NOBODY {
                let spare = grid.next[i]
                    .iter()
                    .find(|&&j| self.owner[j as usize] != NOBODY);
                if let Some(&j) = spare {
                    self.owner[i] = self.owner[j as usize];
                    self.local[i] = self.local[j as usize];
                }
            }
        }
        let lost: Vec<usize> = (0..grid.len())
            .filter(|&i| self.owner[i] == NOBODY)
            .collect();
        if !lost.is_empty() {
            self.fill(grid, self.now);
        }
    }
}
