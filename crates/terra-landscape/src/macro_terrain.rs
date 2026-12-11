//! Geology-conditioned macro surface and drainage.
//!
//! This is the first reconstruction stage. It builds a planet-fixed parent bed
//! that adds unresolved relief to the authoritative physical bed without
//! changing its large-scale geography. The result is anchored to a `BedKey` and
//! reused while that key is current.
//!
//! # Pipeline order
//!
//! For every physical cell [`MacroTerrain::new`] derives a [`Conditioning`]
//! field from the bed, its three edge neighbours and the plate state, then:
//!
//! 1. smooths the field twice across the physical mesh (0.48 self plus 0.52
//!    area-weighted neighbours) so belts and forelands extend inland;
//! 2. evaluates a structural bed from coast/shelf noise, warped fold belts and
//!    inherited provinces (`structural_bed`);
//! 3. routes coarse macro drainage over that bed (`macro_drainage`);
//! 4. adds a cubic Hermite correction from `macro_spline`, clamped to ±360 m;
//! 5. carves valleys up to 145 m and clamps the final bed.
//!
//! # Physical vs reconstructed
//!
//! [`MacroSample::physical_bed_m`] is the authoritative core bed.
//! [`MacroSample::bed_m`] is the reconstructed parent bed used by later stages
//! and the canonical surface. Reconstruction is a plausible interpolation, not
//! extra physics.
//!
//! # Invariants and units
//!
//! * Sampling is deterministic: the same direction and `BedKey` give the same
//!   bed and conditioning bits at any spacing, including on shared and nested
//!   cube edges. Only the spacing-filtered `valley` value varies.
//! * The final bed stays within ±900 m of `physical_bed_m`. Beyond ±85 m from
//!   the physical shoreline the land/sea sign is also preserved; the ±900 m
//!   bounded relief cannot invent a different continent.
//! * `spacing_m` only filters the material `valley` influence; it never changes
//!   `bed_m`.
//! * Heights are metres relative to the snapshot sea datum; directions are unit
//!   planet-fixed vectors. Most [`Conditioning`] fields are dimensionless
//!   descriptors, except `regional_grade` (m/m).
//!
//! `Conditioning::across_strike_cross_terms` is carried for completeness and is
//! not currently consumed by `structural_bed`; only the diagonal
//! `across_strike` axis orients folds.
//!
//! See `docs/04-landscape.md` §2.

use std::sync::{Arc, OnceLock};

use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M, mesh::Icosphere, simulation::WorldSnapshot, tectonics::Boundary,
    terrain::value_noise,
};

use crate::{
    BedKey, TileKey,
    fields::feather,
    macro_drainage::{
        self, BasinId, BoundaryCrossing, MacroDrainage, Outlet, OutletKind, Reach, ReachId,
    },
    macro_spline::ReliefSpline,
};

/// Dimensionless geological descriptors, except for RMS grade (metres/metre).
///
/// One value per physical cell, interpolated to an arbitrary direction by the
/// same shared-corner scheme as the core mesh. Values are derived from the
/// physical bed and plate state; they describe the reconstruction, not new
/// simulation state.
#[derive(Clone, Copy, Debug, Default)]
pub struct Conditioning {
    /// Collision, subduction and convergence intensity in `0..=1`.
    pub deformation: f64,
    /// Combined local grade and deformation in `0..=1`, reduced on plateaus.
    pub ruggedness: f64,
    /// Elevated, low-gradient interior in `0..=1`.
    pub plateau: f64,
    /// Low, concave, relatively smooth land in `0..=1`.
    pub foreland: f64,
    /// Material susceptibility to erosion in `0..=1`; raised in broad valleys.
    pub erodibility: f64,
    /// RMS local slope over the three edge neighbours, in metres per metre.
    pub regional_grade: f64,
    /// Across-strike second moment, diagonal (xx, yy, zz) in planet axes.
    /// Components sum to 1; the fallback is one third on each axis.
    pub across_strike: DVec3,
    /// Off-diagonal terms (xy, xz, yz) of the same symmetric moment.
    /// Carried but not consumed by the current structural relief.
    pub across_strike_cross_terms: DVec3,
}

impl Conditioning {
    /// Accumulate `weight × other`, used for area-weighted smoothing and
    /// interpolation. Weights are expected to sum to 1 at call sites that use
    /// the result as an average.
    fn add(&mut self, other: Self, weight: f64) {
        self.deformation += other.deformation * weight;
        self.ruggedness += other.ruggedness * weight;
        self.plateau += other.plateau * weight;
        self.foreland += other.foreland * weight;
        self.erodibility += other.erodibility * weight;
        self.regional_grade += other.regional_grade * weight;
        self.across_strike += other.across_strike * weight;
        self.across_strike_cross_terms += other.across_strike_cross_terms * weight;
    }
}

/// Parent reconstruction at one unit direction.
#[derive(Clone, Copy, Debug)]
pub struct MacroSample {
    /// Authoritative physical bed relative to the snapshot sea datum, in metres.
    pub physical_bed_m: f64,
    /// Reconstructed parent bed in metres, clamped to `physical_bed_m ± 900`.
    pub bed_m: f64,
    /// Interpolated conditioning field at this direction.
    pub conditioning: Conditioning,
    /// Filtered valley influence for materials, in `0..=1`. It implies no
    /// standing or perennial water.
    pub valley: f64,
}

/// Which parent surface a [`crate::Landscape`] should use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParentSource {
    /// Use the reconstructed macro parent (default).
    #[default]
    Macro,
    /// Use the raw physical bed instead of the reconstructed parent. Diagnostic
    /// for fixed-pose comparisons and tests; the material valley influence is
    /// zero in this mode.
    Physical,
}

/// Planet-fixed parent surface and drainage anchored on an immutable `BedKey`.
///
/// Construction conditions every physical cell, smooths the field twice,
/// evaluates the structural bed at cell centres, routes macro drainage and
/// raises erodibility in broad foreland valleys. The value is immutable; a new
/// bed produces a new `MacroTerrain`.
pub struct MacroTerrain {
    key: BedKey,
    mesh: Arc<Icosphere>,
    physical: Arc<[f64]>,
    structure: Box<[Conditioning]>,
    spline: ReliefSpline,
    drainage: MacroDrainage,
    /// Lazily built per-basin outlet table, indexed by terminal cell ID.
    outlets: OnceLock<Box<[Option<RoutedOutlet>]>>,
    seed: u32,
    has_shore: bool,
}

/// An outlet after ocean mouths have been moved onto the actual shoreline.
#[derive(Clone, Copy)]
struct RoutedOutlet {
    outlet: Outlet,
    /// Curve parameter of the shoreline mouth along the basin's terminal reach.
    mouth_t: f64,
}

impl MacroTerrain {
    /// Build the parent surface, structural field, spline and drainage for
    /// `world`.
    ///
    /// Conditioning is derived from the physical bed, its three edge neighbours
    /// and the plate state, then smoothed twice. The structural bed is
    /// evaluated at physical cell centres before drainage is routed, so the
    /// network sees the same structural bed that later samples start from. The
    /// result is immutable and tied to `BedKey::of(world)`.
    pub fn new(world: &WorldSnapshot) -> Self {
        let mesh = &world.surface;
        let cells = mesh.cells();
        // Plate velocity in cm/year, expressed as a planet-fixed tangent.
        let velocities: Vec<_> = cells
            .iter()
            .zip(world.geology.iter())
            .map(|(cell, g)| {
                let p = cell.center;
                let east = DVec3::Z.cross(p).try_normalize().unwrap_or(DVec3::Y);
                let (sine, cosine) = g.heading_degrees.to_radians().sin_cos();
                (east * sine + p.cross(east) * cosine) * g.speed_cm_per_year
            })
            .collect();
        let (raw, grades): (Vec<_>, Vec<_>) = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let p = cell.center;
                let height = world.bed_m[i];
                let g = world.geology[i];
                let mut gradient = DVec3::ZERO;
                let mut compression = DVec3::ZERO;
                let mut convergence: f64 = 0.0;
                let mut squared_grade = 0.0;
                let mut mean = 0.0;
                for &j in cell.edge_neighbors() {
                    let j = j as usize;
                    let q = cells[j].center;
                    let tangent = (q - q.dot(p) * p).normalize();
                    let h = world.bed_m[j];
                    let grade = (h - height) / (PLANET_RADIUS_M * p.distance(q));
                    gradient += tangent * grade;
                    squared_grade += grade * grade;
                    mean += h / 3.0;
                    if g.plate_id != world.geology[j].plate_id {
                        let closing = (velocities[i] - velocities[j]).dot(tangent).max(0.0);
                        convergence = convergence.max(closing);
                        compression += tangent * closing;
                    }
                }
                let grade = (squared_grade / 3.0_f64).sqrt();
                let boundary = match g.boundary {
                    Boundary::Collision => 0.8,
                    Boundary::Subduction => 0.62,
                    _ => 0.0,
                };
                // A plate boundary sets a floor; measured convergence can raise
                // it. Falling back to the local gradient keeps an axis for
                // intra-plate cells instead of leaving folds unoriented.
                let deformation = f64::max(boundary, feather(convergence / 7.0));
                let across = compression
                    .try_normalize()
                    .or_else(|| gradient.try_normalize());
                let (axes, cross_terms) =
                    across.map_or((DVec3::splat(1.0 / 3.0), DVec3::ZERO), |axis| {
                        (
                            axis * axis,
                            DVec3::new(axis.x * axis.y, axis.x * axis.z, axis.y * axis.z),
                        )
                    });
                let elevated = feather((height - 380.0) / 1150.0);
                let ruggedness =
                    (0.72 * feather((grade - 0.001) / 0.015) + 0.43 * deformation).min(1.0);
                let plateau = elevated * (1.0 - feather(grade / 0.014));
                let lowland = feather((760.0 - height) / 700.0);
                let concavity = feather((mean - height + 50.0) / 350.0);
                let foreland = lowland * (0.55 * concavity + 0.45 * (1.0 - ruggedness));
                let erodibility = (0.18 + 0.62 * foreland + 0.20 * (1.0 - g.continental_fraction)
                    - 0.14 * deformation)
                    .clamp(0.0, 1.0);
                (
                    Conditioning {
                        deformation,
                        ruggedness: ruggedness * (1.0 - 0.72 * plateau),
                        plateau,
                        foreland,
                        erodibility,
                        regional_grade: grade,
                        across_strike: axes,
                        across_strike_cross_terms: cross_terms,
                    },
                    gradient * (2.0 / 3.0),
                )
            })
            .unzip();
        // Spread boundary signals into the hinterland across the physical mesh.
        // The 0.48 self / 0.52 neighbour split sums to 1 and weights neighbours
        // by area, so a coarse or fine physical mesh smooths comparably.
        let smooth = |source: &[Conditioning]| -> Vec<Conditioning> {
            cells
                .iter()
                .enumerate()
                .map(|(i, cell)| {
                    let neighbor_area: f64 = cell
                        .edge_neighbors()
                        .iter()
                        .map(|&j| cells[j as usize].area_m2)
                        .sum();
                    let mut result = Conditioning::default();
                    result.add(source[i], 0.48);
                    for &j in cell.edge_neighbors() {
                        let j = j as usize;
                        result.add(source[j], 0.52 * cells[j].area_m2 / neighbor_area);
                    }
                    result
                })
                .collect()
        };
        let mut structure = smooth(&smooth(&raw));
        let seed = world.settings.seed as u32;
        let has_shore =
            world.bed_m.iter().any(|&h| h > 0.0) && world.bed_m.iter().any(|&h| h <= 0.0);
        // Evaluate the parent at cell centres first: drainage must route over
        // the same structural relief that later samples interpolate.
        let elevation: Vec<_> = cells
            .iter()
            .zip(world.bed_m.iter())
            .zip(&structure)
            .map(|((cell, &bed), &site)| structural_bed(cell.center, bed, site, seed, has_shore))
            .collect();
        let drainage = MacroDrainage::new(mesh, &elevation, &world.drainage, seed);
        // Broad lowland valleys are easier to erode; this only changes the
        // material/erosion descriptor, never the bed.
        for (i, site) in structure.iter_mut().enumerate() {
            let valley = feather(drainage.area(i) / 4.5e11) * site.foreland;
            site.erodibility += (1.0 - site.erodibility) * 0.38 * valley;
        }
        Self {
            key: BedKey::of(world),
            mesh: Arc::clone(mesh),
            physical: Arc::clone(&world.bed_m),
            structure: structure.into_boxed_slice(),
            spline: ReliefSpline::new(mesh, &world.bed_m, grades.into_boxed_slice()),
            drainage,
            outlets: OnceLock::new(),
            seed,
            has_shore,
        }
    }

    /// The immutable bed identity this parent was built from.
    pub fn key(&self) -> BedKey {
        self.key
    }

    /// Macro basin at `direction`, or `None` over ocean or an unassigned cell.
    pub fn basin_at(&self, direction: DVec3) -> Option<BasinId> {
        let (i, _) = self.mesh.locate(direction)?;
        self.drainage.basin_at_cell(i as u32)
    }

    /// Macro basin for a physical cell ID.
    pub fn basin_at_cell(&self, cell: u32) -> Option<BasinId> {
        self.drainage.basin_at_cell(cell)
    }

    /// The reach leaving `cell`.
    ///
    /// An ocean-draining reach is truncated at the shoreline mouth, so its end
    /// sits on the coastline and its end elevation is zero rather than the
    /// offshore routing potential.
    pub fn reach_from(&self, cell: u32) -> Option<Reach> {
        let mut reach = self.drainage.reach_from(&self.mesh, cell as usize)?;
        if reach.end_elevation_m <= 0.0 {
            let outlet = self.outlet_table()[reach.basin.0 as usize]?;
            reach.truncate_at(outlet.mouth_t);
        }
        Some(reach)
    }

    /// Look up a reach by ID, or `None` if no such directed link exists.
    pub fn reach(&self, id: ReachId) -> Option<Reach> {
        self.reach_from(id.from).filter(|reach| reach.id == id)
    }

    /// Every reach in physical cell order, with ocean mouths truncated.
    pub fn reaches(&self) -> impl Iterator<Item = Reach> + '_ {
        (0..self.mesh.cells().len() as u32).filter_map(|i| self.reach_from(i))
    }

    /// The outlet for a basin, or `None` if the basin has no outlet.
    pub fn outlet(&self, basin: BasinId) -> Option<Outlet> {
        self.outlet_table()
            .get(basin.0 as usize)
            .copied()
            .flatten()
            .map(|routed| routed.outlet)
    }

    /// All basin outlets in terminal-cell order.
    pub fn outlets(&self) -> impl Iterator<Item = Outlet> + '_ {
        self.outlet_table()
            .iter()
            .flatten()
            .map(|routed| routed.outlet)
    }

    /// Lazily route ocean outlets onto the shoreline.
    ///
    /// A terminal reach is sampled at eighths to bracket the land/sea crossing
    /// (`stop` is the first wet eighth; if none is wet, the last eighth is
    /// used), then bisected for 34 iterations on the macro bed. The resulting
    /// mouth is the reach's zero-elevation end and the outlet's public
    /// direction.
    fn outlet_table(&self) -> &[Option<RoutedOutlet>] {
        self.outlets.get_or_init(|| {
            let mut table = vec![None; self.mesh.cells().len()];
            for mut outlet in self.drainage.outlets(&self.mesh) {
                let i = outlet.basin.0 as usize;
                let mut mouth_t = 1.0;
                if outlet.kind == OutletKind::Ocean {
                    let reach = self.drainage.reach_from(&self.mesh, i).unwrap();
                    let wet = |t| self.sample(reach.direction_at(t), 0.0).bed_m <= 0.0;
                    let stop = (1..=8).find(|&i| wet(f64::from(i) / 8.0)).unwrap_or(8);
                    let (mut land, mut water) = (f64::from(stop - 1) / 8.0, f64::from(stop) / 8.0);
                    for _ in 0..34 {
                        let t = (land + water) * 0.5;
                        if !wet(t) {
                            land = t;
                        } else {
                            water = t;
                        }
                    }
                    mouth_t = (land + water) * 0.5;
                    outlet.direction = reach.direction_at(mouth_t);
                    outlet.elevation_m = 0.0;
                }
                table[i] = Some(RoutedOutlet { outlet, mouth_t });
            }
            table.into_boxed_slice()
        })
    }

    /// Reach crossings of a cube domain boundary, filtered by contributing area.
    ///
    /// Each event carries the routed elevation and the canonical macro bed at
    /// the crossing. Neighbouring domains make the same decision on a shared
    /// edge, which is how regional solutions agree at cube seams.
    pub fn boundary_crossings(
        &self,
        domain: TileKey,
        minimum_area_m2: f64,
    ) -> Vec<BoundaryCrossing> {
        let mut events = macro_drainage::crossings(
            domain,
            self.reaches()
                .filter(|reach| reach.contributing_area_m2 >= minimum_area_m2),
        );
        for event in &mut events {
            event.parent_bed_m = self.sample(event.direction, 0.0).bed_m;
        }
        events
    }

    /// Shared sampling at any release quality.
    ///
    /// `spacing_m` is the caller's sampling spacing in metres. It only widens
    /// the filtering of the material `valley` influence; `bed_m` is independent
    /// of it, so a coarse and a fine request at the same direction agree
    /// exactly.
    pub fn sample(&self, direction: DVec3, spacing_m: f64) -> MacroSample {
        self.sample_impl(direction.normalize(), None, spacing_m)
    }

    /// Like [`Self::sample`], but uses the caller's already-queried physical bed
    /// instead of re-interpolating it.
    ///
    /// `direction` must be a unit vector; it is not normalized here. The
    /// canonical surface uses this to keep its physical sample and parent
    /// reconstruction consistent.
    pub(crate) fn sample_with_physical(
        &self,
        direction: DVec3,
        physical_bed_m: f64,
        spacing_m: f64,
    ) -> MacroSample {
        self.sample_impl(direction, Some(physical_bed_m), spacing_m)
    }

    fn sample_impl(&self, p: DVec3, physical: Option<f64>, spacing_m: f64) -> MacroSample {
        let cells = self.mesh.cells();
        let mut field = Conditioning::default();
        let mut raw = 0.0;
        let mut incision = 0.0;
        let mut valley = 0.0;
        self.mesh
            .visit_interpolation(p, |i, weight| {
                if weight <= 0.0 {
                    return;
                }
                field.add(self.structure[i], weight);
                if physical.is_none() {
                    raw += weight * self.physical[i];
                }
                if let Some(path) = self.drainage.path(i)
                    && path.strength > 0.0
                    && self.physical[i] >= 0.0
                {
                    let j = self.drainage.downstream_cell(i).unwrap();
                    let (distance, t) = path.distance(p, cells[i].center, cells[j].center);
                    let width = path.width_m;
                    let trough = feather(1.0 - distance / width);
                    // Keep the structural cell-center anchors intact.
                    incision += 145.0 * weight * path.strength * trough * feather(8.0 * t);
                    let filtered = width + 0.3 * spacing_m;
                    valley += weight * path.strength * feather(1.0 - distance / filtered) * width
                        / filtered;
                }
            })
            .expect("valid planet direction");
        let physical_bed_m = physical.unwrap_or(raw);
        let structural = structural_bed(p, physical_bed_m, field, self.seed, self.has_shore);
        // The spline is faded near the coast and near zero structural height so
        // it cannot dominate the shore decision. The sign-dependent guard keeps
        // the correction from crossing zero inside each branch.
        let curve = self
            .spline
            .correction(&self.mesh, &self.physical, p)
            .clamp(-360.0, 360.0)
            * feather(physical_bed_m.abs() / 300.0)
            * feather(structural.abs() / 100.0);
        let bed = if structural >= 0.0 {
            structural + curve.max(-0.75 * structural)
        } else {
            structural + curve.min(-0.75 * structural)
        };
        MacroSample {
            physical_bed_m,
            // Valley incision is strongest in the interior and fades toward the
            // coast. The final ±900 m clamp is the shore-preservation contract.
            bed_m: (bed - (incision * feather(bed / 275.0)).min(bed.max(0.0) * 0.4))
                .clamp(physical_bed_m - 900.0, physical_bed_m + 900.0),
            conditioning: field,
            valley,
        }
    }
}

/// Add scale-dependent structure to the physical bed at one direction.
///
/// All heights are metres relative to sea datum. `base` is the physical (or
/// caller-supplied) bed, `field` is the smoothed conditioning and `has_shore`
/// records whether the world contains both land and sea. This function returns
/// the structural bed; [`MacroTerrain::sample`] later adds the spline
/// correction, carves valleys and applies the ±900 m clamp.
///
/// # Shore rule
///
/// Coastal noise fades out by about 240 m from the physical shoreline and has a
/// maximum magnitude of 85 m. Inside roughly ±85 m the reconstructed sign may
/// differ; beyond that the structural result keeps the physical sign. The
/// caller's ±900 m clamp then forbids inventing a different continent.
fn structural_bed(p: DVec3, base: f64, field: Conditioning, seed: u32, has_shore: bool) -> f64 {
    let noise = |f, salt| value_noise(p * f, seed.wrapping_add(salt));
    let shore = 1.0 - feather(base.abs() / 240.0);
    let coastal = if has_shore && shore > 0.0 {
        shore * (47.0 * noise(77.0, 28) + 38.0 * noise(219.0, 324))
    } else {
        0.0
    };
    let shore_bed = base + coastal;
    if base <= 0.0 {
        // Ocean: a shelf profile and seabed noise. The minimum keeps the
        // structural result from rising more than 75% of the way to sea level.
        let shelf = feather(-base / 240.0) * (1.0 - 0.65 * feather(-base / 2000.0));
        let seabed = shelf * (64.0 * noise(61.0, 71) + 24.0 * noise(178.0, 11));
        return shore_bed + seabed.min(-0.75 * shore_bed.min(0.0));
    }

    let broad = noise(30.0, 321);
    let axis = field.across_strike * field.across_strike;
    let directional = |fold: &dyn Fn(DVec3, u32) -> f64, across, along| {
        (axis.x * fold(DVec3::new(across, along, along), 681)
            + axis.y * fold(DVec3::new(along, across, along), 117)
            + axis.z * fold(DVec3::new(along, along, across), 759))
            / axis.element_sum().max(1e-9)
    };
    let highland = feather((base - 300.0) / 1050.0);
    let province = feather((noise(9.0, 2828) + 0.18) / 0.82);
    let upland = feather((base - 640.0) / 510.0);
    let mut relief = 0.0;
    if upland < 1.0 {
        // Broad folds and gentle lowlands preserve established valley controls.
        let warped = p + 0.012 * DVec3::new(broad, noise(27.0, 91), noise(32.0, 53));
        let fold = directional(
            &|scale, salt| {
                let ridge = 1.0 - value_noise(warped * scale, seed.wrapping_add(salt)).abs();
                ridge * ridge - 0.52
            },
            154.0,
            39.0,
        );
        let belt = (field.ruggedness + 0.64 * highland * province).min(1.0);
        let belts = belt * (285.0 * broad + 795.0 * fold)
            + 255.0 * highland * (province - 0.32) * noise(17.0, 141);
        let plateau = field.plateau * (110.0 * broad - 125.0 * noise(57.0, 91));
        let lowlands = (1.0 - field.ruggedness) * (58.0 * broad - 95.0 * field.foreland);
        relief += (1.0 - upland) * (belts + plateau + lowlands);
    }
    if upland > 0.0 {
        // Shorter wavelengths across strike produce sharply defined ridges and
        // spurs in the uplands. The warp bends the crests around local terrain.
        let warped = p + 0.0045 * DVec3::new(noise(92.0, 321), noise(86.0, 91), noise(103.0, 53));
        let ridge = directional(
            &|scale, salt| {
                let n = value_noise(warped * scale, seed.wrapping_add(salt));
                let crest = 1.0 - (n * n + 0.0036).sqrt();
                crest.powi(3) - 0.36
            },
            420.0,
            105.0,
        );
        let belt = (0.74 * field.ruggedness
            + 0.61 * field.deformation
            + highland * (0.32 + 0.70 * province))
            .min(1.0);
        let ranges = 270.0 * broad + 1950.0 * ridge + 540.0 * noise(850.0, 141);
        // Compress the extremes before the overall macro bound, so neighbouring
        // summits retain distinct peaks instead of sharing a clipped flat top.
        let bounded = ranges / (1.0 + (ranges / 825.0).powi(2)).sqrt();
        relief += upland * belt * bounded;
    }
    let relief = feather(base / 370.0) * relief;
    // Fade inland, and keep positive land above 25% of the shore bed while
    // capping the total at base + 900 m (the coastal term cancels out).
    shore_bed + relief.clamp(-0.75 * shore_bed.max(0.0), 900.0 - coastal)
}

#[cfg(test)]
mod tests {
    use terra_core::{
        hydrology::Drainage,
        mesh::SURFACE_AREA_M2,
        simulation::{Simulation, WorldSettings},
    };

    use super::*;
    use crate::{Edge, Face};

    fn snapshot() -> WorldSnapshot {
        Simulation::new(WorldSettings {
            seed: -17,
            frequency: 12,
            ..Default::default()
        })
        .unwrap()
        .snapshot()
    }

    #[test]
    fn parent_is_deterministic_at_shared_and_nested_cube_edges() {
        let first = MacroTerrain::new(&snapshot());
        let second = MacroTerrain::new(&snapshot());
        let fine_spacing = 500.0;
        let coarse_spacing = 180_000.0;
        for face in Face::ALL {
            let root = TileKey::root(face);
            for edge in Edge::ALL {
                let neighbor = root.neighbor(edge);
                for i in 0..=16 {
                    let (x, y) = match edge {
                        Edge::Left => (0, i),
                        Edge::Right => (16, i),
                        Edge::Bottom => (i, 0),
                        Edge::Top => (i, 16),
                    };
                    let a = root.sample(16, x, y);
                    let b = (0..=16)
                        .flat_map(|u| (0..=16).map(move |v| neighbor.sample(16, u, v)))
                        .find(|&p| p.distance(a) < 1e-12)
                        .unwrap();
                    let precise = first.sample(a, fine_spacing);
                    let coarse = second.sample(b, coarse_spacing);
                    assert_eq!(precise.bed_m.to_bits(), coarse.bed_m.to_bits());
                    assert_eq!(
                        precise.conditioning.ruggedness,
                        coarse.conditioning.ruggedness
                    );
                    assert!((precise.bed_m - precise.physical_bed_m).abs() <= 900.0 + 1e-8);
                    if precise.physical_bed_m.abs() > 85.0 {
                        assert_eq!(precise.bed_m.signum(), precise.physical_bed_m.signum());
                    }
                }
            }
            for (i, tile) in root.children().into_iter().enumerate() {
                let x = 8 * (i as u32 % 2);
                let y = 8 * (i as u32 / 2);
                assert_eq!(
                    first
                        .sample(root.sample(16, x + 5, y), coarse_spacing)
                        .bed_m,
                    second.sample(tile.sample(8, 5, 0), fine_spacing).bed_m,
                );
            }
        }
        assert_eq!(
            first.reaches().map(|r| r.id).collect::<Vec<_>>(),
            second.reaches().map(|r| r.id).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn grade_area_and_terminal_locations_are_consistent() {
        let world = snapshot();
        let parent = MacroTerrain::new(&world);
        let mut ocean_count = 0;
        for outlet in parent.outlets() {
            if outlet.kind == OutletKind::Ocean {
                ocean_count += 1;
                assert!(parent.sample(outlet.direction, 0.0).bed_m.abs() < 1e-5);
                assert_eq!(outlet.elevation_m, 0.0);
            }
        }
        assert!(ocean_count > 0);
        for reach in parent.reaches() {
            assert!(reach.start_elevation_m > reach.end_elevation_m);
            let outlet = parent.outlet(reach.basin).unwrap();
            assert!(outlet.contributing_area_m2 >= reach.contributing_area_m2);
            if reach.id.from == outlet.basin.0 {
                assert_eq!(reach.end, outlet.direction);
                assert_eq!(reach.end_elevation_m, outlet.elevation_m);
            } else if let Some(next) = parent.reach_from(reach.id.to) {
                assert_eq!(next.basin, reach.basin);
                assert_eq!(reach.end_elevation_m, next.start_elevation_m);
                assert_eq!(reach.end, next.start);
                assert!(next.contributing_area_m2 > reach.contributing_area_m2);
            } else {
                assert_eq!(outlet.kind, OutletKind::Closed);
                assert_eq!(reach.end, outlet.direction);
                assert_eq!(reach.end_elevation_m, outlet.elevation_m);
            }
        }
        let land: f64 = world
            .surface
            .cells()
            .iter()
            .enumerate()
            .filter(|(i, _)| parent.basin_at_cell(*i as u32).is_some())
            .map(|(_, c)| c.area_m2)
            .sum();
        let outlets: f64 = parent.outlets().map(|o| o.contributing_area_m2).sum();
        assert!((outlets - land).abs() / SURFACE_AREA_M2 < 1e-12);
        assert!(parent.reach_from(u32::MAX).is_none());
    }

    #[test]
    fn all_land_and_all_sea_have_explicit_terminal_semantics() {
        let mut world = snapshot();
        let n = world.surface.cells().len();
        for height in [850.0, -350.0] {
            world.bed_m = vec![height; n].into();
            world.drainage = Arc::new(
                Drainage::build(&world.surface, &world.bed_m, &vec![height < 0.0; n]).unwrap(),
            );
            let parent = MacroTerrain::new(&world);
            let outlets: Vec<_> = parent.outlets().collect();
            if height > 0.0 {
                let [outlet] = &outlets[..] else {
                    panic!("expected a single closed terminal")
                };
                assert_eq!(outlet.kind, OutletKind::Closed);
                assert_eq!(outlet.spill_elevation_m, None);
                assert!((outlet.contributing_area_m2 / SURFACE_AREA_M2 - 1.0).abs() < 1e-12);
                assert_eq!(parent.reaches().count(), n - 1);
            } else {
                assert!(outlets.is_empty());
                assert_eq!(parent.reaches().count(), 0);
            }
        }
    }
}
