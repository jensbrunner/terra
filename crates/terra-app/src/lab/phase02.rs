//! Frozen Phase 02 pre-regional DEM, used only as the “before” column in the
//! macro-map comparison.
//!
//! This is deliberately not the production terrain path: it reconstructs the
//! relief that existed before macro conditioning and regional erosion, so the
//! contact sheet can show what conditioning changed. It reads the physical bed,
//! drainage receivers/areas and seed from the snapshot, and applies fixed
//! multi-band value noise plus coarse channel incision. Because it is a historical
//! baseline, do not “fix”, retune or route it through `terra-landscape`; a change
//! here invalidates every earlier comparison image.
//!
//! See `PLAN/results/03-RESULTS.md` and `PLAN/results/04-RESULTS.md`.

use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSnapshot, terrain::value_noise};

/// Borrowed snapshot view that evaluates the frozen comparison DEM.
pub(super) struct Phase02<'a> {
    pub snapshot: &'a WorldSnapshot,
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Phase02<'_> {
    /// Multi-band relief above `base`, with resolution-dependent weights.
    ///
    /// `spacing_m` suppresses bands the output grid cannot resolve; pass `0.0` for
    /// the full-detail raster. Ruggedness and mountain weight ramp in with
    /// elevation, and sub-datum sites get a subdued seabed instead of ridges.
    fn relief_bands(&self, p: DVec3, base: f64, spacing_m: f64) -> f64 {
        let seed = self.snapshot.settings.seed as u32;
        let ruggedness = smoothstep((base + 50.0) / 570.0);
        let mountain = smoothstep((base - 480.0) / 1550.0).sqrt();
        let warp = DVec3::new(
            value_noise(p * 47.0, seed.wrapping_add(3)),
            value_noise(p * 47.0, seed.wrapping_add(41)),
            value_noise(p * 47.0, seed.wrapping_add(83)),
        ) * 0.008;
        let q = p + warp;
        let resolved =
            |frequency| 1.0 - smoothstep((spacing_m * frequency / PLANET_RADIUS_M - 0.25) / 0.40);
        let band = |frequency, salt| {
            let weight = resolved(frequency);
            if weight == 0.0 {
                0.0
            } else {
                weight * value_noise(q * frequency, seed.wrapping_add(salt))
            }
        };
        let broad = band(132.0, 623);
        let ridge_weight = resolved(420.0);
        let ridge = if ridge_weight > 0.0 {
            let fold =
                0.64 * value_noise(q * 420.0, seed.wrapping_add(15)) + 0.36 * band(897.0, 127);
            ridge_weight * ((1.0 - fold.abs()).powi(3) - 0.38)
        } else {
            0.0
        };
        let hills = band(1530.0, 81);
        let gullies = band(5800.0, 108);
        let ridge_relief = ruggedness
            * (130.0 * broad + 85.0 * ridge + 48.0 * hills + 18.0 * gullies)
            + mountain * (610.0 * broad + 1300.0 * ridge + 310.0 * hills + 110.0 * gullies);
        let seabed = if base < 0.0 {
            84.0 * broad + 15.0 * hills
        } else {
            13.0 * hills
        };
        seabed + ridge_relief
    }

    /// Frozen DEM height at direction `p` for a given physical `base` bed.
    ///
    /// Adds fine noise and, on land between 0 and 2,400 m, the coarse channel
    /// incision. The `smoothstep(|base| / 285)` fade keeps ocean and high peaks from
    /// receiving the same detail as low land.
    pub(super) fn bed_with_base(&self, p: DVec3, base: f64) -> f64 {
        let seed = self.snapshot.settings.seed as u32;
        let smaller = value_noise(p * 26_000.0, seed.wrapping_add(612));
        let soil = value_noise(p * 165_000.0, seed.wrapping_add(991));
        let channel = if base > 0.0 && base < 2400.0 {
            self.coarse_channel(p)
        } else {
            0.0
        };
        let micro = value_noise(p * 1_425_000.0, seed.wrapping_add(12_291));
        base + smoothstep(base.abs() / 285.0)
            * (self.relief_bands(p, base, 0.0) + 2.5 * smaller + 0.45 * soil + 0.38 * micro
                - channel)
    }

    /// Coarse channel incision along the physical drainage graph.
    ///
    /// Only receivers with at least 2×10¹⁰ m² contributing area and a descending
    /// bed are considered; the incision width grows with area and the depth is a
    /// smoothstep of the distance to the segment. This is the old coarse-channel
    /// look, not the regional solver.
    fn coarse_channel(&self, p: DVec3) -> f64 {
        let mesh = &self.snapshot.surface;
        let (cell, _) = mesh.locate(p).unwrap();
        let candidates = std::iter::once(cell).chain(
            mesh.cells()[cell]
                .edge_neighbors()
                .iter()
                .map(|&id| id as usize),
        );
        let mut incision: f64 = 0.0;
        for i in candidates {
            let Some(j) = self.snapshot.drainage.receiver[i].map(|i| i as usize) else {
                continue;
            };
            let area = self.snapshot.drainage.land_area_m2[i];
            if area < 2e10 || self.snapshot.bed_m[i] < self.snapshot.bed_m[j] {
                continue;
            }
            let a = mesh.cells()[i].center;
            let b = mesh.cells()[j].center;
            let delta = b - a;
            let at = (p - a).dot(delta) / delta.length_squared();
            let closest = (a + delta * at.clamp(0.0, 1.0)).normalize();
            let width_m = (440.0 + 1250.0 * (area / 1e11).sqrt()).clamp(600.0, 5100.0);
            let distance = p.distance(closest) * PLANET_RADIUS_M;
            let valley = (1.0 - distance / width_m).clamp(0.0, 1.0);
            incision = incision.max(smoothstep(valley) * (28.0 + width_m * 0.021));
        }
        incision
    }
}
