//! Deterministic initial terrain generation.
//!
//! [`InitialTerrain::generate`] turns `(seed, TerrainSettings)` into continental
//! footprints, fractally summed value noise, coastal shelves and inherited
//! erosion. It only creates the starting world; tectonics takes over afterwards.
//!
//! Heights are generated in dimensionless "generator units" and converted to
//! metres relative to `TerrainSettings::sea_level` at 10,000 m per unit. The
//! `continental_fraction` field is in `[0, 1]` and seeds the initial crust.
//!
//! Determinism is a compatibility contract: [`value_noise`] is a pure lattice
//! hash with no global state, while footprint and island choices draw from
//! `Random` in a fixed order. Inserting or removing a draw changes every
//! generated world and the legacy fixture comparisons.
//!
//! Handbook: `docs/03-simulation-core.md` §3.

use std::f64::consts::{PI, TAU};

use glam::DVec3;
use serde::{Deserialize, Serialize};

use crate::{
    PLANET_RADIUS_M,
    hydrology::Drainage,
    mesh::{Icosphere, SURFACE_AREA_M2},
    random::Random,
};

const METRES_PER_TERRAIN_UNIT: f64 = 10_000.0;
// The generator's wavelength settings use its historical 283-unit circumference.
const LEGACY_CIRCUMFERENCE: f64 = 283.0;
const LEGACY_RADIUS: f64 = LEGACY_CIRCUMFERENCE / TAU;

/// Tunable generator settings, validated by [`TerrainSettings::valid`] before use.
///
/// Wavelengths (`*_scale`) are in the generator's historical 283-unit
/// circumference, not in metres. The simulation converts only the final height,
/// at 10,000 m per unit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainSettings {
    /// Global terrain offset in generator units, `0..=1`.
    pub base_elevation: f64,
    /// Broad continent wavelength in legacy generator units (> 0).
    pub continent_scale: f64,
    /// Number of continent fBm octaves (> 0).
    pub continent_octaves: u8,
    /// Continent amplitude (finite, `>= 0`).
    pub continent_strength: f64,
    /// Regional wavelength in legacy generator units (> 0).
    pub regional_scale: f64,
    /// Number of regional fBm octaves (> 0).
    pub regional_octaves: u8,
    /// Regional amplitude (finite, `>= 0`).
    pub regional_strength: f64,
    /// Detail wavelength in legacy generator units (> 0).
    pub detail_scale: f64,
    /// Number of detail fBm octaves (> 0).
    pub detail_octaves: u8,
    /// Detail amplitude (finite, `>= 0`).
    pub detail_strength: f64,
    /// Amplitude falloff per octave, `0..=1`.
    pub noise_persistence: f64,
    /// Frequency growth per octave, `>= 1`.
    pub noise_lacunarity: f64,
    /// Initial sea level in generator units, `0..=1`; generated heights are
    /// converted to metres relative to it.
    pub sea_level: f64,
    /// Ridged-uplift multiplier, `0..=0.6`.
    pub mountain_relief: f64,
    /// Strength of the inherited erosion passes, `0..=1`; `0` disables them.
    pub erosion_strength: f64,
}

impl Default for TerrainSettings {
    fn default() -> Self {
        Self {
            base_elevation: 0.29,
            continent_scale: 85.0,
            continent_octaves: 4,
            continent_strength: 0.56,
            regional_scale: 13.0,
            regional_octaves: 4,
            regional_strength: 0.08,
            detail_scale: 6.0,
            detail_octaves: 3,
            detail_strength: 0.02,
            noise_persistence: 0.5,
            noise_lacunarity: 2.0,
            sea_level: 0.32,
            mountain_relief: 0.32,
            erosion_strength: 0.45,
        }
    }
}

impl TerrainSettings {
    /// Whether every field is finite and inside its documented range.
    ///
    /// Checkpoint load re-validates settings, so this predicate is also the
    /// compatibility boundary for saved worlds.
    pub fn valid(self) -> bool {
        [
            self.base_elevation,
            self.sea_level,
            self.noise_persistence,
            self.erosion_strength,
        ]
        .into_iter()
        .all(|v| (0.0..=1.0).contains(&v))
            && (0.0..=0.6).contains(&self.mountain_relief)
            && [self.continent_scale, self.regional_scale, self.detail_scale]
                .into_iter()
                .all(|scale| scale.is_finite() && scale > 0.0)
            && [
                self.continent_octaves,
                self.regional_octaves,
                self.detail_octaves,
            ]
            .into_iter()
            .all(|n| n > 0)
            && [
                self.continent_strength,
                self.regional_strength,
                self.detail_strength,
            ]
            .into_iter()
            .all(|v| v.is_finite() && v >= 0.0)
            && self.noise_lacunarity.is_finite()
            && self.noise_lacunarity >= 1.0
    }
}

#[derive(Clone, Copy)]
struct Footprint {
    center: DVec3,
    major: DVec3,
    minor: DVec3,
    length: f64,
    breadth: f64,
}

/// Generated initial state, indexed by physical cell ID.
pub struct InitialTerrain {
    /// Initial bed height in metres relative to [`TerrainSettings::sea_level`].
    pub height_m: Vec<f64>,
    /// Initial continental crust fraction per cell, in `[0, 1]`.
    pub continental_fraction: Vec<f64>,
}

impl InitialTerrain {
    /// Generate the reference continents, shelves and inherited relief for a seed.
    ///
    /// Returns `None` if `settings` is invalid. The result depends only on
    /// `seed`, `settings` and the mesh frequency; it is deterministic across runs.
    pub fn generate(mesh: &Icosphere, seed: i32, settings: TerrainSettings) -> Option<Self> {
        if !settings.valid() {
            return None;
        }
        let mut elevation = Vec::with_capacity(mesh.cells().len());
        let mut continental_fraction = Vec::with_capacity(mesh.cells().len());
        let shapes = footprints(seed, settings.continent_scale);
        let noise_salt = Random::from_seed(seed).word();
        for cell in mesh.cells() {
            let (height, continent) = sample(cell.center, &shapes, noise_salt, settings);
            elevation.push(height);
            continental_fraction.push(continent);
        }
        if settings.erosion_strength > 0.0 {
            erode(mesh, &mut elevation, settings);
        }
        let height_m = elevation
            .into_iter()
            .map(|h| (h - settings.sea_level) * METRES_PER_TERRAIN_UNIT)
            .collect();
        Some(Self {
            height_m,
            continental_fraction,
        })
    }
}

fn footprints(seed: i32, scale: f64) -> Vec<Footprint> {
    let mut random = Random::from_seed(seed ^ 0x36ac71);
    let continent_count = random.index(2, 5);
    let block_scale = scale * 0.76 * (3.0 / f64::from(continent_count)).sqrt();
    let mut shapes = Vec::new();
    let mut centers: Vec<DVec3> = Vec::new();
    for continent in 0..continent_count {
        let length = (block_scale * random.range(0.50, 0.76)).min(1.25 * LEGACY_RADIUS);
        let breadth = block_scale * random.range(0.30, 0.46);
        let mut best = (DVec3::ZERO, f64::NEG_INFINITY);
        for _ in 0..if continent == 0 { 1 } else { 24 } {
            let lon = random.range(-PI, PI);
            let lat = random.range(-1.0, 1.0).asin();
            let candidate = DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin());
            let separation = centers
                .iter()
                .map(|p| candidate.dot(*p).clamp(-1.0, 1.0).acos())
                .reduce(f64::min)
                .unwrap_or_default();
            if separation > best.1 {
                best = (candidate, separation);
            }
        }
        let center = best.0;
        centers.push(center);
        let lon = center.y.atan2(center.x);
        let lat = center.z.clamp(-1.0, 1.0).asin();
        let east = DVec3::new(-lon.sin(), lon.cos(), 0.0);
        let north = DVec3::new(-lat.sin() * lon.cos(), -lat.sin() * lon.sin(), lat.cos());
        let angle = random.range(0.0, TAU);
        let major = (east * angle.cos() + north * angle.sin()).normalize();
        let minor = center.cross(major).normalize();
        shapes.push(Footprint {
            center,
            major,
            minor,
            length,
            breadth,
        });
        let side = if random.boolean() { 1.0 } else { -1.0 };
        let along = random.range(-0.55, 0.55) * length;
        let across = side * breadth * random.range(0.70, 1.05);
        let lobe_angle = (angle + random.range(-1.4, 1.4)) - angle;
        let offset = |along: f64, across: f64| {
            (center + major * (along / LEGACY_RADIUS) + minor * (across / LEGACY_RADIUS))
                .normalize()
        };
        let lobe_center = offset(along, across);
        let lobe_major = (major * lobe_angle.cos() + minor * lobe_angle.sin()).normalize();
        shapes.push(Footprint {
            center: lobe_center,
            major: lobe_major,
            minor: lobe_center.cross(lobe_major).normalize(),
            length: length * random.range(0.38, 0.61),
            breadth: breadth * random.range(0.45, 0.72),
        });
        let margin = -side * breadth;
        let chain_start = random.range(-0.85, 0.2);
        for island in 0..random.index(2, 6) {
            let island = f64::from(island);
            let size = scale * 0.76 * random.range(0.035, 0.095);
            let center = offset(
                length * (chain_start + island * 0.26),
                margin * (1.42 + 0.32 * island.cos()),
            );
            shapes.push(Footprint {
                center,
                major,
                minor: center.cross(major).normalize(),
                length: size * 1.6,
                breadth: size,
            });
        }
    }
    shapes
}

fn sample(point: DVec3, shapes: &[Footprint], salt: u32, settings: TerrainSettings) -> (f64, f64) {
    let fractal = |salt: u32, octaves: u8, scale: f64| {
        let mut frequency = LEGACY_CIRCUMFERENCE / scale;
        let mut amplitude = 1.0;
        let mut weight = 0.0;
        let mut sum = 0.0;
        for octave in 0..u32::from(octaves) {
            sum += value_noise(point * frequency, salt.wrapping_add(octave * 997)) * amplitude;
            weight += amplitude;
            amplitude *= settings.noise_persistence;
            frequency *= settings.noise_lacunarity;
        }
        sum / weight
    };
    let broad = fractal(salt, settings.continent_octaves, settings.continent_scale);
    let regional = fractal(
        salt.wrapping_add(71),
        settings.regional_octaves,
        settings.regional_scale,
    );
    let detail = fractal(
        salt.wrapping_add(191),
        settings.detail_octaves,
        settings.detail_scale,
    );
    let mut coast: f64 = -1.0;
    for shape in shapes {
        let dot = shape.center.dot(point).clamp(-1.0, 1.0);
        let angle = dot.acos();
        let length = (1.0 - dot * dot).max(0.0).sqrt();
        let tangent = if length > 1e-8 {
            (point - shape.center * dot) / length
        } else {
            DVec3::ZERO
        };
        let along = angle * LEGACY_RADIUS * tangent.dot(shape.major) / shape.length;
        let across = angle * LEGACY_RADIUS * tangent.dot(shape.minor) / shape.breadth;
        coast = coast.max(
            (1.0 - (along * along + across * across).sqrt())
                * (shape.breadth / (settings.continent_scale * 0.24)).min(1.0),
        );
    }
    coast += 0.27 * broad + 0.10 * regional;
    let continental_fraction = ((coast + 0.34) / 0.28).clamp(0.0, 1.0);
    let platform = coast.clamp(-0.55, 0.60);
    let abyss = ((-coast - 0.13) / 0.60).clamp(0.0, 1.0);
    let interior = (coast / 0.34).clamp(0.0, 1.0);
    let base = 0.027 + 0.26 * platform - 0.21 * abyss * abyss + 0.06 * abyss * broad;
    let ridge = (1.0 - (regional + 0.22 * detail).abs())
        .clamp(0.0, 1.0)
        .powi(2);
    let uplift = settings.mountain_relief
        * (settings.continent_strength / 0.56)
        * interior
        * (0.14 * regional.abs() + 0.10 * ridge);
    let roughness = 0.14 + 0.27 * interior + 0.5 * (uplift / 0.25).clamp(0.0, 1.0);
    let height = settings.base_elevation
        + settings.continent_strength * base
        + uplift
        + regional * settings.regional_strength * roughness
        + detail * settings.detail_strength * roughness;
    (height.clamp(0.0, 1.0), continental_fraction)
}

/// Deterministic 3-D value noise in `[-1, 1]`.
///
/// `point` is in lattice units (one unit per lattice cell) and `seed` salts the
/// hash. This is a pure function with no RNG state; changing its constants
/// changes every generated world and the legacy fixture comparison.
pub fn value_noise(point: DVec3, seed: u32) -> f64 {
    let base = point.floor();
    let fade = (point - base).map(|v| v * v * v * (v * (v * 6.0 - 15.0) + 10.0));
    let [ix, iy, iz] = base.to_array().map(|v| v as i32 as u32);
    let lattice = |dx: u32, dy: u32, dz: u32| {
        let mut n = ix
            .wrapping_add(dx)
            .wrapping_mul(374_761_393)
            .wrapping_add(iy.wrapping_add(dy).wrapping_mul(668_265_263))
            .wrapping_add(iz.wrapping_add(dz).wrapping_mul(1_442_695_041))
            .wrapping_add(seed.wrapping_mul(1_274_126_177));
        n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
        n ^= n >> 16;
        (f64::from(n) / f64::from(u32::MAX)) * 2.0 - 1.0
    };
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let layer = |z| {
        lerp(
            lerp(lattice(0, 0, z), lattice(1, 0, z), fade.x),
            lerp(lattice(0, 1, z), lattice(1, 1, z), fade.x),
            fade.y,
        )
    };
    lerp(layer(0), layer(1), fade.z)
}

fn erode(mesh: &Icosphere, elevation: &mut [f64], settings: TerrainSettings) {
    let cells = mesh.cells();
    let radius_ratio = LEGACY_RADIUS / PLANET_RADIUS_M;
    let mut change = vec![0.0; cells.len()];
    for _ in 0..3 {
        change.fill(0.0);
        for (i, cell) in cells.iter().enumerate() {
            if elevation[i] <= settings.sea_level {
                continue;
            }
            let mut excess = 0.0;
            let mut destination = None;
            for &j in cell.neighbors() {
                let j = j as usize;
                let distance = mesh.distance_m(i, j) * radius_ratio;
                let drop = elevation[i] - elevation[j] - 0.035 * distance;
                if drop > excess {
                    excess = drop;
                    destination = Some(j);
                }
            }
            if let Some(j) = destination {
                let transfer = excess
                    * (0.8 / cell.neighbors().len() as f64).min(0.1)
                    * settings.erosion_strength;
                change[i] -= transfer;
                change[j] += transfer * cell.area_m2 / cells[j].area_m2;
            }
        }
        for (height, &delta) in elevation.iter_mut().zip(&change) {
            *height += delta;
        }
    }
    let ocean: Vec<_> = elevation.iter().map(|&h| h < settings.sea_level).collect();
    let bed_m: Vec<_> = elevation
        .iter()
        .map(|h| h * METRES_PER_TERRAIN_UNIT)
        .collect();
    let drainage = Drainage::build(mesh, &bed_m, &ocean).expect("generated bed is finite");
    let original = elevation.to_vec();
    let average_area_m2 = SURFACE_AREA_M2 / cells.len() as f64;
    for &i in drainage.upstream_first.iter().rev() {
        let i = i as usize;
        let Some(j) = drainage.receiver[i].map(|j| j as usize) else {
            continue;
        };
        if original[i] <= settings.sea_level || original[j] >= original[i] {
            continue;
        }
        let area_m2 = f64::from(drainage.upstream_land_cells[i]) * average_area_m2;
        let coefficient = settings.erosion_strength * 0.12 * area_m2.sqrt() / mesh.distance_m(i, j);
        let target = (original[i] + coefficient * elevation[j].max(settings.sea_level))
            / (1.0 + coefficient);
        elevation[i] = target
            .max(settings.sea_level)
            .max(original[i] - 0.10 * settings.erosion_strength);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_topology_terrain_and_routing() {
        let fixtures = [
            (
                31742,
                1,
                include_str!("../../../tests/fixtures/legacy/31742-f1-y0.csv"),
            ),
            (
                60821,
                2,
                include_str!("../../../tests/fixtures/legacy/60821-f2-y0.csv"),
            ),
        ];
        for (seed, frequency, csv) in fixtures {
            let mesh = Icosphere::new(frequency).unwrap();
            let generated =
                InitialTerrain::generate(&mesh, seed, TerrainSettings::default()).unwrap();
            let rows: Vec<Vec<_>> = csv
                .lines()
                .skip(3)
                .map(|row| row.split(',').collect())
                .collect();
            let reference_bed: Vec<f64> = rows.iter().map(|row| row[13].parse().unwrap()).collect();
            let reference_ocean: Vec<bool> =
                rows.iter().map(|row| row[14].parse().unwrap()).collect();
            let drainage = Drainage::build(&mesh, &reference_bed, &reference_ocean).unwrap();
            for (i, row) in rows.iter().enumerate() {
                let float = |col: usize| row[col].parse::<f64>().unwrap();
                let cell = &mesh.cells()[i];
                assert!(
                    cell.center
                        .distance(DVec3::new(float(1), float(2), float(3)))
                        < 1e-13
                );
                assert!((cell.area_m2 / SURFACE_AREA_M2 - float(4)).abs() < 1e-14);
                for j in 0..3 {
                    assert_eq!(cell.corners[j], row[5 + j].parse::<u32>().unwrap());
                    assert_eq!(cell.edge_neighbors()[j], row[8 + j].parse::<u32>().unwrap());
                }
                assert!(
                    (generated.height_m[i] - float(11)).abs() < 1e-8,
                    "seed {seed}, cell {i}, rust {}, kotlin {}",
                    generated.height_m[i],
                    float(11)
                );
                assert!((generated.continental_fraction[i] - float(12)).abs() < 1e-12);
                assert_eq!(
                    drainage.receiver[i].map_or(-1, |i| i as i32),
                    row[24].parse::<i32>().unwrap()
                );
                assert_eq!(drainage.upstream_first[i], row[25].parse::<u32>().unwrap());
            }
        }
    }
}
