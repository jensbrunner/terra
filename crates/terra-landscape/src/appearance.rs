//! Orbital atlas colour and the shared material palette.
//!
//! [`OrbitalAppearance`] bakes a globe texture independent of terrain mesh
//! resolution. For each direction it samples continuous fields, the macro
//! parent and local relief, then mixes eight material families into land
//! reflectance and water reflectance. The same palette feeds regional terrain
//! vertex colours, so orbit and ground share one material vocabulary.
//!
//! # Encoding
//!
//! [`OrbitalAppearance::sample`] returns `[land, water]`:
//!
//! * `land.xyz` — linear RGB; `land.w` — squared perceptual roughness.
//! * `water.xyz` — linear RGB; `water.w` — sea-ice fraction.
//!
//! With `weights = true` the atlas “weights” view instead returns raw
//! per-family weights: `land.xyz` are representative family colours and
//! `land.w` is 0. This is a diagnostic encoding, not lit surface colour.
//!
//! # Palette version
//!
//! `PALETTE_VERSION` is part of `AppearanceKey` (see [`crate::Revisions`]).
//! Any change to these colours, reflectance curves or material families must
//! bump it so cached appearance rebuilds without touching geometry.
//!
//! # Invariants
//!
//! * Orbital cover fractions are each in `0..=1` and sum to 1.
//! * Sea ice belongs to the water sample, never to land cover.
//! * The atlas is derived display data: it writes no physical state and does
//!   not depend on the terrain mesh LOD.
//!
//! See `docs/04-landscape.md` §8.

use glam::{DVec3, Vec3, Vec4};
use terra_core::{PLANET_RADIUS_M, mesh::Icosphere, terrain::value_noise};

use crate::{EnvironmentSample, Landscape, fields::feather, sample_environment};

/// Version of the material palette and reflectance curves.
///
/// Participates in [`crate::AppearanceKey`]; bump whenever rendered colour
/// meaning changes.
pub(crate) const PALETTE_VERSION: u32 = 12;

/// Eight-way land-cover mixture shared by the orbital atlas and terrain.
///
/// Every fraction is dimensionless in `0..=1`; the eight values sum to 1.
/// `alluvium` is zero in the orbital atlas because that path has no regional
/// sediment, and non-zero in regional terrain ecology.
#[derive(Clone, Copy, Debug)]
pub struct EcologicalCover {
    /// Trees and dense woody cover.
    pub forest: f64,
    /// Grasses, herbs and low vegetation.
    pub herbaceous: f64,
    /// Dry scrub or sparse cover in warm, dry climates.
    pub dry_cover: f64,
    /// Exposed bedrock or scree; rises with grade and high relief.
    pub rock: f64,
    /// Bare soil between vegetation patches.
    pub soil: f64,
    /// Reconstructed sand/gravel deposition; zero in the orbital atlas.
    pub alluvium: f64,
    /// Seasonal snow, applied on top of the unfrozen land cover.
    pub snow: f64,
    /// Grounded ice, which also adds to solid geometry.
    pub land_ice: f64,
}

/// Filtered snow and ice coverage before elevation and glow adjustments.
#[derive(Clone, Copy, Default)]
struct FrozenCover {
    snow: f64,
    ice: f64,
}

impl FrozenCover {
    /// Convert snow depth (mm) and grounded ice (m) to saturating cover.
    fn from_depths(snow_mm: f64, ice_m: f64) -> Self {
        Self {
            snow: feather((snow_mm / 145.0).sqrt()),
            ice: feather(ice_m / 70.0),
        }
    }
}

/// Build the atlas-resolution land-cover mixture.
///
/// The mixture uses continuous visual fields. Rock exposure and soil provinces
/// are proxies derived from relief and climate, not lithology or drainage maps.
/// Unlike [`crate::ecology`], this path has no regional sediment, so `alluvium`
/// stays zero; the two reconstructions share [`surface_reflectance`] instead.
fn orbital_cover(
    field: EnvironmentSample,
    bed_m: f64,
    slope: f64,
    province: f64,
    texture: f64,
    frozen: FrozenCover,
) -> EcologicalCover {
    let wet =
        feather((field.annual_precipitation_mm + 0.35 * field.annual_runoff_mm - 130.0) / 950.0);
    let warm = feather((field.annual_temperature_c + 9.0) / 28.0);
    let soil_moisture = feather(field.soil_water_mm / 120.0);
    let rock = feather(
        (slope - 0.007) / 0.055 + feather((bed_m - 750.0) / 2600.0) * 0.55 + 0.35 * (texture - 0.5),
    );
    let coast = feather(bed_m / 45.0);
    let land_ice = frozen.ice.clamp(0.0, 1.0) * coast;
    let cold = feather((3.0 - field.exposed_temperature_c(bed_m)) / 8.0);
    let snow = frozen.snow.clamp(0.0, 1.0) * coast * cold;
    let snow = (snow + 0.55 * snow * (1.0 - snow) * (texture - 0.5)) * (1.0 - land_ice);
    let unfrozen = 1.0 - land_ice - snow;
    let habitable = unfrozen * (1.0 - rock);
    let forest = habitable
        * feather(
            field.tree_fraction * (1.65 + 0.45 * wet)
                + (province - 0.5) * wet * field.tree_fraction,
        );
    let herbaceous =
        (habitable - forest) * feather(1.6 * field.grass_fraction + 0.16 * soil_moisture * warm);
    let bare = habitable - forest - herbaceous;
    let dry_cover =
        bare * feather((1.0 - wet) * warm * (0.60 + 0.45 * province)) * feather(bed_m / 120.0);
    EcologicalCover {
        forest,
        herbaceous,
        dry_cover,
        rock: rock * unfrozen,
        soil: bare - dry_cover,
        alluvium: 0.0,
        snow,
        land_ice,
    }
}

/// Bakes the orbital globe texture from geographic samples.
///
/// The atlas consumer needs only a geographic sample, so a later morphology or
/// ecology source can replace this generator. Per-cell crust maturity and frozen
/// cover are precomputed once in [`OrbitalAppearance::new`]; the optional
/// spherical filter is built only when the requested spacing is fine enough to
/// resolve an ice margin.
pub struct OrbitalAppearance<'a> {
    landscape: &'a Landscape,
    cells: Vec<CellAppearance>,
    frozen_filter: Option<FrozenFilter>,
}

/// Per-physical-cell inputs reused for every atlas sample.
struct CellAppearance {
    /// Continental crust maturity in `0..=1`, from crust fraction and age.
    crust_maturity: f64,
    /// Snow/ice cover before atlas filtering; zero for ocean cells.
    frozen: FrozenCover,
}

impl<'a> OrbitalAppearance<'a> {
    /// Prepare per-cell appearance inputs and an optional frozen-cover filter.
    ///
    /// `spacing_m` is the approximate atlas sample spacing. The filter is built
    /// only when that spacing is finer than about 0.55 of the cell-neighbourhood
    /// radius, where the piecewise-linear climate stencil would otherwise show
    /// gradient turns at ice margins.
    pub fn new(landscape: &'a Landscape, spacing_m: f64) -> Self {
        let world = &landscape.snapshot;
        let grid = &world.surface;
        let cells: Vec<_> = grid
            .cells()
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let bed = &world.bed_m;
                let climate = world.climate[i];
                let geology = world.geology[i];
                CellAppearance {
                    crust_maturity: geology.continental_fraction * geology.crust_age_myr
                        / (geology.crust_age_myr + 350.0),
                    frozen: if bed[i] > 0.0 {
                        FrozenCover::from_depths(climate.snow_mm, climate.grounded_ice_m)
                    } else {
                        FrozenCover::default()
                    },
                }
            })
            .collect();
        let cell_spacing = (4.0 * std::f64::consts::PI / grid.cells().len() as f64).sqrt();
        let radius = 1.45 * cell_spacing;
        let frozen_filter = (spacing_m < 0.55 * radius * PLANET_RADIUS_M)
            .then(|| FrozenFilter::new(grid, radius, &cells));
        Self {
            landscape,
            cells,
            frozen_filter,
        }
    }

    /// Land RGB and squared perceptual roughness, then water RGB and sea-ice
    /// fraction.
    ///
    /// `spacing_m` gates scale-dependent detail and the frozen filter. The
    /// renderer supplies visibility from the same geometry used by picking, so
    /// this function carries no occlusion state.
    pub fn sample(&self, direction: DVec3, spacing_m: f64, weights: bool) -> [Vec4; 2] {
        let world = &self.landscape.snapshot;
        let (field, cell_id) = sample_environment(world, direction).expect("valid atlas direction");
        let parent = self
            .landscape
            .parent_sample(direction, field.base_bed_m, spacing_m);
        let bed = parent.bed_m;
        let structure = parent.conditioning;
        // Detail below the atlas sample spacing is suppressed; coarse atlas
        // samples therefore stay stable instead of aliasing reconstructed relief.
        let resolved = 1.0 - feather((spacing_m - 15_000.0) / 95_000.0);
        let positive_relief = feather((bed - parent.physical_bed_m + 35.0) / 330.0);
        let slope = structure.regional_grade
            + resolved
                * (structure.ruggedness * (1.0 - 0.7 * structure.plateau) * 0.015
                    + positive_relief * 0.025);
        let mut age = 0.0;
        let mut frozen = FrozenCover::default();
        world.surface.visit_interpolation(direction, |i, w| {
            let cell = &self.cells[i];
            age += w * cell.crust_maturity;
            // Filter coverage itself before applying the elevation/lapse adjustment.
            frozen.snow += w * cell.frozen.snow;
            frozen.ice += w * cell.frozen.ice;
        });
        if let Some(filter) = &self.frozen_filter
            && let Some(smooth) = filter.sample(direction, cell_id, &world.surface, &self.cells)
        {
            frozen = smooth;
        }
        let site = Site {
            field,
            bed,
            slope,
            age,
            drainage: parent.valley * feather(field.annual_runoff_mm / 410.0),
            erodibility: structure.erodibility,
            frozen,
        };
        palette(
            direction,
            site,
            world.settings.seed as u32,
            spacing_m,
            weights,
        )
    }
}

/// A compact spherical kernel removes the visible gradient turns of the
/// piecewise-linear climate stencil at optically sharp ice margins.
///
/// Built once per atlas bake. Each home cell keeps only neighbourhood cells
/// whose frozen cover differs from its own; a uniform neighbourhood needs no
/// filtering and stores an empty list.
struct FrozenFilter {
    radius: f64,
    sources: Vec<Vec<usize>>,
}

impl FrozenFilter {
    fn new(grid: &Icosphere, radius: f64, appearance: &[CellAppearance]) -> Self {
        let cells = grid.cells();
        let cell_radius = cells
            .iter()
            .flat_map(|cell| {
                cell.corners
                    .iter()
                    .map(|&v| cell.center.distance(grid.vertices()[v as usize]))
            })
            .fold(0.0_f64, f64::max);
        let reach = radius + cell_radius;
        // Search an extra cell diameter so the traversal can follow adjacency
        // around the cap. Retain every center that can influence the home cell.
        let search = reach + 2.0 * cell_radius;
        let mut visited = vec![usize::MAX; cells.len()];
        let mut pending = Vec::new();
        let sources = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let reference = appearance[i].frozen;
                let mut sources = Vec::new();
                let mut diverse = false;
                pending.push(i);
                visited[i] = i;
                while let Some(j) = pending.pop() {
                    let distance = cell.center.distance(cells[j].center);
                    if distance > search {
                        continue;
                    }
                    if distance <= reach {
                        sources.push(j);
                        let frozen = appearance[j].frozen;
                        diverse |= frozen.ice != reference.ice || frozen.snow != reference.snow;
                    }
                    for &neighbor in cells[j].edge_neighbors() {
                        let neighbor = neighbor as usize;
                        if visited[neighbor] != i {
                            visited[neighbor] = i;
                            pending.push(neighbor);
                        }
                    }
                }
                if diverse {
                    sources.sort_unstable();
                    sources
                } else {
                    Vec::new()
                }
            })
            .collect();
        Self { radius, sources }
    }

    fn sample(
        &self,
        direction: DVec3,
        cell: usize,
        grid: &Icosphere,
        appearance: &[CellAppearance],
    ) -> Option<FrozenCover> {
        let mut frozen = FrozenCover::default();
        let mut total = 0.0;
        if self.sources[cell].is_empty() {
            return Some(appearance[cell].frozen);
        }
        for &i in &self.sources[cell] {
            let source = &grid.cells()[i];
            let r = direction.distance(source.center) / self.radius;
            if r >= 1.0 {
                continue;
            }
            let taper = 1.0 - r;
            let weight = (taper * taper).powi(2) * (1.0 + 4.0 * r) * source.area_m2;
            frozen.snow += weight * appearance[i].frozen.snow;
            frozen.ice += weight * appearance[i].frozen.ice;
            total += weight;
        }
        (total > 0.0).then(|| FrozenCover {
            snow: frozen.snow / total,
            ice: frozen.ice / total,
        })
    }
}

/// Joined sample inputs for one atlas pixel.
struct Site {
    field: EnvironmentSample,
    /// Reconstructed parent bed used for appearance, not the canonical bed.
    bed: f64,
    slope: f64,
    age: f64,
    drainage: f64,
    erodibility: f64,
    frozen: FrozenCover,
}

/// Mix one atlas pixel into `[land, water]` reflectance.
fn palette(direction: DVec3, site: Site, seed: u32, spacing_m: f64, weights: bool) -> [Vec4; 2] {
    let Site {
        mut field,
        bed,
        slope,
        age,
        drainage,
        erodibility,
        frozen,
    } = site;
    field.soil_water_mm += 85.0 * drainage * feather(bed / 50.0);
    let metres = direction * PLANET_RADIUS_M;
    let province = (0.43
        + 0.21 * age
        + 0.25 * (erodibility - 0.5)
        + (0.39 * value_noise(metres / 710_000.0, seed))
            * (1.0 - feather((spacing_m / 710_000.0 - 0.3) / 0.25)))
    .clamp(0.0, 1.0);
    // Elongated, geographically fixed tonal bands in the exposed relief.
    let axis_scale = DVec3::new(0.64, 1.0, 1.45);
    let band = |wavelength, salt| {
        (0.5 * value_noise(metres * axis_scale / wavelength, seed.wrapping_add(salt)))
            * (1.0 - feather((spacing_m / wavelength - 0.24) / 0.25))
    };
    let texture = (0.5 + 0.79 * band(143_000.0, 93) + 0.44 * band(55_000.0, 581)).clamp(0.0, 1.0);
    let w = orbital_cover(field, bed, slope, province, texture, frozen);
    let water = crate::surface::water_reflectance(crate::WaterKind::Ocean, -bed as f32)
        .truncate()
        .extend(field.sea_ice_fraction as f32);

    let wetness = feather(field.soil_water_mm / 150.0);
    [
        surface_reflectance(w, field, province, texture - 0.5, wetness, weights),
        water,
    ]
}

/// Linear dielectric reflectance and roughness squared, mixed by area.
///
/// The eight inputs are the [`EcologicalCover`] fractions. `province`,
/// `variation` and `wetness` are `0..=1` tints. With `weights = true` the
/// function returns the raw family weights in RGB (using representative family
/// colours) and a zero roughness channel, for the diagnostic weights view.
/// Otherwise it returns lit linear RGB and squared perceptual roughness. The
/// orbital atlas and regional terrain share these material families and
/// roughness curves.
pub(crate) fn surface_reflectance(
    w: EcologicalCover,
    field: EnvironmentSample,
    province: f64,
    variation: f64,
    wetness: f64,
    weights: bool,
) -> Vec4 {
    let wet = feather((field.annual_precipitation_mm - 220.0) / 1500.0) as f32;
    let warm = feather((field.annual_temperature_c + 2.0) / 25.0) as f32;
    let moisture = wetness as f32;
    let p = province as f32;
    let variation = variation as f32;
    let (forest, grass, dry, rock, soil, alluvium, snow, ice) = if weights {
        (
            Vec3::new(0.02, 0.48, 0.05),
            Vec3::new(0.42, 0.8, 0.02),
            Vec3::new(0.72, 0.28, 0.0),
            Vec3::new(0.55, 0.12, 0.12),
            Vec3::new(0.25, 0.10, 0.03),
            Vec3::new(0.81, 0.48, 0.16),
            Vec3::ONE,
            Vec3::new(0.12, 0.52, 0.88),
        )
    } else {
        (
            Vec3::new(0.028, 0.071, 0.041).lerp(Vec3::new(0.044, 0.116, 0.048), warm)
                * (0.87 + 0.18 * wet + 0.36 * variation),
            Vec3::new(0.20, 0.194, 0.080).lerp(Vec3::new(0.092, 0.176, 0.054), wet)
                * (1.0 + 0.32 * variation),
            Vec3::new(0.25, 0.162, 0.078).lerp(Vec3::new(0.37, 0.28, 0.15), p),
            Vec3::new(0.108, 0.101, 0.093).lerp(Vec3::new(0.31, 0.263, 0.218), p)
                * (1.0 + 0.69 * variation),
            Vec3::new(0.36, 0.237, 0.137)
                .lerp(Vec3::new(0.50, 0.392, 0.26), p)
                .lerp(Vec3::new(0.20, 0.145, 0.089), 0.68 * wet + 0.29 * moisture)
                * (1.0 + 0.40 * variation),
            Vec3::new(0.39, 0.286, 0.172).lerp(Vec3::new(0.177, 0.105, 0.060), moisture)
                * (1.0 + 0.28 * variation),
            Vec3::new(0.79, 0.86, 0.92),
            Vec3::new(0.59, 0.73, 0.82).lerp(
                Vec3::new(0.81, 0.88, 0.92),
                feather(field.grounded_ice_m / 480.0) as f32,
            ),
        )
    };
    let materials = [
        (w.forest, forest, 0.96_f32),
        (w.herbaceous, grass, 0.89),
        (w.dry_cover, dry, 0.90),
        (w.rock, rock, 0.73 - 0.07 * moisture),
        (w.soil, soil, 0.94 - 0.19 * moisture),
        (w.alluvium, alluvium, 0.86 - 0.35 * moisture),
        (w.snow, snow, 0.92),
        (w.land_ice, ice, 0.43),
    ];
    materials
        .into_iter()
        .map(|(fraction, color, roughness)| {
            color.extend(if weights { 0.0 } else { roughness * roughness }) * fraction as f32
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbital_cover_is_normalized_and_respects_frozen_and_vegetated_surfaces() {
        let base = EnvironmentSample {
            annual_temperature_c: 18.0,
            annual_precipitation_mm: 1900.0,
            temperature_c: -7.0,
            tree_fraction: 0.8,
            grass_fraction: 0.2,
            ..Default::default()
        };
        let green = orbital_cover(base, 200.0, 0.002, 0.5, 0.5, FrozenCover::default());
        assert!(green.forest > 0.75);
        let snow = orbital_cover(
            EnvironmentSample {
                temperature_c: -6.0,
                ..base
            },
            200.0,
            0.002,
            0.5,
            0.5,
            FrozenCover::from_depths(300.0, 0.0),
        );
        let ice = orbital_cover(
            base,
            200.0,
            0.002,
            0.5,
            0.5,
            FrozenCover::from_depths(0.0, 120.0),
        );
        assert!(snow.snow > 0.9 && snow.land_ice == 0.0);
        assert_eq!(ice.land_ice, 1.0);
        for w in [green, snow, ice] {
            let layers = [
                w.forest,
                w.herbaceous,
                w.dry_cover,
                w.rock,
                w.soil,
                w.snow,
                w.land_ice,
            ];
            assert!(layers.iter().all(|&v| (0.0..=1.0).contains(&v)));
            assert!((layers.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        }
    }
    #[test]
    fn deep_ice_spreads_fractional_cover_across_a_shared_cell_edge() {
        use std::sync::Arc;
        use terra_core::simulation::{Simulation, WorldSettings};

        let mut world = Simulation::new(WorldSettings {
            frequency: 3,
            ..WorldSettings::default()
        })
        .unwrap()
        .snapshot();
        world.bed_m = vec![600.0; world.bed_m.len()].into();
        let climate = Arc::make_mut(&mut world.climate);
        for cell in climate.iter_mut() {
            cell.snow_mm = 0.0;
            cell.grounded_ice_m = 0.0;
        }
        climate[0].grounded_ice_m = 2600.0;
        let cell = &world.surface.cells()[0];
        let vertices = world.surface.vertices();
        let edge =
            (vertices[cell.corners[0] as usize] + vertices[cell.corners[1] as usize]).normalize();
        let center = cell.center;
        let terrain = Landscape::new(Arc::new(world));
        let appearance = OrbitalAppearance::new(&terrain, 25_000.0);
        let core = appearance.sample(center, 25_000.0, true)[0];
        let mixed = appearance.sample(edge, 25_000.0, true)[0];
        assert!(
            core.z > 0.60 && (0.12..0.55).contains(&mixed.z),
            "{core:?} {mixed:?}"
        );
        let a = appearance.sample((edge - center * 1e-7).normalize(), 25_000.0, true)[0];
        let b = appearance.sample((edge + center * 1e-7).normalize(), 25_000.0, true)[0];
        assert!((a - b).abs().max_element() < 1e-5);
    }
}
