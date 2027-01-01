//! Quadtree over the cube sphere: which tiles to draw, which to generate, where they live.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec4};
use std::f64::consts::FRAC_PI_4;
use terra_world::{
    PLANET_RADIUS_M, cube,
    sphere::{GUTTER, Padded},
};

use terra_world::carve::Maps;

use crate::{flora::LAYERS, wear};

pub const OCTAVES: usize = 18;
/// Wavelength of detail octave 0, metres. Matches `terrain.wgsl`.
pub const COARSEST: f64 = 16384.0;
/// Tile edges at the deepest level are about 38 m.
const MAX_LEVEL: u8 = 18;
/// A tile splits when nearer than this many of its own edges.
const SPLIT: f64 = 3.0;
/// Tiles this deep or less, 300 m wide or more, are drawn with every second vertex. With all of them most
/// triangles were smaller than a pixel, and painting those took longer than all else on the ground.
/// Matches `geometry.wgsl`.
const PLAIN_LEVEL: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub face: u8,
    pub level: u8,
    pub x: u32,
    pub y: u32,
}

impl TileKey {
    /// The tile of a level a place lies in.
    pub fn of(direction: DVec3, level: u8) -> Self {
        let (face, uv) = cube::locate(direction);
        let n = f64::from(1_u32 << level);
        let at = |v: f64| ((v * 0.5 + 0.5) * n).clamp(0.0, n - 1.0) as u32;
        Self {
            face: face as u8,
            level,
            x: at(uv.x),
            y: at(uv.y),
        }
    }

    /// All of it, to be worked out into a layer, on maps with so many cells along a face.
    pub fn patch(self, layer: u32, maps: usize) -> Patch {
        let spacing = self.edge_m() / 256.0;
        Patch::new(
            self.face as usize,
            self.center(),
            self.half(),
            spacing,
            layer,
            maps,
        )
    }

    pub fn parent(self) -> Self {
        Self {
            level: self.level - 1,
            x: self.x / 2,
            y: self.y / 2,
            ..self
        }
    }

    fn child(self, k: u32) -> Self {
        Self {
            face: self.face,
            level: self.level + 1,
            x: self.x * 2 + (k & 1),
            y: self.y * 2 + (k >> 1),
        }
    }

    pub fn half(self) -> f64 {
        1.0 / f64::from(1_u32 << self.level)
    }

    pub fn center(self) -> DVec2 {
        let h = self.half();
        DVec2::new(
            (2.0 * f64::from(self.x) + 1.0) * h - 1.0,
            (2.0 * f64::from(self.y) + 1.0) * h - 1.0,
        )
    }

    /// Whether it is drawn with every second vertex.
    pub fn plain(self) -> bool {
        self.level <= PLAIN_LEVEL
    }

    /// Centre on the sea-level sphere, metres.
    pub fn point(self) -> DVec3 {
        cube::direction(self.face as usize, self.center()) * PLANET_RADIUS_M
    }

    fn edge_m(self) -> f64 {
        self.half() * 2.0 * FRAC_PI_4 * PLANET_RADIUS_M
    }
}

/// Mirror of `Patch` in `terrain.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Patch {
    normal: [f32; 3],
    half: f32,
    u: [f32; 3],
    au: f32,
    v: [f32; 3],
    av: f32,
    texel: [i32; 2],
    layer: u32,
    face: u32,
    fraction: [f32; 2],
    spacing: f32,
    maps: f32,
    cells: [[i32; 4]; OCTAVES],
    fractions: [[f32; 4]; OCTAVES],
    /// Centre on the sphere in metres, split so differences from river points stay exact.
    center: [f32; 4],
    center_low: [f32; 4],
    /// Its worn ground, and the next coarser level's: see `wear.rs`.
    pub worn: [[f32; 4]; 2],
}

/// The three sizes of dune: the octave each lies in, wavelengths a year it wanders downwind, and the
/// most it may cover in a second. Small ones are quick. However fast time runs they go no faster than
/// the eye can follow, for by then all one sees is that they move.
const DUNES: [(usize, f64, f64); 3] = [(3, 0.004, 0.02), (5, 0.07, 0.05), (7, 0.7, 0.08)];
/// Wavelengths a dune covers before it is drawn anew.
const STRIDE: f64 = 0.006;

impl Patch {
    /// Standing on worn ground.
    pub fn on(self, worn: [[f32; 4]; 2]) -> Self {
        Self { worn, ..self }
    }

    /// With its dunes where they have wandered to.
    pub fn wandered(mut self, drift: &[f64; 3]) -> Self {
        for ((octave, _, _), way) in DUNES.iter().zip(drift) {
            self.fractions[*octave][3] = way.fract() as f32;
        }
        self
    }

    pub fn new(face: usize, uv: DVec2, half: f64, spacing: f64, layer: u32, maps: usize) -> Self {
        let [n, u, v] = cube::FACES[face];
        let point = cube::direction(face, uv) * PLANET_RADIUS_M;
        let texel = (uv * 0.5 + 0.5) * maps as f64 - 0.5;
        let base = texel.floor();
        let mut cells = [[0; 4]; OCTAVES];
        let mut fractions = [[0.0; 4]; OCTAVES];
        for o in 0..OCTAVES {
            let q = point / (COARSEST / f64::from(1_u32 << o));
            let c = q.floor();
            cells[o] = [c.x as i32, c.y as i32, c.z as i32, 0];
            fractions[o] = (q - c).as_vec3().extend(0.0).to_array();
        }
        Self {
            normal: n.as_vec3().to_array(),
            half: (half * FRAC_PI_4) as f32,
            u: u.as_vec3().to_array(),
            au: (uv.x * FRAC_PI_4) as f32,
            v: v.as_vec3().to_array(),
            av: (uv.y * FRAC_PI_4) as f32,
            texel: [base.x as i32, base.y as i32],
            layer,
            face: face as u32,
            fraction: (texel - base).as_vec2().to_array(),
            spacing: spacing as f32,
            maps: maps as f32,
            cells,
            fractions,
            center: point.as_vec3().extend(0.0).to_array(),
            center_low: (point - point.as_vec3().as_dvec3())
                .as_vec3()
                .extend(0.0)
                .to_array(),
            worn: wear::NONE,
        }
    }

    pub fn at(direction: DVec3, maps: usize) -> Self {
        let (face, uv) = cube::locate(direction);
        Self::new(face, uv, 0.0, 0.1, 0, maps)
    }
}

/// Mirror of `Tile` in `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Tile {
    center: [f32; 3],
    layer: u32,
    normal: [f32; 3],
    half: f32,
    u: [f32; 3],
    au: f32,
    v: [f32; 3],
    av: f32,
    origin: [f32; 3],
    face: u32,
    morph: [f32; 2],
    size: f32,
    texel: f32,
    uv: [f32; 2],
    uv_scale: f32,
    level: f32,
}

struct Slot {
    layer: u32,
    used: u64,
    /// Lowest and highest ground; `None` until the GPU reports back.
    range: Option<[f64; 2]>,
    /// Which state of the land it shows, and which of its dunes.
    edition: u32,
    drifted: u32,
}

pub struct Leaf {
    pub key: TileKey,
    pub layer: u32,
    /// Camera-relative bounding sphere.
    pub center: DVec3,
    pub radius: f64,
}

/// A tile close enough to carry plants of one layer.
pub struct Stand {
    pub key: TileKey,
    /// Metres from the camera.
    pub gap: f64,
    pub layer: u32,
    pub kind: u32,
    /// Which quarter of the tile, for layers dense enough to need four groves.
    pub part: u32,
}

pub struct TileTree {
    pub maps: Maps,
    slots: HashMap<TileKey, Slot>,
    free: Vec<u32>,
    clock: u64,
    edition: u32,
    /// Where the dunes of each size have got to, in wavelengths, as drawn and by now.
    pub drift: [f64; 3],
    drifting: [f64; 3],
    drifted: u32,
    pub leaves: Vec<Leaf>,
    pub stands: Vec<Stand>,
    wanted: Vec<(f64, TileKey)>,
}

impl TileTree {
    pub fn new(maps: Maps, layers: u32) -> Self {
        Self {
            maps,
            slots: HashMap::new(),
            free: (0..layers).rev().collect(),
            clock: 0,
            edition: 0,
            drift: [0.0; 3],
            drifting: [0.0; 3],
            drifted: 0,
            leaves: Vec::new(),
            stands: Vec::new(),
            wanted: Vec::new(),
        }
    }

    /// The same land, some time later. Tiles stay until their turn comes to be made again.
    pub fn renew(&mut self, maps: Maps) {
        self.maps = maps;
        self.edition += 1;
    }

    /// Let `years` of wind pass over the dunes within `dt` seconds.
    pub fn blow(&mut self, years: f64, dt: f64) {
        for (now, (_, pace, most)) in self.drifting.iter_mut().zip(DUNES) {
            *now += (years * pace).min(most * dt);
        }
        // One state after another, or tiles side by side would show dunes of different days.
        let far = self.drift.iter().zip(&self.drifting);
        let due = far.map(|(a, b)| b - a).fold(0.0, f64::max) > STRIDE;
        let busy = self
            .slots
            .iter()
            .any(|(key, s)| s.used == self.clock && s.drifted != self.drifted && self.sandy(*key));
        if due && !busy {
            self.drift = self.drifting;
            self.drifted += 1;
        }
    }

    /// Whether dunes may show on a tile, by the rule of `terrain.wgsl`.
    fn sandy(&self, key: TileKey) -> bool {
        if key.edge_m() / 256.0 > 60.0 {
            return false;
        }
        let at = self.maps.index(key.face as usize, key.center());
        let climate = self.maps.climate[at];
        climate.rain < 0.36
            && climate.warmth > 6.0
            && climate.relief < 0.32
            && self.maps.height[at] > 0.0
    }

    /// Rebuild the leaf list for a camera; missing tiles land in the request queue.
    pub fn select(&mut self, camera: DVec3, clearance: f64) {
        self.clock += 1;
        self.leaves.clear();
        self.stands.clear();
        self.wanted.clear();
        let place = cube::locate(camera);
        for face in 0..6 {
            let key = TileKey {
                face,
                level: 0,
                x: 0,
                y: 0,
            };
            if self.touch(key).is_some() {
                self.visit(key, camera, clearance, place);
            } else {
                self.wanted.push((0.0, key));
            }
        }
        self.wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    fn touch(&mut self, key: TileKey) -> Option<(u32, [f64; 2])> {
        let clock = self.clock;
        self.slots.get_mut(&key).and_then(|slot| {
            slot.used = clock;
            slot.range.map(|range| (slot.layer, range))
        })
    }

    /// Record a generated tile's height range, which makes it drawable. Tells whether it was
    /// drawn before, in an older state.
    pub fn finish(&mut self, key: TileKey, range: [f64; 2]) -> bool {
        self.slots
            .get_mut(&key)
            .is_some_and(|slot| slot.range.replace(range).is_some())
    }

    fn visit(&mut self, key: TileKey, camera: DVec3, clearance: f64, place: (usize, DVec2)) {
        let half = key.half();
        let center_uv = key.center();
        let direction = cube::direction(key.face as usize, center_uv);
        let edge = key.edge_m();
        let (layer, [low, high]) = self.touch(key).expect("visited tiles are resident");
        let altitude = camera.length() - PLANET_RADIUS_M;
        let nearest = if place.0 == key.face as usize {
            let uv = place.1.clamp(center_uv - half, center_uv + half);
            cube::direction(key.face as usize, uv)
        } else {
            // Step from the centre toward the camera, at most to the tile's rim.
            let up = camera.normalize();
            let away = up - direction * up.dot(direction);
            let reach = (away.length().atan2(up.dot(direction)) * PLANET_RADIUS_M).min(edge * 0.7);
            (direction + away.normalize_or_zero() * (reach / PLANET_RADIUS_M).tan()).normalize()
        };
        let level = altitude.clamp(low, high);
        let gap = (nearest * (PLANET_RADIUS_M + level) - camera).length();
        let distance = gap.max(clearance * 0.5);
        // Beyond the horizon nothing needs refinement.
        let horizon = |h: f64| (PLANET_RADIUS_M / (PLANET_RADIUS_M + h.max(0.0))).acos();
        let angle = nearest.dot(camera.normalize()).clamp(-1.0, 1.0).acos();
        let hidden = angle > horizon(altitude) + horizon(high) + 0.002;
        if !hidden
            && let Some(kind) = LAYERS
                .iter()
                .position(|(level, reach)| *level == key.level && gap < *reach)
        {
            let parts = if kind == 2 { 4 } else { 1 };
            self.stands.extend((0..parts).map(|part| Stand {
                key,
                gap,
                layer,
                kind: kind as u32,
                part,
            }));
        }
        if !hidden && key.level < MAX_LEVEL && distance < SPLIT * edge {
            let children = [0, 1, 2, 3].map(|k| key.child(k));
            let mut ready = true;
            for child in children {
                if self.touch(child).is_none() {
                    ready = false;
                    self.wanted
                        .push((distance / edge + f64::from(key.level) * 0.05, child));
                }
            }
            if ready {
                for child in children {
                    self.visit(child, camera, clearance, place);
                }
                return;
            }
        }
        if !hidden {
            self.leaves.push(Leaf {
                key,
                layer,
                center: direction * (PLANET_RADIUS_M + (low + high) * 0.5) - camera,
                // Large tiles also bulge by their curvature.
                radius: edge * 0.75 + (high - low) * 0.5 + edge * edge * 0.13 / PLANET_RADIUS_M,
            });
        }
    }

    /// Take up to `budget` of the most urgent tiles and give each a texture layer. `worn` finds the worn ground
    /// of each, or nothing if that is not there yet: then the tile waits. Tells also how many do.
    pub fn generate(
        &mut self,
        budget: usize,
        mut worn: impl FnMut(TileKey) -> Option<[[f32; 4]; 2]>,
    ) -> (Vec<(TileKey, Patch)>, usize) {
        let mut waiting = 0;
        let mut jobs = Vec::new();
        for (_, key) in std::mem::take(&mut self.wanted) {
            if jobs.len() == budget {
                break;
            }
            if self.slots.contains_key(&key) {
                continue;
            }
            let Some(ground) = worn(key) else {
                waiting += 1;
                continue;
            };
            let Some(layer) = self.free.pop().or_else(|| self.evict()) else {
                break;
            };
            self.slots.insert(
                key,
                Slot {
                    layer,
                    used: self.clock,
                    range: None,
                    edition: self.edition,
                    drifted: self.drifted,
                },
            );
            jobs.push((key, self.patch(key, layer).on(ground)));
        }
        // Then what shows an older state of the land, the nearest and finest first.
        let mut old: Vec<TileKey> = Vec::new();
        if jobs.len() < budget {
            old.extend(
                self.slots
                    .iter()
                    .filter(|(_, s)| s.used == self.clock && s.range.is_some())
                    .filter(|(key, s)| {
                        s.edition != self.edition || s.drifted != self.drifted && self.sandy(**key)
                    })
                    .map(|(key, _)| *key),
            );
            old.sort_unstable_by_key(|key| (std::cmp::Reverse(key.level), key.face, key.y, key.x));
        }
        for key in old.into_iter().take(budget - jobs.len()) {
            let Some(ground) = worn(key) else {
                waiting += 1;
                continue;
            };
            let slot = self.slots.get_mut(&key).expect("just listed");
            slot.edition = self.edition;
            slot.drifted = self.drifted;
            let layer = slot.layer;
            jobs.push((key, self.patch(key, layer).on(ground)));
        }
        (jobs, waiting)
    }

    fn patch(&self, key: TileKey, layer: u32) -> Patch {
        key.patch(layer, self.maps.size).wandered(&self.drift)
    }

    fn evict(&mut self) -> Option<u32> {
        let (&key, _) = self
            .slots
            .iter()
            .filter(|(key, slot)| slot.used < self.clock && key.level > 0)
            .min_by_key(|(_, slot)| slot.used)?;
        self.slots.remove(&key).map(|slot| slot.layer)
    }

    pub fn tile(&self, key: TileKey, layer: u32, camera: DVec3) -> Tile {
        let uv = key.center();
        let [n, u, v] = cube::FACES[key.face as usize];
        let point = cube::direction(key.face as usize, uv) * PLANET_RADIUS_M;
        let edge = key.edge_m();
        // Fully morphed where the coarser neighbour begins.
        let end = if key.level == 0 {
            1e12
        } else {
            SPLIT * edge * 2.0
        };
        let stride = Padded(self.maps.size).stride() as f64;
        let texel = (uv * 0.5 + 0.5) * self.maps.size as f64 + GUTTER as f64;
        Tile {
            center: (point - camera).as_vec3().to_array(),
            layer,
            normal: n.as_vec3().to_array(),
            half: (key.half() * FRAC_PI_4) as f32,
            u: u.as_vec3().to_array(),
            au: (uv.x * FRAC_PI_4) as f32,
            v: v.as_vec3().to_array(),
            av: (uv.y * FRAC_PI_4) as f32,
            origin: point.rem_euclid(DVec3::splat(1024.0)).as_vec3().to_array(),
            face: u32::from(key.face),
            morph: [(end * 0.76) as f32, (end * 0.98) as f32],
            size: edge as f32,
            texel: (edge / 256.0) as f32,
            uv: (texel / stride).as_vec2().to_array(),
            uv_scale: (self.maps.size as f64 / stride / (2.0 * FRAC_PI_4)) as f32,
            level: f32::from(key.level),
        }
    }
}

/// Side planes of a clip matrix, as inward normals through the camera.
pub fn frustum(clip: glam::Mat4) -> [Vec4; 4] {
    let [x, y, w] = [clip.row(0), clip.row(1), clip.row(3)];
    [w + x, w - x, w + y, w - y].map(|p| p / p.truncate().length())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn shaders_read_patches_and_tiles_as_written() {
        crate::shader_check::layout(
            "tile",
            "Patch",
            size_of::<Patch>(),
            &[
                ("texel", offset_of!(Patch, texel)),
                ("cells", offset_of!(Patch, cells)),
                ("center_low", offset_of!(Patch, center_low)),
            ],
        );
        crate::shader_check::layout(
            "ground",
            "Tile",
            size_of::<Tile>(),
            &[
                ("morph", offset_of!(Tile, morph)),
                ("level", offset_of!(Tile, level)),
            ],
        );
    }
}

#[cfg(test)]
mod reach_tests {
    use std::mem::{offset_of, size_of};
    use terra_world::rivers::Reach;

    #[test]
    fn shaders_read_reaches_as_written() {
        crate::shader_check::layout(
            "tile",
            "Reach",
            size_of::<Reach>(),
            &[
                ("b", offset_of!(Reach, b)),
                ("width", offset_of!(Reach, width)),
            ],
        );
    }
}
