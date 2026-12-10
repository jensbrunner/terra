//! Continuous visual fields sampled from the physical snapshot.
//!
//! [`sample_environment`] blends the authoritative `WorldSnapshot::bed_m` and
//! per-cell [`ClimateCell`] data into a smooth [`EnvironmentSample`] for
//! appearance, ecology and vegetation. It uses the same shared-corner
//! interpolation as the core, so samples stay continuous across icosphere edges
//! and cube seams.
//!
//! # Scope: physical bed, not reconstructed relief
//!
//! This module reads the **physical** snapshot bed and climate unchanged. It
//! adds no macro or regional relief. [`EnvironmentSample::base_bed_m`] is
//! therefore not the displayed ground height: callers such as
//! `OrbitalAppearance` combine it with the macro parent and regional slope,
//! while geometry, picking, collision and plant placement use the canonical
//! reconstructed bed. Never use `base_bed_m` as the final displayed elevation.
//!
//! # Units
//!
//! * Heights are metres relative to the snapshot sea datum.
//! * Temperatures are degrees Celsius; precipitation, runoff, snow and soil
//!   water are millimetres (water equivalent).
//! * Fractions are dimensionless in `0..=1`.
//! * Wind is a tangent vector in metres per second in the global Cartesian
//!   frame.
//!
//! # Invariants
//!
//! * Land and ocean climate means are accumulated in separate domains and only
//!   blended across a narrow coastal band, so ocean temperatures cannot cool a
//!   coastal land sample or vice versa.
//! * A domain fades out when its support vanishes, so a low-relief stencil
//!   cannot divide by zero or invent a missing land/ocean mean.
//! * Visual snow, cover and grounded ice fade to zero at sea level. They never
//!   modify the physical snapshot.
//!
//! See `docs/04-landscape.md` §6.

use glam::DVec3;
use terra_core::simulation::{ClimateCell, WorldSnapshot};

/// Visual and ecological intensives in the planet-fixed frame.
///
/// Every height is relative to the snapshot sea datum. The struct is a
/// synchronous, interpolated view of the physical snapshot; it carries no
/// reconstructed relief and no display LOD state.
#[derive(Clone, Copy, Debug, Default)]
pub struct EnvironmentSample {
    /// Area-weighted physical bed height in metres. Not the displayed bed.
    pub base_bed_m: f64,
    /// Land-domain mean bed used as the reference for the visual lapse rate.
    pub land_reference_bed_m: f64,
    /// Instantaneous air temperature in degrees Celsius.
    pub temperature_c: f64,
    /// Annual-mean air temperature in degrees Celsius.
    pub annual_temperature_c: f64,
    /// Annual precipitation in millimetres per year.
    pub annual_precipitation_mm: f64,
    /// Annual runoff in millimetres per year.
    pub annual_runoff_mm: f64,
    /// Physical tree fraction after coastal fade and cover normalization.
    pub tree_fraction: f64,
    /// Physical grass fraction after coastal fade and cover normalization.
    pub grass_fraction: f64,
    /// Seasonal snow depth in millimetres (water equivalent).
    pub snow_mm: f64,
    /// Grounded ice thickness in metres, faded at the coast.
    pub grounded_ice_m: f64,
    /// Sea-ice fraction in `0..=1`.
    pub sea_ice_fraction: f64,
    /// Soil water in millimetres, faded at the coast.
    pub soil_water_mm: f64,
    /// Tangent vector in global Cartesian coordinates, in metres per second.
    pub wind_m_s: DVec3,
}

impl EnvironmentSample {
    /// Apply the visual lapse adjustment only to relief relative to the land
    /// climate samples.
    ///
    /// The physical climate already carries its own lapse through the core. This
    /// derived `0.0055 °C/m` adjustment exists so fine reconstructed relief can
    /// look colder than the coarse cell mean. It is used by appearance and snow
    /// cover, never fed back into the simulation.
    pub fn exposed_temperature_c(self, bed_m: f64) -> f64 {
        self.temperature_c - 0.0055 * (bed_m - self.land_reference_bed_m)
    }

    /// Visual snow cover in `0..=1` at `bed_m`.
    ///
    /// Combines snow depth, a cold-temperature gate and a fade toward sea level.
    /// This is a palette input, not a physical snow or hydrology budget.
    pub fn snow_cover(self, bed_m: f64) -> f64 {
        let cold = feather((2.0 - self.exposed_temperature_c(bed_m)) / 5.0);
        feather((self.snow_mm / 120.0).sqrt()) * cold * feather(bed_m / 45.0)
    }
}

/// Smoothstep clamp used by every visual blend in this crate.
pub(crate) fn feather(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Build a tangent wind vector from a cell's east/north components.
///
/// The east basis is `Z × p`; at a pole it degenerates and falls back to `Y`, but
/// the result is projected back onto the tangent plane by the caller.
pub(crate) fn wind(p: DVec3, c: ClimateCell) -> DVec3 {
    let east = DVec3::Z.cross(p).try_normalize().unwrap_or(DVec3::Y);
    c.east_m_s * east + c.north_m_s * p.cross(east)
}

/// Accumulator for one side of the coastal land/ocean blend.
#[derive(Default)]
struct Domain {
    /// Sum of interpolation weight × cell area, in m².
    weight: f64,
    /// Area-weighted bed moment.
    bed_m: f64,
    temperature_c: f64,
    annual_temperature_c: f64,
    precipitation_mm: f64,
}

impl Domain {
    fn add(&mut self, w: f64, area: f64, bed: f64, c: ClimateCell) {
        let w = w * area;
        self.weight += w;
        self.bed_m += w * bed;
        self.temperature_c += w * c.temperature_c;
        self.annual_temperature_c += w * c.annual_temperature_c;
        self.precipitation_mm += w * c.annual_precipitation_mm;
    }
}

/// Sample continuous display fields and return the categorical containing-cell ID.
///
/// The bed is the core reconstruction unchanged; it is not the canonical
/// reconstructed bed. Land and marine climate means are accumulated separately
/// with cell-area weighting and blended across a 60 m sea-relative transition
/// centred on the physical coastline. The returned `usize` is the cell whose
/// interpolation tap dominates, for callers that need a categorical identity
/// alongside the smooth sample.
///
/// Returns `None` for a zero or non-finite direction.
pub fn sample_environment(
    world: &WorldSnapshot,
    direction: DVec3,
) -> Option<(EnvironmentSample, usize)> {
    let mut sample = EnvironmentSample::default();
    let mut land = Domain::default();
    let mut ocean = Domain::default();
    let grid = &world.surface;
    let id = grid.visit_interpolation(direction, |i, w| {
        if w == 0.0 {
            return;
        }
        let bed = world.bed_m[i];
        let c = world.climate[i];
        let cell = &grid.cells()[i];
        sample.base_bed_m += w * bed;
        sample.wind_m_s += w * wind(cell.center, c);
        // Classify by physical bed sign only. Land cover/ice terms accumulate in
        // the land domain; sea ice belongs to the ocean domain.
        if bed >= 0.0 {
            land.add(w, cell.area_m2, bed, c);
            sample.grounded_ice_m += w * c.grounded_ice_m;
            sample.annual_runoff_mm += w * c.annual_runoff_mm;
            sample.tree_fraction += w * c.tree_fraction;
            sample.grass_fraction += w * c.grass_fraction;
            sample.snow_mm += w * c.snow_mm;
            sample.soil_water_mm += w * c.soil_water_mm;
        } else {
            ocean.add(w, cell.area_m2, bed, c);
            sample.sea_ice_fraction += w * c.sea_ice_fraction;
        }
    })?;
    // Interpolated wind can have a small radial component; project it back onto
    // the tangent plane using a robustness-normalized direction.
    let p = (direction / direction.abs().max_element()).normalize();
    sample.wind_m_s -= p * p.dot(sample.wind_m_s);
    // Coastal blend: 0 at 30 m below the datum, 1 at 30 m above it, so the
    // 60 m transition is centred on sea level.
    let land_mix = feather((sample.base_bed_m + 30.0) / 60.0);
    // Fade a domain out as its support vanishes, even in an all-low-relief stencil.
    let area = land.weight + ocean.weight;
    let l = land_mix * feather(20.0 * land.weight / area);
    let o = (1.0 - land_mix) * feather(20.0 * ocean.weight / area);
    let mean = |a: f64, b: f64| {
        let land_mean = a / land.weight.max(f64::MIN_POSITIVE);
        let ocean_mean = b / ocean.weight.max(f64::MIN_POSITIVE);
        if l + o > 0.0 {
            (l * land_mean + o * ocean_mean) / (l + o)
        } else {
            (a + b) / area
        }
    };
    sample.temperature_c = mean(land.temperature_c, ocean.temperature_c);
    sample.annual_temperature_c = mean(land.annual_temperature_c, ocean.annual_temperature_c);
    sample.annual_precipitation_mm = mean(land.precipitation_mm, ocean.precipitation_mm);
    sample.land_reference_bed_m = if land.weight > 0.0 {
        land.bed_m / land.weight
    } else {
        sample.base_bed_m
    };
    // Land-only terms fade from 0 at the datum to full strength by 30 m. This is
    // visual: it hides trees, snow and ice in the surf zone without changing the
    // physical climate budgets.
    let coast = feather(sample.base_bed_m / 30.0);
    // Renormalize tree/grass so the sum stays ≤ 1 where the physical fields
    // already overlap, then apply the coastal fade.
    let cover = (sample.tree_fraction + sample.grass_fraction).max(1.0);
    sample.tree_fraction = sample.tree_fraction.clamp(0.0, 1.0) * coast / cover;
    sample.grass_fraction = sample.grass_fraction.clamp(0.0, 1.0) * coast / cover;
    sample.snow_mm *= coast;
    sample.soil_water_mm *= coast;
    sample.annual_runoff_mm *= coast;
    sample.grounded_ice_m *= coast;
    sample.sea_ice_fraction = sample.sea_ice_fraction.clamp(0.0, 1.0);
    Some((sample, id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Face, TileKey};
    use terra_core::simulation::{Simulation, WorldSettings};

    fn world() -> WorldSnapshot {
        Simulation::new(WorldSettings {
            frequency: 3,
            ..Default::default()
        })
        .unwrap()
        .snapshot()
    }

    #[test]
    fn flat_bed_constants_and_snowline() {
        let mut w = world();
        let len = w.bed_m.len();
        w.bed_m = vec![500.0; len].into();
        let climate = std::sync::Arc::make_mut(&mut w.climate);
        for c in climate {
            c.temperature_c = 0.0;
            c.annual_temperature_c = 12.0;
            c.annual_precipitation_mm = 800.0;
            c.annual_runoff_mm = 300.0;
            c.tree_fraction = 0.3;
            c.grass_fraction = 0.4;
            c.snow_mm = 120.0;
            c.soil_water_mm = 100.0;
            c.grounded_ice_m = 2.0;
        }
        for p in [
            DVec3::Z,
            DVec3::NEG_Z,
            DVec3::ONE,
            DVec3::new(-1.0, 0.0, 1.0),
        ] {
            let c = sample_environment(&w, p).unwrap().0;
            assert!((c.base_bed_m - 500.0).abs() < 1e-8);
            assert!((c.annual_temperature_c - 12.0).abs() < 1e-8);
            assert!((c.annual_precipitation_mm - 800.0).abs() < 1e-8);
            assert!((c.annual_runoff_mm - 300.0).abs() < 1e-8);
            assert!((c.soil_water_mm - 100.0).abs() < 1e-8);
            assert!((c.grounded_ice_m - 2.0).abs() < 1e-8);
            assert!((c.tree_fraction - 0.3).abs() < 1e-8);
            assert!((c.grass_fraction - 0.4).abs() < 1e-8);
            assert_eq!(c.snow_cover(0.0), 0.0);
            assert!(c.snow_cover(499.0) < c.snow_cover(501.0));
            assert!(c.snow_cover(499.0) > 0.0 && c.snow_cover(501.0) < 1.0);
        }
        assert!(sample_environment(&w, DVec3::ZERO).is_none());
        assert!(sample_environment(&w, DVec3::NAN).is_none());
    }

    #[test]
    fn ramp_is_continuous_across_icosahedron_edges_and_cube_seams() {
        let mut w = world();
        w.bed_m = vec![500.0; w.bed_m.len()].into();
        for (cell, c) in w
            .surface
            .cells()
            .iter()
            .zip(std::sync::Arc::make_mut(&mut w.climate))
        {
            c.tree_fraction = (cell.center.x + 1.0) * 0.5;
            c.grass_fraction = 0.0;
            c.temperature_c = cell.center.y * 20.0;
            c.east_m_s = 10.0;
            c.north_m_s = 0.0;
        }
        // Every edge, including the edges of the original icosahedron.
        for (i, cell) in w.surface.cells().iter().enumerate() {
            let c = sample_environment(&w, cell.center).unwrap().0;
            assert!((c.tree_fraction - w.climate[i].tree_fraction).abs() < 1e-7);
            for (j, a) in cell.corners.iter().enumerate() {
                let b = cell.corners[(j + 1) % 3];
                // Use a point on the planar icosahedron edge, projected along the
                // cells' shared ray. Corners in the mesh are subdivided on this edge.
                let midpoint = (w.surface.vertices()[*a as usize]
                    + w.surface.vertices()[b as usize])
                    .normalize();
                let other = w.surface.cells()[cell.edge_neighbors()[j] as usize].center;
                let left = sample_environment(&w, midpoint.lerp(cell.center, 1e-7))
                    .unwrap()
                    .0;
                let right = sample_environment(&w, midpoint.lerp(other, 1e-7))
                    .unwrap()
                    .0;
                assert!((left.tree_fraction - right.tree_fraction).abs() < 1e-5);
                assert!((left.temperature_c - right.temperature_c).abs() < 1e-4);
            }
        }
        for face in Face::ALL {
            let key = TileKey::root(face);
            for row in 0..=9 {
                let p = key.sample(9, 9, row);
                let a = sample_environment(&w, p.lerp(key.center(), 1e-7))
                    .unwrap()
                    .0;
                let b = sample_environment(&w, p.lerp(key.center(), -1e-7))
                    .unwrap()
                    .0;
                assert!((0.0..=1.0).contains(&a.tree_fraction));
                assert!((a.tree_fraction - b.tree_fraction).abs() < 1e-5);
            }
        }
        let wrap = |y| {
            sample_environment(&w, DVec3::new(-1.0, y, 0.1))
                .unwrap()
                .0
                .wind_m_s
        };
        assert!(wrap(1e-8).distance(wrap(-1e-8)) < 1e-5);
        let polar_wind = sample_environment(&w, DVec3::Z).unwrap().0.wind_m_s;
        assert!(polar_wind.is_finite() && polar_wind.dot(DVec3::Z).abs() < 1e-9);
    }

    #[test]
    fn land_and_ocean_use_their_own_climates_and_cover() {
        let mut w = world();
        let mut heights = Vec::new();
        for (cell, c) in w
            .surface
            .cells()
            .iter()
            .zip(std::sync::Arc::make_mut(&mut w.climate))
        {
            let land = cell.center.x >= 0.0;
            heights.push(if land { 200.0 } else { -200.0 });
            c.temperature_c = if land { -25.0 } else { 30.0 };
            c.tree_fraction = 0.9;
            c.grass_fraction = 0.8;
            c.sea_ice_fraction = 0.6;
            c.grounded_ice_m = 10.0;
        }
        w.bed_m = heights.into();
        let mut land = 0;
        let mut ocean = 0;
        for j in -50..=50 {
            let p = DVec3::new(f64::from(j) / 50.0, 1.0, 0.1);
            let c = sample_environment(&w, p).unwrap().0;
            assert!(c.temperature_c.is_finite());
            assert!(c.tree_fraction + c.grass_fraction <= 1.0 + 1e-12);
            if c.base_bed_m > 30.0 {
                assert!((c.temperature_c + 25.0).abs() < 1e-8);
                land += 1;
            } else if c.base_bed_m < -30.0 {
                assert!((c.temperature_c - 30.0).abs() < 1e-8);
                assert_eq!(c.tree_fraction, 0.0);
                assert_eq!(c.grounded_ice_m, 0.0);
                ocean += 1;
            }
        }
        assert!(land > 0 && ocean > 0);
    }
}
