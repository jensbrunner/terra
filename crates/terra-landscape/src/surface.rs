//! Canonical surface, water and drawable tiles.
//!
//! [`Landscape`] is the public façade of derived geography. It composes the macro
//! parent and the regional solution into one canonical bed, answers the shared
//! queries used by the renderer, picking, collision, camera clearance and plant
//! placement, and publishes [`Tile`] solid/water geometry for drawing.
//!
//! # Three kinds of value
//!
//! * **Physical** — [`Landscape::snapshot`] is the authoritative core state. This
//!   module reads it and never writes it.
//! * **Canonical** — [`Landscape::bed_m`], [`Landscape::solid_m`],
//!   [`Landscape::grounded_ice_m`], [`Landscape::ground_at`],
//!   [`Landscape::water_at`] and the per-vertex samples in a [`Tile`]. They are
//!   deterministic functions of the snapshot and seeds, evaluated at the regional
//!   tier (level 8 and finer) in the default `ParentSource::Macro` mode.
//! * **Display-only** — triangle connectivity, stitched vertices and colours from
//!   [`Landscape::colors`]. The draw cut may be coarser than a canonical query and
//!   is allowed to lag; never relabel old geometry with a newer snapshot.
//!
//! # Heights and units
//!
//! Heights are metres relative to the snapshot sea datum. `bed_m` is reconstructed
//! ground without ice; `solid_m` adds grounded ice and is the geometry/collision
//! surface. [`WaterSample::depth_m`] is water level minus solid height. A
//! geocentric position is `direction * (PLANET_RADIUS_M + sea_level_m + height)`.
//! Directions are unit planet-fixed `DVec3`; tile-local coordinates are
//! dimensionless.
//!
//! # Water contract
//!
//! Water is canonical geographic water, not a solved free surface:
//!
//! * **Ocean** whenever solid height is at or below the datum.
//! * **Lake** when a core drainage basin carries positive lake depth; the level is
//!   the minimum member water level capped at the basin spill.
//! * **River** on a named regional reach with no potential storage, annual runoff
//!   at the source of at least 25 mm/yr, and grounded ice below 0.2 m.
//!
//! River discharge is an estimate from runoff and contributing area. It is not a
//! core water store, and a regional channel may exist with no visible water. A
//! [`BasinId`] from a lake query and one from macro drainage can name different
//! objects; only trust the query that produced it.
//!
//! # Invariants
//!
//! * Geometry, water, picking, collision and placement share this reconstructed
//!   surface, so they agree (up to the displayed cut's LOD).
//! * Grounded ice changes `solid_m`; seasonal snow and sea ice change appearance
//!   and water classification only.
//! * Shared cube-edge samples are bit-identical: addressing uses integer lattice
//!   coordinates, and both sides of a stitched edge drop the same odd vertices.
//! * Water polygons are clipped at the same shoreline contour on both sides of a
//!   seam, so mixed-resolution tiles meet without a gap or overlap.
//! * The sampled geometry error is a practical LOD signal, not a strict bound.
//!
//! See `docs/04-landscape.md` §4 and `docs/02-architecture.md` for revision
//! lifetimes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSnapshot, terrain::value_noise};

use crate::{
    BasinId, EcologicalSurface, Edge, MacroSample, MacroTerrain, ParentSource, ReachId, TileKey,
    cut::{Deviation, Patch, SEGMENTS},
    ecology::{ECOLOGY_RADIUS_M, EcologicalSite, reconstruct},
    fields::{EnvironmentSample, feather as smoothstep, sample_environment, wind},
    regional::{self, Region, RegionalChannel, RegionalSample, Regions},
};

/// Version of the deterministic reconstruction rules.
///
/// Part of [`BedKey`](crate::BedKey). Raise it whenever derived geometry would
/// change for the same physical snapshot, so cached resources and checkpoints
/// invalidate correctly. Documentation-only edits must not change it.
pub const GENERATOR_VERSION: u32 = 5;

/// Canonical derived surface for one immutable snapshot.
///
/// Cloning shares the snapshot, the regional cache and the lazily built macro
/// parent, so clones observe the same geography. [`Self::set_snapshot`] replaces
/// those shared handles only on the clone it is called on, and only when the new
/// snapshot requires it.
#[derive(Clone)]
pub struct Landscape {
    /// Authoritative simulation snapshot. This layer reads but never mutates it.
    pub snapshot: Arc<WorldSnapshot>,
    regions: Arc<Mutex<Regions>>,
    parent: Arc<OnceLock<MacroTerrain>>,
    parent_source: ParentSource,
    lakes: Arc<OnceLock<Box<[Option<LakeCondition>]>>>,
}

/// Colour mode for a tile or overlay paint.
///
/// Geometry-only modes ([`Self::Normal`], [`Self::PatchLevel`], [`Self::Depth`],
/// [`Self::Coverage`]) never consult the climate array. Data modes sample the
/// continuous field unless `nearest` is requested. [`Self::Revision`] is filled
/// by the renderer from committed resource keys.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Overlay {
    /// Full land/water shading from the appearance vocabulary.
    #[default]
    Natural,
    /// Hypsometric land ramp and a depth ramp at sea.
    Elevation,
    /// Tectonic plate identity.
    Plates,
    /// Crust age ramp.
    CrustAge,
    /// Annual mean temperature.
    Temperature,
    /// Annual precipitation.
    Rainfall,
    /// Annual runoff.
    Runoff,
    /// Combined grounded ice and sea ice.
    Ice,
    /// Surface wind speed.
    Wind,
    /// Tree fraction.
    Tree,
    /// Grass fraction.
    Grass,
    /// Seasonal snow depth.
    Snow,
    /// Grounded ice thickness.
    GroundedIce,
    /// Soil water.
    Soil,
    /// Instantaneous temperature.
    CurrentTemperature,
    /// Icosphere cell identity.
    CellGrid,
    /// Draw patch level.
    PatchLevel,
    /// World-space geometric normal.
    Normal,
    /// Surface coverage family.
    Coverage,
    /// Radial depth.
    Depth,
    /// Committed resource revision; painted by the renderer.
    Revision,
}

impl Overlay {
    /// Every selectable overlay and its UI label, in a stable display order.
    pub const OPTIONS: [(Self, &str); 21] = [
        (Self::Natural, "Natural"),
        (Self::Elevation, "Elevation"),
        (Self::Plates, "Plates"),
        (Self::CrustAge, "Crust age"),
        (Self::Temperature, "Temperature"),
        (Self::Rainfall, "Rainfall"),
        (Self::Runoff, "Runoff"),
        (Self::Ice, "Ice"),
        (Self::Wind, "Wind speed"),
        (Self::Tree, "Tree cover"),
        (Self::Grass, "Grass cover"),
        (Self::Snow, "Seasonal snow"),
        (Self::GroundedIce, "Grounded ice"),
        (Self::Soil, "Soil water"),
        (Self::CurrentTemperature, "Current temperature"),
        (Self::CellGrid, "Icosphere cells"),
        (Self::PatchLevel, "Cube patch level"),
        (Self::Normal, "World normals"),
        (Self::Coverage, "Surface coverage"),
        (Self::Depth, "Radial depth"),
        (Self::Revision, "Resource revisions"),
    ];
}

/// A canonical point on the reconstructed surface.
///
/// `position_m` is geocentric metres; `normal` is a unit outward normal. Use this
/// for stable placement and camera clearance rather than a displayed triangle.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePoint {
    pub position_m: DVec3,
    pub normal: DVec3,
}

/// Result of intersecting a ray with displayed tile triangles.
///
/// The point lies on the LOD mesh actually drawn, so it can differ from a
/// canonical query by the sampled geometric error. `is_water` says which
/// submitted surface was hit; `water_kind` names it when water was hit.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    pub point: SurfacePoint,
    /// Ray parameter in metres from the supplied origin.
    pub distance_m: f64,
    pub is_water: bool,
    pub water_kind: Option<WaterKind>,
}

/// Classification of a wet location.
///
/// These are canonical categories, not core water bodies: the same point can
/// change between lake, river and dry as climate changes without rebuilding
/// bedrock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaterKind {
    /// Sea, driven by the common sea datum.
    Ocean,
    /// Categorical basin water from core lake routing.
    Lake,
    /// Inferred flow on a named regional reach.
    River,
}

/// Committed geographic water relative to the snapshot sea datum.
///
/// River flow is a runoff-weighted estimate on the named route, independent of
/// the core stocks. `level_m` and `depth_m` are canonical levels in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterSample {
    pub kind: WaterKind,
    /// Water surface height above the snapshot sea datum, in metres.
    pub level_m: f64,
    /// Water depth in metres: `level_m` minus canonical solid height.
    pub depth_m: f64,
    /// Fractional sea-ice cover; non-zero only for [`WaterKind::Ocean`].
    pub sea_ice_fraction: f64,
    /// Categorical basin for a lake, or the macro basin for an estuary/river.
    ///
    /// A lake `BasinId` and a macro-drainage `BasinId` can name different objects;
    /// interpret it only together with `kind` and this query.
    pub basin: Option<BasinId>,
    /// Named regional reach for a river, or for an estuary with marine incision.
    pub reach: Option<ReachId>,
    /// Runoff-weighted discharge estimate in m³/s, not a core water store.
    pub inferred_discharge_m3_s: Option<f64>,
}

/// Internal water body identity used while clipping tile triangles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WaterBody {
    Ocean,
    Lake(BasinId),
    River(BasinId),
}

/// One basin's committed lake level, shared by all of its member cells.
#[derive(Clone, Copy)]
struct LakeCondition {
    id: BasinId,
    level_m: f64,
}

/// A liquid surface candidate at one vertex, before shoreline clipping.
///
/// `extent_m` is a signed support limit: the candidate is wet only where
/// `level - solid` and `extent_m` are both positive. For a lake it encodes how
/// much interpolated basin support exists; for a river it converts bank distance
/// into a comparable clipping signal.
#[derive(Clone, Copy)]
struct WetCandidate {
    body: WaterBody,
    level_m: f64,
    extent_m: f64,
}

/// One prepared draw patch: solid geometry, water geometry and canonical samples.
///
/// Positions are `f32` offsets from `origin_m`, keeping precision high near the
/// camera. `bed_m` and the terrain geometry are parallel and include any vertices
/// added by channel refinement. The triangle lists are display data: use
/// [`Landscape::ground_at`] for canonical placement and [`Tile::ground_at`] for
/// what is actually drawn.
#[derive(Clone)]
pub struct Tile {
    /// Addressing and stitching metadata for this patch.
    pub patch: Patch,
    /// Geometry origin in geocentric metres; vertex positions are relative to it.
    pub origin_m: DVec3,
    /// Reconstructed bed per vertex in metres, without grounded ice.
    pub bed_m: Arc<[f32]>,
    /// Solid triangles (bed plus grounded ice).
    pub terrain: Arc<Geometry>,
    /// Liquid triangles, clipped to the shoreline and split by water body.
    pub water: Arc<Geometry>,
    solid_samples: Arc<[SolidSample]>,
    water_depth_m: Arc<[f32]>,
    water_kinds: Arc<[WaterKind]>,
    extra_vertices: Arc<[(DVec3, u8)]>,
    feature_ranges: Arc<[u32]>,
    /// Minimum bed height in metres. This excludes grounded ice.
    pub min_m: f64,
    /// Maximum bed height in metres. This excludes grounded ice.
    pub max_m: f64,
    bounds_radius_m: f64,
}

/// Canonical solid sample retained for one tile vertex.
#[derive(Clone, Copy)]
struct SolidSample {
    height_m: f64,
    channel: Option<RegionalChannel>,
    ice_m: f64,
}

/// Vertex colours and material weights for a prepared tile.
pub struct TileColors {
    /// Terrain vertex colours in linear RGBA.
    pub terrain: Vec<[f32; 4]>,
    /// Water vertex colours in linear RGBA.
    pub water: Vec<[f32; 4]>,
    /// Two vertex pairs containing rock/vegetation, then soil and sample spacing.
    pub material_detail: [Vec<[f32; 2]>; 2],
    /// Display-only snow + grounded-ice coverage per solid vertex.
    pub cover: Vec<f32>,
}

/// Painted solid colours, two material-detail channels and snow/ice cover.
pub type PaintedSolid = (Vec<[f32; 4]>, [Vec<[f32; 2]>; 2], Vec<f32>);

/// Display geometry for one surface of a tile.
///
/// Positions are `f32` offsets; directions and topology are display-only and may
/// be stitched or refined relative to the regular patch grid.
pub struct Geometry {
    pub position: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

impl Geometry {
    fn with_capacity(vertices: usize, indices: usize) -> Self {
        Self {
            position: Vec::with_capacity(vertices),
            normal: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(indices),
        }
    }
}

impl Landscape {
    /// Canonical surface using the reconstructed macro parent.
    pub fn new(snapshot: Arc<WorldSnapshot>) -> Self {
        Self::with_parent(snapshot, ParentSource::Macro)
    }

    /// Canonical surface with an explicit parent source.
    ///
    /// [`ParentSource::Physical`] is a diagnostic mode: the raw physical bed is
    /// used as the parent bed and regional reconstruction is skipped. Use it for
    /// fixed-pose comparisons, not for normal publication.
    pub fn with_parent(snapshot: Arc<WorldSnapshot>, parent_source: ParentSource) -> Self {
        Self {
            snapshot,
            regions: Arc::new(Mutex::new(Regions::default())),
            parent: Arc::new(OnceLock::new()),
            parent_source,
            lakes: Arc::new(OnceLock::new()),
        }
    }

    /// The immutable macro parent, built once on first use and shared thereafter.
    pub fn macro_terrain(&self) -> &MacroTerrain {
        self.parent
            .get_or_init(|| MacroTerrain::new(&self.snapshot))
    }

    pub(crate) fn parent_sample(&self, p: DVec3, base: f64, spacing_m: f64) -> MacroSample {
        let mut sample = self
            .macro_terrain()
            .sample_with_physical(p, base, spacing_m);
        if self.parent_source == ParentSource::Physical {
            sample.bed_m = base;
            sample.valley = 0.0;
        }
        sample
    }

    /// Switch immutable sampling inputs while retaining compatible regional morphology.
    ///
    /// A changed [`BedKey`](crate::BedKey) resets both the regional cache and the
    /// macro parent. A climate-only change keeps them when the binned runoff key
    /// is unchanged, so weather does not rebuild bedrock. The lake cache resets
    /// when climate, drainage or the physical bed identity changes. Lifetimes run
    /// one way: bed → solid → water/appearance.
    pub fn set_snapshot(&mut self, snapshot: Arc<WorldSnapshot>) {
        if crate::BedKey::of(&self.snapshot) != crate::BedKey::of(&snapshot) {
            self.regions = Arc::new(Mutex::new(Regions::default()));
            self.parent = Arc::new(OnceLock::new());
        } else if !Arc::ptr_eq(&self.snapshot.climate, &snapshot.climate)
            && regional::climate_key(&self.snapshot) != regional::climate_key(&snapshot)
        {
            self.regions = Arc::new(Mutex::new(Regions::default()));
        }
        if !Arc::ptr_eq(&self.snapshot.climate, &snapshot.climate)
            || !Arc::ptr_eq(&self.snapshot.drainage, &snapshot.drainage)
            || !Arc::ptr_eq(&self.snapshot.bed_m, &snapshot.bed_m)
        {
            self.lakes = Arc::new(OnceLock::new());
        }
        self.snapshot = snapshot;
    }

    /// Complete reconstructed bed relative to the common sea datum, in metres.
    ///
    /// This is the canonical ground without ice: macro parent plus regional
    /// relief. Mesh vertices at the same tier sample the same value.
    pub fn bed_m(&self, direction: DVec3) -> f64 {
        self.regional_sample(direction).bed_m
    }

    /// Whether a patch interior straddles the regional land/water datum.
    ///
    /// The coast buffer asks this for many patches. It evaluates the expensive
    /// macro parent once at the patch centre and shares that sample across the
    /// 3x3 interior grid, so the cost is dominated by the regional refinement
    /// rather than nine macro reconstructions.
    pub fn coastal_mixed(&self, key: TileKey) -> bool {
        // Share the region derivation across the patch, but evaluate the macro
        // parent per point: a single centre sample is invalid across a coarse
        // patch and would hide the coastline.
        let region = self.region_at(key.center(), regional::LEVEL);
        // Coarse patches need a denser grid: a 3x3 sample can slip between a
        // near-straight shoreline. Finer patches are small enough for 3x3.
        // The live cut currently uses `select`; `select_coastal` consumes this.
        let n = if key.level() <= 8 { 4 } else { 2 };
        let mut land = false;
        let mut water = false;
        for gy in 0..=n {
            for gx in 0..=n {
                let p = key.sample(n, gx, gy);
                let base = self
                    .snapshot
                    .surface
                    .interpolate(p, |i| self.snapshot.bed_m[i])
                    .unwrap();
                let bed = self.refine_bed(p, base, region.as_deref()).bed_m;
                if bed > 0.0 {
                    land = true;
                } else {
                    water = true;
                }
            }
        }
        land && water
    }

    /// Cheap land/water class from the authoritative bed interpolation.
    ///
    /// The coast buffer calls this for many keys; it deliberately skips the
    /// regional solve that `bed_m` pays, because it only needs the sign.
    pub fn base_land(&self, direction: DVec3) -> bool {
        self.snapshot
            .surface
            .interpolate(direction.normalize(), |i| self.snapshot.bed_m[i])
            .unwrap()
            > 0.0
    }

    /// Canonical, camera-independent bed and derived regional drainage at a planet direction.
    ///
    /// Region solves are only used at level 8 and finer; coarser queries fall back
    /// to the macro parent and report zero area and sediment. This is the shared
    /// query behind `bed_m`, solid/ice and the tile vertex samples.
    pub fn regional_sample(&self, direction: DVec3) -> RegionalSample {
        self.regional_sample_near(direction, None)
    }

    fn regional_sample_near(
        &self,
        direction: DVec3,
        local: Option<&Arc<Region>>,
    ) -> RegionalSample {
        let p = direction.normalize();
        let base = self
            .snapshot
            .surface
            .interpolate(p, |i| self.snapshot.bed_m[i])
            .unwrap();
        let region = self.region_near(p, regional::LEVEL, local);
        self.refine_bed(p, base, region.as_deref())
    }

    fn region_at(&self, p: DVec3, level: u8) -> Option<Arc<Region>> {
        self.region_near(p, level, None)
    }

    // A normal or ecology stencil can cross a domain edge. Reuse the tile's
    // solved domain only when the actual sample resolves to that exact key.
    fn region_near(&self, p: DVec3, level: u8, local: Option<&Arc<Region>>) -> Option<Arc<Region>> {
        if self.parent_source != ParentSource::Macro || level < regional::LEVEL {
            return None;
        }
        let key = TileKey::at(p, regional::LEVEL);
        Some(match local {
            Some(region) if region.key == key => Arc::clone(region),
            _ => self.region(key),
        })
    }

    fn region(&self, key: TileKey) -> Arc<Region> {
        let parent = self.macro_terrain();
        Regions::get(&self.regions, key, parent, &self.snapshot)
    }

    fn refine_bed(&self, p: DVec3, base: f64, region: Option<&Region>) -> RegionalSample {
        self.refine_bed_at_spacing(p, base, region, 0.0)
    }

    fn refine_bed_at_spacing(
        &self,
        p: DVec3,
        base: f64,
        region: Option<&Region>,
        spacing_m: f64,
    ) -> RegionalSample {
        let sample =
            (self.parent_source == ParentSource::Macro).then(|| self.parent_sample(p, base, 0.0));
        if let (Some(region), Some(sample)) = (region, sample) {
            return region.at_spacing(p, sample, spacing_m);
        }
        let bed = sample.map_or(base, |sample| sample.bed_m);

        RegionalSample {
            bed_m: bed,
            routing_grade_m: bed,
            contributing_area_m2: 0.0,
            sediment_m: 0.0,
            channel: None,
        }
    }

    fn solid_sample(&self, p: DVec3, region: Option<&Region>) -> (f64, SolidSample) {
        self.solid_at_spacing(p, region, 0.0)
    }

    fn solid_at_spacing(
        &self,
        p: DVec3,
        region: Option<&Region>,
        spacing_m: f64,
    ) -> (f64, SolidSample) {
        let (base, ice) = self.base_and_ice(p);
        let sample = self.refine_bed_at_spacing(p, base, region, spacing_m);
        let bed = sample.bed_m;
        // Grounded ice fades to zero within 30 m of the datum. That prevents an ice
        // cliff at the shore and keeps `solid_m` continuous with the ocean surface.
        let ice_m = ice * smoothstep(bed / 30.0);
        (
            bed,
            SolidSample {
                height_m: bed + ice_m,
                channel: sample.channel,
                ice_m,
            },
        )
    }

    /// Maximum radial deviation at sparse subcell probes from an unstitched draw grid.
    ///
    /// Macro patches additionally carry unresolved regional uncertainty over
    /// sampled land. The estimate is sampled, not a strict bound: it can miss a
    /// narrow feature between probes. It is a practical LOD signal, not a
    /// mathematical guarantee. The returned radii include conservative padding so
    /// culling never clips a ridge the probe missed.
    pub fn geometric_error(&self, key: TileKey) -> Deviation {
        let region = self.region_at(key.center(), key.level());
        let radius = PLANET_RADIUS_M + self.snapshot.sea_level_m;
        let mut unresolved: f64 = 0.0;
        let mut min_radius = f64::INFINITY;
        let mut max_radius = f64::NEG_INFINITY;
        let mut land = false;
        let mut water = false;
        // The centre is not one of the sampled probes; a small coastal patch can
        // otherwise look uniform even when the datum crosses it.
        let spacing_m = vertex_spacing(key.level());
        let centre_bed = self
            .solid_at_spacing(key.center(), region.as_deref(), spacing_m)
            .0;
        land |= centre_bed > 0.0;
        water |= centre_bed <= 0.0;
        let error = sampled_error(key, |p| {
            let (bed, solid) = self.solid_at_spacing(p, region.as_deref(), spacing_m);
            land |= bed > 0.0;
            water |= bed <= 0.0;
            if region.is_none() && self.parent_source == ParentSource::Macro && bed > 0.0 {
                // Seed relief and erosion allowance plus the maximum possible local
                // corridor incision, which preserves the parent shoreline sign.
                let alpine = smoothstep((bed - 650.0) / 850.0);
                unresolved = unresolved.max(600.0 + bed + 420.0 * alpine);
            }
            let radius = radius + solid.height_m;
            min_radius = min_radius.min(radius);
            max_radius = max_radius.max(radius);
            radius
        });
        // A mixed patch hides the true shoreline somewhere inside it. The bound
        // is a fraction of the patch edge, not half: half the span over-refines
        // every coast. It shrinks with the level, so the cut stops on its own.
        let span = std::f64::consts::FRAC_PI_2 * PLANET_RADIUS_M / f64::from(1u32 << key.level());
        let shore_error_m = if land && water { 0.20 * span } else { 0.0 };
        let padding = unresolved + error + 25.0;
        Deviation {
            error_m: error + unresolved,
            shore_error_m,
            min_radius_m: min_radius - padding,
            max_radius_m: max_radius + padding,
        }
    }

    /// Build the solid cut and its water surface from one immutable snapshot.
    ///
    /// The patch is a `SEGMENTS × SEGMENTS` regular grid (625 vertices before
    /// refinement). Positions are canonical solid samples; normals come from
    /// centred chords inside the patch and from analytic canonical samples at its
    /// border. Near a regional channel above level 8, a `ReachMesh` bisects the
    /// longest triangle edges to follow the channel and keeps both sides of a
    /// stitched seam on the same lower tier. Water is then generated per triangle
    /// and clipped at shoreline crossings.
    pub fn tile(&self, patch: Patch) -> Tile {
        let total = ((SEGMENTS + 1) * (SEGMENTS + 1)) as usize;
        let radius = PLANET_RADIUS_M + self.snapshot.sea_level_m;
        let origin = patch.key.center() * radius;
        let mut terrain = Geometry::with_capacity(total, (6 * SEGMENTS * SEGMENTS) as usize);
        let mut heights = Vec::with_capacity(total);
        let mut solid_samples = Vec::with_capacity(total);
        let mut absolute = Vec::with_capacity(total);
        let region = self.region_at(patch.key.center(), patch.key.level());
        for (i, p) in directions(patch).enumerate() {
            let level = vertex_level(patch, i);
            let region = region.as_deref().filter(|_| level >= regional::LEVEL);
            let (bed, solid) = self.solid_at_spacing(p, region, vertex_spacing(level));
            heights.push(bed as f32);
            solid_samples.push(solid);
            absolute.push(p * (radius + solid.height_m));
        }

        let width = (SEGMENTS + 1) as usize;
        let feature = region.as_deref().filter(|region| {
            let span = patch.key.center().distance(patch.key.sample(1, 0, 0)) * PLANET_RADIUS_M;
            patch.key.level() > regional::LEVEL
                && span > 150.0
                && region.near_channel(patch.key.center(), span)
        });
        let mut mesh = feature.map(|region| ReachMesh {
            region,
            vertices: directions(patch)
                .enumerate()
                .map(|(i, p)| (p, vertex_level(patch, i), vertex_edges(i)))
                .collect(),
            midpoints: HashMap::new(),
            ranges: Vec::with_capacity(SEGMENTS.pow(2) as usize + 1),
            patch,
        });
        for y in 0..SEGMENTS {
            for x in 0..SEGMENTS {
                if let Some(mesh) = &mut mesh {
                    mesh.ranges.push(terrain.indices.len() as u32);
                }
                for triangle in quad(patch, x, y) {
                    let [a, b, c] = triangle;
                    if a != b && b != c && a != c {
                        if let Some(mesh) = &mut mesh {
                            mesh.boundary_splits(triangle);
                            mesh.refine(triangle, &mut terrain.indices);
                        } else {
                            terrain.indices.extend(triangle);
                        }
                    }
                }
            }
        }
        if let Some(mesh) = &mut mesh {
            mesh.close_edges(&mut terrain.indices);
        }
        for (i, p) in directions(patch).enumerate() {
            let x = i % width;
            let y = i / width;
            let normal = if x == 0 || y == 0 || x == width - 1 || y == width - 1 {
                let level = vertex_level(patch, i);
                let step = PLANET_RADIUS_M / f64::from(SEGMENTS << level);
                self.solid_normal(p, level, step, vertex_spacing(level), region.as_ref())
            } else {
                // Centered chords of canonical solid positions include ice and the
                // geographic grid metric. They filter at the interior mesh scale.
                let across = absolute[i + 1] - absolute[i - 1];
                let along = absolute[i + width] - absolute[i - width];
                across.cross(along).try_normalize().unwrap_or(p)
            };
            terrain
                .position
                .push((absolute[i] - origin).as_vec3().to_array());
            terrain.normal.push(normal.as_vec3().to_array());
        }

        let (extra_vertices, feature_ranges) =
            if let Some(mut mesh) = mesh.filter(|m| m.vertices.len() > total) {
                let mut extra = Vec::with_capacity(mesh.vertices.len() - total);
                for (p, level, _) in mesh.vertices.drain(total..) {
                    let (bed, solid) =
                        self.solid_at_spacing(p, Some(mesh.region), vertex_spacing(level));
                    heights.push(bed as f32);
                    solid_samples.push(solid);
                    extra.push((p, level));
                    terrain.position.push(
                        (p * (radius + solid.height_m) - origin)
                            .as_vec3()
                            .to_array(),
                    );
                    terrain.normal.push(
                        self.solid_normal(p, level, 4.0, vertex_spacing(level), region.as_ref())
                            .as_vec3()
                            .to_array(),
                    );
                }
                (extra.into(), mesh.ranges.into())
            } else {
                (
                    Arc::new([]) as Arc<[(DVec3, u8)]>,
                    Arc::new([]) as Arc<[u32]>,
                )
            };

        let mut tile = Tile {
            patch,
            origin_m: origin,
            min_m: f64::from(heights.iter().copied().fold(f32::INFINITY, f32::min)),
            max_m: f64::from(heights.iter().copied().fold(f32::NEG_INFINITY, f32::max)),
            bed_m: heights.into(),
            terrain: Arc::new(terrain),
            water: Arc::new(Geometry::with_capacity(0, 0)),
            solid_samples: solid_samples.into(),
            water_depth_m: Arc::new([]),
            water_kinds: Arc::new([]),
            extra_vertices,
            feature_ranges,
            bounds_radius_m: 0.0,
        };
        self.update_water(&mut tile);
        tile
    }

    /// Refresh liquid geometry against the existing solid resource.
    ///
    /// Solid positions and normals are reused; only the water surface changes.
    /// Each triangle is clipped separately for every water body present at its
    /// vertices, so ocean, lake and river polygons can coexist on one patch but
    /// never blend into one level. A crossing vertex is placed on the shore
    /// contour shared by both triangles, which keeps mixed-resolution seams tight.
    pub fn update_water(&self, tile: &mut Tile) {
        let radius = PLANET_RADIUS_M + self.snapshot.sea_level_m;
        let vertices: Vec<_> = tile.vertices().map(|(p, _)| p).collect();
        let candidates: Vec<_> = vertices
            .iter()
            .zip(tile.solid_samples.iter())
            .map(|(&p, &solid)| self.water_candidates(p, solid))
            .collect();
        let mut water = Geometry::with_capacity(0, 0);
        let mut depth_m = Vec::new();
        let mut kinds = Vec::new();
        let mut original_indices = vec![None; vertices.len()];
        for &triangle in tile.terrain.indices.as_chunks::<3>().0 {
            let ids = triangle.map(|i| i as usize);
            // At most three bodies can meet one triangle. Collect each distinct body
            // once; the order follows the triangle corners.
            let mut bodies = [None; 3];
            for i in ids {
                if let Some(candidate) = candidates[i]
                    && candidate.depth_over(tile.solid_samples[i]) > 0.0
                    && !bodies.contains(&Some(candidate.body))
                {
                    *bodies.iter_mut().find(|body| body.is_none()).unwrap() = Some(candidate.body);
                }
            }
            for body in bodies.into_iter().flatten() {
                let mut wet = [(DVec3::ZERO, 0.0, None); 4];
                let mut used = 0;
                let levels = ids.map(|i| candidates[i].filter(|c| c.body == body));
                let fallback = match body {
                    WaterBody::Ocean => 0.0,
                    WaterBody::Lake(_) => levels.into_iter().flatten().next().unwrap().level_m,
                    WaterBody::River(_) => 0.0,
                };
                for (j, k) in [(0, 1), (1, 2), (2, 0)] {
                    let (i, n) = (ids[j], ids[k]);
                    let (one, two) = (tile.solid_samples[i], tile.solid_samples[n]);
                    let (a, b) = (levels[j], levels[k]);
                    // Positive means wet. Ocean depth is unrestricted; lake and river
                    // depth is limited by support so the polygon ends at the bank.
                    let signed = |own: Option<WetCandidate>,
                                  other: Option<WetCandidate>,
                                  solid: SolidSample| {
                        let level = other.map_or(fallback, |c| c.level_m);
                        own.map_or_else(
                            || {
                                let depth = level - solid.height_m;
                                if body == WaterBody::Ocean {
                                    depth
                                } else {
                                    depth.min(-1.0)
                                }
                            },
                            |c| c.depth_over(solid),
                        )
                    };
                    let (start, end) = (signed(a, b, one), signed(b, a, two));
                    if start > 0.0 {
                        let level = a.map_or(fallback, |c| c.level_m);
                        wet[used] = (
                            vertices[i] * (radius + level),
                            level - one.height_m,
                            Some(i),
                        );
                        used += 1;
                    }
                    if (start > 0.0) != (end > 0.0) {
                        let mut t = start / (start - end);
                        // At a mapped low-grade mouth both liquid polygons meet
                        // the same sea contour on this edge.
                        if matches!(body, WaterBody::River(_))
                            && (one.height_m <= 0.0) != (two.height_m <= 0.0)
                            && a.or(b).is_some_and(|reach| reach.level_m < 20.0)
                        {
                            t = one.height_m / (one.height_m - two.height_m);
                        }
                        let shore = (vertices[i] * (radius + one.height_m))
                            .lerp(vertices[n] * (radius + two.height_m), t);
                        wet[used] = (shore, 0.0, None);
                        used += 1;
                    }
                }
                let mut polygon = [0; 4];
                for (&(point, depth, source), index) in wet[..used].iter().zip(&mut polygon) {
                    if let Some(existing) = source.and_then(|i| original_indices[i]) {
                        *index = existing;
                        continue;
                    }
                    *index = water.position.len() as u32;
                    if let Some(i) = source {
                        original_indices[i] = Some(*index);
                    }
                    water
                        .position
                        .push((point - tile.origin_m).as_vec3().to_array());
                    water.normal.push(point.normalize().as_vec3().to_array());
                    depth_m.push(depth as f32);
                    kinds.push(body.kind());
                }
                if used >= 3 {
                    water.indices.extend(&polygon[..3]);
                }
                if used == 4 {
                    water.indices.extend([polygon[0], polygon[2], polygon[3]]);
                }
            }
        }
        tile.bounds_radius_m = tile
            .terrain
            .position
            .iter()
            .chain(&water.position)
            .map(|&point| glam::Vec3::from_array(point).as_dvec3().length())
            .fold(0.0, f64::max);
        tile.water = Arc::new(water);
        tile.water_depth_m = depth_m.into();
        tile.water_kinds = kinds.into();
    }

    /// Derived cover for an exposed location. The current committed water
    /// query controls eligibility, including categorical lakes and inferred channels.
    pub fn ecology_at(&self, direction: DVec3) -> Option<EcologicalSurface> {
        self.ecology_sample(direction, false)
    }

    /// Rooting potential even when a lake or river presently covers the site.
    /// Callers must still exclude water from placements at publication.
    pub fn rooting_at(&self, direction: DVec3) -> Option<EcologicalSurface> {
        self.ecology_sample(direction, true)
    }

    fn ecology_sample(&self, direction: DVec3, include_wet: bool) -> Option<EcologicalSurface> {
        let p = direction.try_normalize()?;
        let (field, _) = sample_environment(&self.snapshot, p)?;
        let region = self.region_at(p, regional::LEVEL);
        let (bed, solid) = self.solid_sample(p, region.as_deref());
        if bed <= 0.0
            || (!include_wet
                && self
                    .water_candidates(p, solid)
                    .is_some_and(|c| c.depth_over(solid) > 0.0))
        {
            return None;
        }
        Some(self.ecological_surface(p, field, bed, solid.ice_m, region.as_ref(), 0.0))
    }

    fn ecological_surface(
        &self,
        p: DVec3,
        field: EnvironmentSample,
        bed: f64,
        ice: f64,
        local: Option<&Arc<Region>>,
        spacing_m: f64,
    ) -> EcologicalSurface {
        let parent = self.parent_sample(p, field.base_bed_m, 0.0);
        let mut site = EcologicalSite {
            bed_m: bed,
            ice_m: ice,
            grade: parent.conditioning.regional_grade,
            depression_m: 0.0,
            sediment_m: 0.0,
            erodibility: parent.conditioning.erodibility,
            spacing_m,
        };
        if bed > 0.0
            && let Some(region) =
                local.and_then(|hint| self.region_near(p, regional::LEVEL, Some(hint)))
        {
            let east = DVec3::Z.cross(p).try_normalize().unwrap_or(DVec3::Y);
            let north = p.cross(east);
            let radius = ECOLOGY_RADIUS_M;
            let [e, w, n, s] = [east, -east, north, -north].map(|axis| {
                let q = (p + (radius / PLANET_RADIUS_M) * axis).normalize();
                self.regional_sample_near(q, Some(&region)).bed_m
            });
            site.grade = (e - w).hypot(n - s) / (2.0 * radius);
            site.depression_m = 0.25 * (e + w + n + s) - bed;
            site.sediment_m = region.at(p, parent).sediment_m;
            // Regional sediment and depression vary on the ~400 m region grid.
            // At coarse vertex spacing they alias into a per-vertex colour
            // checkerboard, so fade them out with the sampling resolution.
            let resolved = 1.0 - smoothstep((spacing_m - 120.0) / 300.0);
            site.sediment_m *= resolved;
            site.depression_m *= resolved;
        }
        reconstruct(field, site, p, self.snapshot.settings.seed as u32)
    }

    /// The mesh and ecology use the same shared endpoint tier on stitched edges.
    /// Paint is independently refreshed when the appearance key changes.
    ///
    /// With `use_ecology` and the natural overlay, cover is reconstructed per
    /// vertex and two material-detail channels are returned. Other combinations
    /// fall back to [`Self::solid_colors`] with empty detail, so `nearest`,
    /// diagnostics and level-0 atlas patches never pay for cover reconstruction.
    pub fn paint_solid(
        &self,
        tile: &Tile,
        overlay: Overlay,
        nearest: bool,
        detail: bool,
        use_ecology: bool,
    ) -> PaintedSolid {
        if !use_ecology || overlay != Overlay::Natural || nearest || tile.patch.key.level() == 0 {
            return (
                self.solid_colors(tile, overlay, nearest, detail),
                Default::default(),
                Vec::new(),
            );
        }
        let region = self.region_at(tile.patch.key.center(), tile.patch.key.level());
        let count = tile.solid_samples.len();
        let mut colors = Vec::with_capacity(count);
        let mut weights = [Vec::with_capacity(count), Vec::with_capacity(count)];
        let mut cover = Vec::with_capacity(count);
        for (i, (p, level)) in tile.vertices().enumerate() {
            let (field, _) = sample_environment(&self.snapshot, p).unwrap();
            let spacing_m =
                2.0 * PLANET_RADIUS_M / (f64::from(1_u32 << level) * f64::from(SEGMENTS));
            let ecology = self.ecological_surface(
                p,
                field,
                f64::from(tile.bed_m[i]),
                tile.solid_samples[i].ice_m,
                region.as_ref().filter(|_| level >= regional::LEVEL),
                spacing_m,
            );
            let [rock_vegetation, [soil, _]] = ecology.detail_weights();
            colors.push(ecology.reflectance_roughness.to_array());
            cover.push((ecology.cover.snow + ecology.cover.land_ice) as f32);
            weights[0].push(rock_vegetation);
            weights[1].push([soil, spacing_m as f32]);
        }
        (colors, weights, cover)
    }

    /// Terrain and water vertex colours for a prepared tile.
    ///
    /// `terrain` is indexed like `tile.vertices()`; `water` like the water
    /// geometry's vertex positions. This is display data only.
    pub fn colors(&self, tile: &Tile, overlay: Overlay, nearest: bool, detail: bool) -> TileColors {
        let (terrain, material_detail, cover) =
            self.paint_solid(tile, overlay, nearest, detail, true);
        let water = self.water_colors(tile, overlay, nearest, detail);
        TileColors {
            terrain,
            water,
            material_detail,
            cover,
        }
    }

    /// Terrain vertex colours without ecology, including the bare-rock slope tint.
    ///
    /// `nearest` selects per-cell climate instead of the continuous field;
    /// `detail` enables metre-scale tonal noise. Both are display quality knobs
    /// and do not affect the canonical surface.
    pub fn solid_colors(
        &self,
        tile: &Tile,
        overlay: Overlay,
        nearest: bool,
        detail: bool,
    ) -> Vec<[f32; 4]> {
        tile.vertices()
            .enumerate()
            .map(|(i, (p, _))| {
                let solid = tile.solid_samples[i];
                let normal = glam::Vec3::from_array(tile.terrain.normal[i]).as_dvec3();
                let bed = f64::from(tile.bed_m[i]);
                let mut color = self.color(
                    p,
                    bed,
                    solid.ice_m,
                    normal,
                    tile.patch,
                    (overlay, nearest, detail),
                );
                if overlay == Overlay::Natural && bed > 0.0 {
                    let rock = ((1.0 - normal.dot(p)).max(0.0) * 6.0).min(0.6) as f32;
                    for (channel, bare) in color.iter_mut().zip([0.26, 0.22, 0.19]) {
                        *channel = *channel * (1.0 - rock) + bare * rock;
                    }
                }
                color
            })
            .collect()
    }

    /// Water vertex colours from water kind and depth.
    ///
    /// Natural mode uses the depth-dependent reflectance. Other overlays sample
    /// the land/data colour at the water surface, with `Coverage` marking liquid.
    pub fn water_colors(
        &self,
        tile: &Tile,
        overlay: Overlay,
        nearest: bool,
        detail: bool,
    ) -> Vec<[f32; 4]> {
        tile.water
            .normal
            .iter()
            .zip(tile.water_depth_m.iter().zip(tile.water_kinds.iter()))
            .map(|(&p, (&depth, &kind))| {
                let p = glam::Vec3::from_array(p).as_dvec3();
                match overlay {
                    Overlay::Natural => water_reflectance(kind, depth).to_array(),
                    Overlay::Coverage => [0.02, 0.25, 0.9, 1.0],
                    _ => self.color(
                        p,
                        -f64::from(depth),
                        0.0,
                        p,
                        tile.patch,
                        (overlay, nearest, detail),
                    ),
                }
            })
            .collect()
    }

    /// Grounded ice displacement in metres, independent of seasonal snow and sea ice.
    ///
    /// This is exactly the amount [`Self::solid_m`] adds to the bed, faded to zero
    /// within 30 m of the datum. It is not seasonal snow and does not include sea
    /// ice.
    pub fn grounded_ice_m(&self, direction: DVec3) -> f64 {
        let p = direction.normalize();
        self.solid_sample(p, self.region_at(p, regional::LEVEL).as_deref())
            .1
            .ice_m
    }

    /// Canonical solid height including grounded ice, relative to the sea datum.
    ///
    /// This is the geometry and collision surface. Seasonal snow and sea ice do
    /// not change it, so terrain stays stable through weather.
    pub fn solid_m(&self, direction: DVec3) -> f64 {
        let p = direction.normalize();
        let region = self.region_at(p, regional::LEVEL);
        self.solid_sample(p, region.as_deref()).1.height_m
    }

    /// Canonical water at the full geographic sampling tier.
    ///
    /// Returns `None` when the point is dry. Ocean is chosen first when solid is
    /// at or below the datum; otherwise a supported lake wins, then a named river
    /// that passes the storage, runoff and grounded-ice tests. Depth and level are
    /// canonical; `basin` and `reach` identify the source of the classification.
    pub fn water_at(&self, direction: DVec3) -> Option<WaterSample> {
        let p = direction.try_normalize()?;
        let region = self.region_at(p, regional::LEVEL);
        let (_, solid) = self.solid_sample(p, region.as_deref());
        let candidate = self.water_candidates(p, solid)?;
        if candidate.depth_over(solid) <= 0.0 {
            return None;
        }
        let named_flow = |c: RegionalChannel| {
            let runoff = self.snapshot.climate[c.reach.from as usize].annual_runoff_mm;
            let discharge = runoff * 0.001 * c.contributing_area_m2 / 31_536_000.0;
            (Some(c.basin), Some(c.reach), Some(discharge))
        };
        let (basin, reach, discharge) = match candidate.body {
            WaterBody::Ocean => solid
                .channel
                .filter(|c| c.marine_incision_m > 0.0)
                .map_or((None, None, None), named_flow),
            WaterBody::Lake(id) => (Some(id), None, None),
            WaterBody::River(_) => named_flow(solid.channel.unwrap()),
        };
        Some(WaterSample {
            kind: candidate.body.kind(),
            level_m: candidate.level_m,
            depth_m: candidate.level_m - solid.height_m,
            sea_ice_fraction: if candidate.body == WaterBody::Ocean {
                sample_environment(&self.snapshot, p)?.0.sea_ice_fraction
            } else {
                0.0
            },
            reach,
            basin,
            inferred_discharge_m3_s: discharge,
        })
    }

    /// Water surface level in metres above the snapshot sea datum, or `None` when dry.
    pub fn water_m(&self, direction: DVec3) -> Option<f64> {
        self.water_at(direction).map(|water| water.level_m)
    }

    /// Liquid candidate at one vertex, in ocean → lake → river precedence.
    ///
    /// Ocean exists whenever solid is at or below the datum. A lake candidate
    /// survives even if its depth is not positive yet, so a shallower neighbour can
    /// still return it to the clipping loop. A river is suppressed by potential
    /// storage, grounded ice ≥ 0.2 m, or runoff below 25 mm/yr; those are the
    /// canonical conditions for visible flow.
    fn water_candidates(&self, p: DVec3, solid: SolidSample) -> Option<WetCandidate> {
        if solid.height_m <= 0.0 {
            return Some(WetCandidate {
                body: WaterBody::Ocean,
                level_m: 0.0,
                extent_m: f64::INFINITY,
            });
        }
        let lakes = self.lakes.get_or_init(|| {
            let mut conditions = vec![None; self.snapshot.bed_m.len()];
            for basin in &self.snapshot.drainage.basins {
                let level = basin
                    .members
                    .iter()
                    .filter_map(|&i| {
                        let i = i as usize;
                        let depth = self.snapshot.climate[i].lake_depth_m;
                        (depth > 0.0).then_some(self.snapshot.bed_m[i] + depth)
                    })
                    .reduce(f64::min);
                if let Some(level) = level {
                    let condition = LakeCondition {
                        id: BasinId(basin.outlet),
                        level_m: level.min(basin.spill_m),
                    };
                    for &i in &basin.members {
                        conditions[i as usize] = Some(condition);
                    }
                }
            }
            if conditions.iter().all(Option::is_none) {
                Box::new([])
            } else {
                conditions.into()
            }
        });
        let lake = self.lake_support(p, lakes);
        if let Some(candidate) = lake
            && candidate.depth_over(solid) > 0.0
        {
            return Some(candidate);
        }
        let Some(channel) = solid.channel else {
            return lake;
        };
        if channel.potential_storage
            || solid.ice_m >= 0.2
            || !stream_runoff(self.snapshot.climate[channel.reach.from as usize].annual_runoff_mm)
        {
            return lake;
        }
        Some(WetCandidate {
            body: WaterBody::River(channel.basin),
            level_m: channel.water_level_m,
            // Convert distance to a signed clipping signal comparable to bank relief.
            extent_m: channel.bank_distance_m * 0.12,
        })
    }

    /// The best-supported lake candidate at a direction.
    ///
    /// Interpolation taps compete by accumulated weight; levels are never blended.
    /// That categorical rule is what keeps a lake edge from smearing into a
    /// neighbouring basin. Support below 0.5 yields a negative `extent_m` and
    /// therefore no visible water.
    fn lake_support(&self, p: DVec3, lakes: &[Option<LakeCondition>]) -> Option<WetCandidate> {
        if lakes.is_empty() {
            return None;
        }
        // At most 19 taps for the triangular stencil (one center and six
        // incident cells per corner). Compete by support without blending levels.
        let mut supported = [None::<(LakeCondition, f64)>; 19];
        self.snapshot.surface.visit_interpolation(p, |i, weight| {
            if let Some(lake) = lakes[i]
                && weight > 0.0
            {
                let slot = supported
                    .iter_mut()
                    .find(|entry| entry.is_none_or(|(other, _)| other.id == lake.id))
                    .expect("at most one lake per interpolation tap");
                slot.get_or_insert((lake, 0.0)).1 += weight;
            }
        })?;
        let (lake, support) = supported
            .into_iter()
            .flatten()
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.id.0.cmp(&a.0.id.0)))?;
        Some(WetCandidate {
            body: WaterBody::Lake(lake.id),
            level_m: lake.level_m,
            extent_m: 1000.0 * (support - 0.5),
        })
    }

    /// Stable ground position in geocentric metres for this committed snapshot.
    ///
    /// Uses the canonical solid height plus an analytic normal at the regional
    /// tier. Prefer this over [`Tile::ground_at`] for placement, collision probes
    /// and camera clearance; the tile hit follows the displayed cut instead.
    pub fn ground_at(&self, direction: DVec3) -> SurfacePoint {
        let p = direction.normalize();
        SurfacePoint {
            position_m: p * (PLANET_RADIUS_M + self.snapshot.sea_level_m + self.solid_m(p)),
            normal: self.solid_normal(p, regional::LEVEL, 1.0, 0.0, None),
        }
    }

    /// Interpolate the physical bed and grounded ice, weighted by area.
    ///
    /// Ice is only accumulated over land cells so an ocean cell cannot contribute
    /// grounded ice. The caller applies the coastal fade before adding it to bed.
    fn base_and_ice(&self, p: DVec3) -> (f64, f64) {
        let mut base = 0.0;
        let mut ice = 0.0;
        self.snapshot
            .surface
            .visit_interpolation(p, |i, w| {
                let bed = self.snapshot.bed_m[i];
                base += w * bed;
                if bed >= 0.0 {
                    ice += w * self.snapshot.climate[i].grounded_ice_m;
                }
            })
            .unwrap();
        (base, ice * smoothstep(base / 30.0))
    }

    /// Analytic outward normal of the canonical solid surface.
    ///
    /// Two central chords in the tangent plane, each sampled at `step_m`, give a
    /// stable normal without depending on draw-triangle topology. At a border the
    /// chord may cross into a neighbouring patch; the canonical query makes that
    /// seamless. `level` selects whether the regional tier applies.
    fn solid_normal(
        &self,
        point: DVec3,
        level: u8,
        step_m: f64,
        spacing_m: f64,
        local: Option<&Arc<Region>>,
    ) -> DVec3 {
        let east = DVec3::Z.cross(point).try_normalize().unwrap_or(DVec3::Y);
        let north = point.cross(east).normalize();
        let sample = |tangent: DVec3| {
            let direction = (point + tangent * (step_m / PLANET_RADIUS_M)).normalize();
            let region = self.region_near(direction, level, local);
            let height = self
                .solid_at_spacing(direction, region.as_deref(), spacing_m)
                .1
                .height_m;
            direction * (PLANET_RADIUS_M + self.snapshot.sea_level_m + height)
        };
        let across = sample(east) - sample(-east);
        let along = sample(north) - sample(-north);
        across.cross(along).try_normalize().unwrap_or(point)
    }

    fn color(
        &self,
        p: DVec3,
        bed: f64,
        ice: f64,
        normal: DVec3,
        patch: Patch,
        (overlay, nearest, detail): (Overlay, bool, bool),
    ) -> [f32; 4] {
        // Geometry diagnostics avoid consulting the climate array.
        let height = bed + ice;
        let geometry = match overlay {
            Overlay::Normal => Some((0.5 + 0.5 * normal.as_vec3()).to_array()),
            Overlay::Coverage => Some([0.17, 0.7, 0.13]),
            Overlay::Depth => Some(gray(((height + 5000.0) / 10_000.0).clamp(0.0, 1.0))),
            Overlay::PatchLevel => Some(patch_color(patch, p)),
            Overlay::Elevation if height < 0.0 => Some(blend(
                [0.04, 0.23, 0.31],
                [0.008, 0.035, 0.14],
                (-height / 5500.0).clamp(0.0, 1.0) as f32,
            )),
            Overlay::Elevation => Some(ramp(
                height / 4900.0,
                [[0.10, 0.25, 0.08], [0.59, 0.34, 0.17], [0.96, 0.97, 0.98]],
            )),
            _ => None,
        };
        if let Some([r, g, b]) = geometry {
            return [r, g, b, 1.0];
        }

        let grid = &self.snapshot.surface;
        let climate_color = !matches!(
            overlay,
            Overlay::Plates | Overlay::CrustAge | Overlay::CellGrid | Overlay::Revision
        );
        let (c, id) = if climate_color && !nearest {
            sample_environment(&self.snapshot, p).unwrap()
        } else {
            let (id, _) = grid.locate(p).unwrap();
            let c = self.snapshot.climate[id];
            (
                EnvironmentSample {
                    base_bed_m: self.snapshot.bed_m[id],
                    land_reference_bed_m: self.snapshot.bed_m[id],
                    temperature_c: c.temperature_c,
                    annual_temperature_c: c.annual_temperature_c,
                    annual_precipitation_mm: c.annual_precipitation_mm,
                    annual_runoff_mm: c.annual_runoff_mm,
                    tree_fraction: c.tree_fraction,
                    grass_fraction: c.grass_fraction,
                    snow_mm: c.snow_mm,
                    grounded_ice_m: c.grounded_ice_m,
                    sea_ice_fraction: c.sea_ice_fraction,
                    soil_water_mm: c.soil_water_mm,
                    wind_m_s: wind(grid.cells()[id].center, c),
                },
                id,
            )
        };
        let geology = self.snapshot.geology[id];
        let color = match overlay {
            Overlay::Natural => {
                let frost = if nearest {
                    (ice / 22.0 + c.snow_mm / 200.0).clamp(0.0, 1.0)
                } else {
                    let snow = c.snow_cover(bed);
                    let grounded = smoothstep(ice / 22.0);
                    grounded + (1.0 - grounded) * snow
                } as f32;
                let vegetation = ((c.tree_fraction * 1.3 + 0.55 * c.grass_fraction)
                    * smoothstep(height / 45.0))
                .clamp(0.0, 1.0) as f32;
                let salt = self.snapshot.settings.seed as u32;
                let roughness = if detail {
                    (0.50 * value_noise(p * 415.0, salt)
                        + 0.34 * value_noise(p * 34_000.0, salt.wrapping_add(18))
                        + 0.26 * value_noise(p * 870_000.0, salt.wrapping_add(825)))
                        as f32
                } else {
                    0.0
                };
                let sand = [0.37 + 0.045 * roughness, 0.255 + 0.030 * roughness, 0.135];
                let cover = [0.046 + 0.018 * roughness, 0.19 + 0.046 * roughness, 0.075];
                let bare = blend(
                    sand,
                    [0.22, 0.18, 0.15],
                    (height.max(0.0) / 3200.0).min(1.0) as f32,
                );
                blend(blend(bare, cover, vegetation), [0.84, 0.91, 0.98], frost)
            }
            Overlay::Plates => id_color(geology.plate_id),
            Overlay::CellGrid => id_color(id as u32),
            Overlay::Revision => [0.4, 0.4, 0.4], // Filled from committed resource keys by the renderer.
            Overlay::CrustAge => ramp(
                geology.crust_age_myr / 1600.0,
                [[0.30, 0.043, 0.10], [0.17, 0.14, 0.45], [0.84, 0.66, 0.28]],
            ),
            Overlay::Temperature | Overlay::CurrentTemperature => {
                let temperature = if overlay == Overlay::Temperature {
                    c.annual_temperature_c
                } else {
                    c.temperature_c
                };
                ramp(
                    (temperature + 32.0) / 68.0,
                    [[0.04, 0.20, 0.65], [0.12, 0.64, 0.34], [0.83, 0.12, 0.04]],
                )
            }
            Overlay::Rainfall => ramp(
                c.annual_precipitation_mm / 2200.0,
                [[0.34, 0.22, 0.12], [0.045, 0.44, 0.34], [0.07, 0.44, 0.9]],
            ),
            Overlay::Runoff => ramp(
                c.annual_runoff_mm / 1400.0,
                [[0.15, 0.115, 0.085], [0.025, 0.42, 0.49], [0.28, 0.7, 0.96]],
            ),
            Overlay::Ice => blend(
                [0.035, 0.08, 0.12],
                [0.84, 0.96, 1.0],
                ((c.grounded_ice_m / 180.0)
                    .clamp(0.0, 1.0)
                    .max(c.sea_ice_fraction)) as f32,
            ),
            Overlay::Wind => ramp(
                c.wind_m_s.length() / 25.0,
                [[0.09, 0.09, 0.15], [0.13, 0.45, 0.62], [0.83, 0.74, 0.26]],
            ),
            Overlay::Tree => gray(c.tree_fraction),
            Overlay::Grass => gray(c.grass_fraction),
            Overlay::Snow => gray((c.snow_mm / 200.0).clamp(0.0, 1.0)),
            Overlay::GroundedIce => gray((c.grounded_ice_m / 180.0).clamp(0.0, 1.0)),
            Overlay::Soil => gray((c.soil_water_mm / 250.0).clamp(0.0, 1.0)),
            _ => unreachable!(),
        };
        [color[0], color[1], color[2], 1.0]
    }
}

fn gray(x: f64) -> [f32; 3] {
    [x as f32; 3]
}

fn id_color(id: u32) -> [f32; 3] {
    let hash = id.wrapping_add(11).wrapping_mul(0x9e37_79b1);
    let channel = |shift| ((hash >> shift) & 255_u32) as f32 / 470.0 + 0.14;
    [channel(0), channel(8), channel(16)]
}

fn patch_color(patch: Patch, p: DVec3) -> [f32; 3] {
    let (u, v) = patch.key.local_coordinates(p).unwrap_or((0.0, 0.0));
    if u.min(v).min(1.0 - u).min(1.0 - v) < 1e-8 {
        [0.9; 3]
    } else {
        id_color(u32::from(patch.key.level()))
    }
}

/// The regular patch grid in row-major order, including both edges.
///
/// This is the canonical sample set; any extra channel-refined vertices follow it.
fn directions(patch: Patch) -> impl Iterator<Item = DVec3> {
    (0..=SEGMENTS).flat_map(move |y| (0..=SEGMENTS).map(move |x| patch.key.sample(SEGMENTS, x, y)))
}

fn vertex_spacing(level: u8) -> f64 {
    2.0 * PLANET_RADIUS_M / f64::from(SEGMENTS << level)
}

/// Sampling tier for one regular patch vertex.
///
/// Corners take the coarsest incident tier from the cut. Vertices on a stitched
/// edge drop one level so both sides of a seam evaluate the same canonical tier.
fn vertex_level(patch: Patch, i: usize) -> u8 {
    let n = SEGMENTS as usize;
    let (x, y) = (i % (n + 1), i / (n + 1));
    if (x == 0 || x == n) && (y == 0 || y == n) {
        return patch.corner_levels[x / n + 2 * (y / n)];
    }
    let coarsened = (x == 0 && patch.coarser_edges & Edge::Left.mask() != 0)
        || (x == n && patch.coarser_edges & Edge::Right.mask() != 0)
        || (y == 0 && patch.coarser_edges & Edge::Bottom.mask() != 0)
        || (y == n && patch.coarser_edges & Edge::Top.mask() != 0);
    patch.key.level() - u8::from(coarsened)
}

/// Edge mask for a regular-grid vertex, used to match shared seam tiers.
///
/// A vertex on two edges carries both bits; intersecting two endpoint masks in
/// [`ReachMesh::midpoint`] yields the seam they share.
fn vertex_edges(i: usize) -> u8 {
    let n = SEGMENTS as usize + 1;
    let (x, y) = (i % n, i / n);
    (u8::from(x == 0) * Edge::Left.mask())
        | (u8::from(x == n - 1) * Edge::Right.mask())
        | (u8::from(y == 0) * Edge::Bottom.mask())
        | (u8::from(y == n - 1) * Edge::Top.mask())
}

/// Adaptive bisection of patch triangles near a regional channel.
///
/// Vertices track `(direction, tier, edge mask)`. A midpoint is inserted only when
/// the edge is long enough, the tier is fine enough for the regional solution and
/// the midpoint is near a channel. Both sides of a stitched edge use the lower
/// tier and the unordered endpoint pair, so the seam is watertight before any
/// water clipping.
struct ReachMesh<'a> {
    region: &'a Region,
    vertices: Vec<(DVec3, u8, u8)>,
    midpoints: HashMap<(u32, u32), Option<u32>>,
    ranges: Vec<u32>,
    patch: Patch,
}

impl ReachMesh<'_> {
    fn boundary_splits(&mut self, [a, b, c]: [u32; 3]) {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            if self.vertices[a as usize].2 & self.vertices[b as usize].2 != 0 {
                self.split_boundary(a, b);
            }
        }
    }

    fn split_boundary(&mut self, a: u32, b: u32) {
        if let Some(m) = self.midpoint(a, b) {
            self.split_boundary(a, m);
            self.split_boundary(m, b);
        }
    }

    fn longest_first(&self, [a, b, c]: [u32; 3]) -> [(u32, u32, u32); 3] {
        let mut edges = [(a, b, c), (b, c, a), (c, a, b)];
        let length = |a: u32, b: u32| {
            self.vertices[a as usize]
                .0
                .distance_squared(self.vertices[b as usize].0)
        };
        edges.sort_by(|a, b| length(b.0, b.1).total_cmp(&length(a.0, a.1)));
        edges
    }

    fn refine(&mut self, triangle: [u32; 3], out: &mut Vec<u32>) {
        let [(a, b, c), ..] = self.longest_first(triangle);
        // Bisect only the longest edge during sampling. Splitting a short edge
        // next to a blocked longest edge can generate an endless chain of slivers.
        if let Some(m) = self.midpoint(a, b) {
            self.refine([a, m, c], out);
            self.refine([m, b, c], out);
        } else {
            out.extend(triangle);
        }
    }

    fn close_edges(&mut self, indices: &mut Vec<u32>) {
        self.ranges.push(indices.len() as u32);
        let open = std::mem::take(indices);
        indices.reserve(open.len());
        for i in 0..self.ranges.len() - 1 {
            let (start, end) = (self.ranges[i] as usize, self.ranges[i + 1] as usize);
            self.ranges[i] = indices.len() as u32;
            for &triangle in open[start..end].as_chunks::<3>().0 {
                self.close_triangle(triangle, indices);
            }
        }
        *self.ranges.last_mut().unwrap() = indices.len() as u32;
    }

    fn close_triangle(&self, triangle: [u32; 3], out: &mut Vec<u32>) {
        let split = self
            .longest_first(triangle)
            .into_iter()
            .find_map(|(a, b, c)| {
                self.midpoints
                    .get(&(a.min(b), a.max(b)))
                    .copied()
                    .flatten()
                    .map(|m| (a, b, c, m))
            });
        // Close every previously split edge without inserting new vertices.
        if let Some((a, b, c, m)) = split {
            self.close_triangle([a, m, c], out);
            self.close_triangle([m, b, c], out);
        } else {
            out.extend(triangle);
        }
    }

    fn midpoint(&mut self, a: u32, b: u32) -> Option<u32> {
        let key = (a.min(b), a.max(b));
        if let Some(&mid) = self.midpoints.get(&key) {
            return mid;
        }
        let (p, _, pa) = self.vertices[a as usize];
        let (q, _, pb) = self.vertices[b as usize];
        let edges = pa & pb;
        let tier = self.patch.key.level() - u8::from(edges & self.patch.coarser_edges != 0);
        let metres = p.distance(q) * PLANET_RADIUS_M;
        // Both sides of a stitched edge use its lower tier and the same unordered
        // endpoints. Limit the finer geometry to a narrow neighborhood of the reach.
        let mid = (p + q).normalize();
        let result = (tier > regional::LEVEL
            && metres > 16.0
            && self.region.near_channel(mid, metres * 0.55))
        .then(|| {
            let id = self.vertices.len() as u32;
            self.vertices.push((mid, tier, edges));
            id
        });
        self.midpoints.insert(key, result);
        result
    }
}

/// Whether annual runoff at a reach source supports visible river flow.
///
/// The 25 mm/yr threshold is a canonical visibility rule, not a core hydrology
/// limit; below it a regional channel is reported but drawn dry.
pub(crate) fn stream_runoff(annual_runoff_mm: f64) -> bool {
    annual_runoff_mm >= 25.0
}

/// Drop odd edge vertices from draw connectivity. Both surfaces therefore have
/// the same undivided segment to interpolate and clip at any shoreline crossing.
///
/// On a coarser edge the fine patch collapses every other vertex into its coarse
/// neighbour. Both sides select the same fixed parity, so normals, bed values and
/// water contours match exactly along the seam.
fn quad(patch: Patch, x: u32, y: u32) -> [[u32; 3]; 2] {
    let vertex = |mut x: u32, mut y: u32| {
        if (x == 0 && patch.coarser_edges & Edge::Left.mask() != 0)
            || (x == SEGMENTS && patch.coarser_edges & Edge::Right.mask() != 0)
        {
            y &= !1;
        }
        if (y == 0 && patch.coarser_edges & Edge::Bottom.mask() != 0)
            || (y == SEGMENTS && patch.coarser_edges & Edge::Top.mask() != 0)
        {
            x &= !1;
        }
        y * (SEGMENTS + 1) + x
    };
    let a = vertex(x, y);
    let b = vertex(x + 1, y);
    let c = vertex(x, y + 1);
    let d = vertex(x + 1, y + 1);
    if x + 1 == SEGMENTS
        && y + 1 == SEGMENTS
        && patch.coarser_edges & (Edge::Right.mask() | Edge::Top.mask())
            == (Edge::Right.mask() | Edge::Top.mask())
    {
        [[a, b, d], [a, d, c]]
    } else {
        [[a, b, c], [b, d, c]]
    }
}

/// Maximum radial gap between a sampled surface and the flat `SEGMENTS` grid.
///
/// Probes one quad from each 3×3 block with three points: one inside each
/// triangle and the shared diagonal midpoint. This is a sampled estimate, not a
/// strict bound; a narrow ridge between probes can be missed. Patches from a
/// macro tier add their unresolved regional uncertainty in
/// [`Landscape::geometric_error`].
fn sampled_error(key: TileKey, mut radius: impl FnMut(DVec3) -> f64) -> f64 {
    let mut error: f64 = 0.0;
    // One quad from each 3×3 block. Three probes include the diagonal and both
    // triangle interiors. This estimate does not bound between-probe extrema.
    for y in (1..SEGMENTS).step_by(3) {
        for x in (1..SEGMENTS).step_by(3) {
            let [a, b, c, d] = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)].map(|(u, v)| {
                let p = key.sample(SEGMENTS, u, v);
                p * radius(p)
            });
            for (u, v, triangle) in [(1, 2, [a, b, c]), (2, 2, [a, b, c]), (3, 2, [b, d, c])] {
                let p = key.sample(4 * SEGMENTS, 4 * x + u, 4 * y + v);
                let normal = (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0]);
                let triangle_radius = normal.dot(triangle[0]) / normal.dot(p);
                error = error.max((radius(p) - triangle_radius).abs());
            }
        }
    }
    error
}

/// Diffuse water-column scatter and a two-way, near-vertical bottom path.
pub(crate) fn water_reflectance(kind: WaterKind, depth_m: f32) -> glam::Vec4 {
    use glam::Vec3;
    let (scatter, bottom, absorption, roughness) = match kind {
        WaterKind::Ocean => (
            Vec3::new(0.009, 0.029, 0.065),
            Vec3::new(0.083, 0.121, 0.139),
            Vec3::new(0.090, 0.027, 0.016),
            0.55,
        ),
        WaterKind::Lake => (
            Vec3::new(0.017, 0.055, 0.076),
            Vec3::new(0.120, 0.119, 0.077),
            Vec3::new(0.42, 0.19, 0.15),
            0.35,
        ),
        WaterKind::River => (
            Vec3::new(0.034, 0.088, 0.078),
            Vec3::new(0.126, 0.128, 0.078),
            Vec3::new(0.93, 0.47, 0.39),
            0.43,
        ),
    };
    let path = 2.0 * depth_m.max(0.0);
    let transmission = -path * absorption;
    let transmission = Vec3::new(
        transmission.x.exp(),
        transmission.y.exp(),
        transmission.z.exp(),
    );
    (scatter + transmission * (bottom - scatter)).extend(roughness)
}

impl WaterBody {
    fn kind(self) -> WaterKind {
        match self {
            Self::Ocean => WaterKind::Ocean,
            Self::Lake(_) => WaterKind::Lake,
            Self::River(_) => WaterKind::River,
        }
    }
}

impl WetCandidate {
    /// Positive wetness signal: water above the solid and inside its support.
    fn depth_over(self, solid: SolidSample) -> f64 {
        (self.level_m - solid.height_m).min(self.extent_m)
    }
}

impl Tile {
    fn vertices(&self) -> impl Iterator<Item = (DVec3, u8)> {
        directions(self.patch)
            .enumerate()
            .map(|(i, p)| (p, vertex_level(self.patch, i)))
            .chain(self.extra_vertices.iter().copied())
    }

    /// Retained CPU allocations associated with this prepared draw patch.
    ///
    /// Counts geometry capacities and sample arrays, not GPU buffers. Used for
    /// memory accounting and eviction decisions.
    pub fn buffer_bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        let geometry = |g: &Geometry| {
            (g.position.capacity() + g.normal.capacity()) * size_of::<[f32; 3]>()
                + g.indices.capacity() * size_of::<u32>()
        };
        geometry(&self.terrain)
            + geometry(&self.water)
            + size_of_val(&*self.bed_m)
            + size_of_val(&*self.solid_samples)
            + size_of_val(&*self.water_depth_m)
            + size_of_val(&*self.water_kinds)
            + size_of_val(&*self.extra_vertices)
            + size_of_val(&*self.feature_ranges)
    }

    /// Intersect a radial query with this tile's displayed solid triangles, including edge stitching.
    ///
    /// Returns a point on the drawn triangle, with the flat triangle normal. Use
    /// [`Landscape::ground_at`] when a canonical normal and placement are needed;
    /// use this when the answer must match exactly what is rendered.
    pub fn ground_at(&self, direction: DVec3) -> Option<SurfacePoint> {
        let direction = direction.normalize_or_zero();
        let (u, v) = self.patch.key.local_coordinates(direction)?;
        let x = ((u * f64::from(SEGMENTS)) as u32).min(SEGMENTS - 1);
        let y = ((v * f64::from(SEGMENTS)) as u32).min(SEGMENTS - 1);
        let position = |i: u32| {
            DVec3::from(glam::Vec3::from_array(self.terrain.position[i as usize])) + self.origin_m
        };
        // Search adjacent quads too. A stitched edge can shift a hit across the nominal boundary.
        for row in y.saturating_sub(1)..=(y + 1).min(SEGMENTS - 1) {
            for col in x.saturating_sub(1)..=(x + 1).min(SEGMENTS - 1) {
                let quad_id = (row * SEGMENTS + col) as usize;
                let simple = quad(self.patch, col, row);
                let triangles = if self.feature_ranges.is_empty() {
                    &simple[..]
                } else {
                    let start = self.feature_ranges[quad_id] as usize;
                    let end = self.feature_ranges[quad_id + 1] as usize;
                    self.terrain.indices[start..end].as_chunks::<3>().0
                };
                for &ids in triangles {
                    let [a, b, c] = ids.map(position);
                    if let Some((distance_m, normal)) = intersect([a, b, c], DVec3::ZERO, direction)
                    {
                        return Some(SurfacePoint {
                            position_m: direction * distance_m,
                            normal,
                        });
                    }
                }
            }
        }
        None
    }

    /// Intersect the same triangles submitted to the renderer, including solid and water surfaces.
    ///
    /// Water is tested after solid and only wins when it is nearer along the ray.
    pub fn hit(&self, origin_m: DVec3, direction: DVec3, far_m: f64) -> Option<SurfaceHit> {
        self.hit_surface(origin_m, direction, far_m, true)
    }

    /// Ray-cast a tile, optionally excluding water.
    ///
    /// `origin_m` and `far_m` are geocentric metres. Pass a unit `direction` so
    /// the returned ray parameter is a distance in metres. A cheap bounds test
    /// rejects clearly missed rays before triangle intersection.
    pub fn hit_surface(
        &self,
        origin_m: DVec3,
        direction: DVec3,
        far_m: f64,
        include_water: bool,
    ) -> Option<SurfaceHit> {
        let local_origin = origin_m - self.origin_m;
        let along = -local_origin.dot(direction);
        let closest = (local_origin + direction * along.max(0.0)).length_squared();
        let extent = self.bounds_radius_m;
        if closest > extent.powi(2) || along - extent > far_m {
            return None;
        }
        let mut result = None;
        let mut nearest = far_m;
        let solid = std::iter::once((&self.terrain, false));
        let water = include_water.then_some((&self.water, true));
        for (geometry, is_water) in solid.chain(water) {
            for &indices in geometry.indices.as_chunks::<3>().0 {
                let triangle = indices
                    .map(|i| glam::Vec3::from_array(geometry.position[i as usize]).as_dvec3());
                if let Some((distance_m, normal)) = intersect(triangle, local_origin, direction)
                    && distance_m < nearest
                {
                    nearest = distance_m;
                    result = Some(SurfaceHit {
                        point: SurfacePoint {
                            position_m: origin_m + direction * distance_m,
                            normal,
                        },
                        distance_m,
                        is_water,
                        water_kind: is_water.then(|| self.water_kinds[indices[0] as usize]),
                    });
                }
            }
        }
        result
    }
}

fn intersect([a, b, c]: [DVec3; 3], origin: DVec3, ray: DVec3) -> Option<(f64, DVec3)> {
    let (ab, ac) = (b - a, c - a);
    let cross = ray.cross(ac);
    let determinant = ab.dot(cross);
    if determinant.abs() < 1e-15 {
        return None;
    }
    let offset = origin - a;
    let u = offset.dot(cross) / determinant;
    let q = offset.cross(ab);
    let v = ray.dot(q) / determinant;
    let t = ac.dot(q) / determinant;
    if u >= -1e-8 && v >= -1e-8 && u + v <= 1.0 + 1e-8 && t > 0.0 {
        return Some((t, ab.cross(ac).normalize()));
    }
    None
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn ramp(x: f64, colors: [[f32; 3]; 3]) -> [f32; 3] {
    let t = (x.clamp(0.0, 1.0) * 2.0) as f32;
    if t <= 1.0 {
        blend(colors[0], colors[1], t)
    } else {
        blend(colors[1], colors[2], t - 1.0)
    }
}

#[cfg(test)]
pub(crate) fn test_lake_basin(world: &mut WorldSnapshot, members: Vec<u32>, spill_m: f64) {
    let ocean: Vec<_> = world.bed_m.iter().map(|&bed| bed < 0.0).collect();
    let mut drainage =
        terra_core::hydrology::Drainage::build(&world.surface, &world.bed_m, &ocean).unwrap();
    drainage.basins = vec![terra_core::hydrology::Basin {
        outlet: members[0],
        members,
        spill_m,
    }];
    world.drainage = Arc::new(drainage);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Face;
    use terra_core::simulation::{Simulation, WorldSettings};

    #[test]
    fn cached_stencils_follow_the_sample_across_domain_and_face_edges() {
        let world = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        let landscape = Landscape::new(Arc::new(world));
        let level = regional::LEVEL;
        for p in [DVec3::X, DVec3::new(1.0, 1.0, 0.2).normalize()] {
            let local = landscape.region_at(p, level).unwrap();
            let mut crossed = false;
            for offset in [-0.00001, 0.0, 0.00001] {
                let q = (p + offset * DVec3::Y).normalize();
                crossed |= TileKey::at(q, level) != local.key;
                assert_eq!(
                    landscape.regional_sample_near(q, Some(&local)),
                    landscape.regional_sample(q)
                );
                assert_eq!(
                    landscape.solid_normal(q, level, 10.0, 4.0, Some(&local)),
                    landscape.solid_normal(q, level, 10.0, 4.0, None)
                );
                assert!(landscape.region_near(q, level - 1, Some(&local)).is_none());
            }
            assert!(crossed);
        }
    }

    #[test]
    fn shared_positions_and_collision_at_fixed_revision() {
        let mut simulation = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let landscape = Landscape::new(Arc::new(simulation.snapshot()));
        let east = landscape.tile(Patch::unstitched(TileKey::root(Face::East)));
        let forward = landscape.tile(Patch::unstitched(TileKey::root(Face::Forward)));
        let stride = SEGMENTS as usize + 1;
        for y in 0..stride {
            assert_eq!(
                east.bed_m[y * stride + stride - 1],
                forward.bed_m[y * stride]
            );
            assert_eq!(
                east.terrain.normal[y * stride + stride - 1],
                forward.terrain.normal[y * stride]
            );
        }
        let position = DVec3::new(1.0, 0.3, 0.2).normalize();
        let found = east.ground_at(position).unwrap();
        assert!((found.position_m.normalize() - position).length() < 1e-12);
        assert!(found.normal.dot(position) > 0.99);
        let rebuilt = landscape.tile(east.patch);
        assert_eq!(rebuilt.terrain.position, east.terrain.position);
        assert_eq!(rebuilt.bed_m, east.bed_m);
    }

    #[test]
    fn ecological_paint_matches_across_cube_faces_and_excludes_submerged_placement() {
        let mut world = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        world.bed_m = vec![400.0; world.bed_m.len()].into();
        for cell in Arc::make_mut(&mut world.climate) {
            cell.tree_fraction = 0.5;
            cell.grass_fraction = 0.2;
            cell.snow_mm = 0.0;
            cell.grounded_ice_m = 0.0;
            cell.lake_depth_m = 0.0;
        }
        let landscape = Landscape::new(Arc::new(world));
        let east = TileKey::root(Face::East).children()[1];
        let forward = east.neighbor(Edge::Right);
        assert_eq!(forward.face(), Face::Forward);
        let tile = |key| landscape.tile(Patch::unstitched(key));
        let a = landscape.colors(&tile(east), Overlay::Natural, false, true);
        let b = landscape.colors(&tile(forward), Overlay::Natural, false, true);
        assert!(a.cover.iter().all(|&cover| cover == 0.0));
        assert!(a.terrain.iter().all(|rgba| (0.08..=1.0).contains(&rgba[3])));
        let stride = SEGMENTS as usize + 1;
        for y in 0..stride {
            let i = y * stride + stride - 1;
            let j = y * stride;
            assert_eq!(a.terrain[i], b.terrain[j]);
            for (left, right) in a.material_detail.iter().zip(&b.material_detail) {
                assert_eq!(left[i], right[j]);
            }
        }
        let p = east.center();
        let mut landscape = Landscape::with_parent(landscape.snapshot, ParentSource::Physical);
        assert!(landscape.ecology_at(p).is_some());
        let mut flooded = (*landscape.snapshot).clone();
        let members = (0..flooded.bed_m.len() as u32).collect();
        test_lake_basin(&mut flooded, members, 460.0);
        for cell in Arc::make_mut(&mut flooded.climate) {
            cell.lake_depth_m = 30.0;
        }
        landscape.set_snapshot(Arc::new(flooded));
        assert!(landscape.water_m(p).is_some());
        assert!(landscape.ecology_at(p).is_none());
    }

    #[test]
    fn analytic_sphere_positions_and_normals_are_radial() {
        let mut simulation = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let mut world = simulation.snapshot();
        world.bed_m = vec![0.0; world.bed_m.len()].into();
        let radius = PLANET_RADIUS_M + world.sea_level_m;
        let landscape = Landscape::new(Arc::new(world));
        for face in Face::ALL {
            let patch = Patch::unstitched(TileKey::root(face));
            let tile = landscape.tile(patch);
            assert!(tile.water.indices.is_empty());
            for (i, dir) in directions(patch).enumerate() {
                let normal = glam::Vec3::from_array(tile.terrain.normal[i]).as_dvec3();
                let point =
                    tile.origin_m + glam::Vec3::from_array(tile.terrain.position[i]).as_dvec3();
                assert!(point.distance(dir * radius) < 0.5);
                assert!(normal.dot(dir) > 0.999);
            }
        }
    }

    #[test]
    fn sewn_child_edges_follow_coarse_triangles_across_faces() {
        let mut simulation = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let landscape = Landscape::new(Arc::new(simulation.snapshot()));
        let parent = TileKey::root(Face::East);
        let child = landscape.tile(Patch {
            key: parent.children()[1],
            coarser_edges: Edge::Right.mask(),
            corner_levels: [0; 4],
        });
        let neighbor = landscape.tile(Patch::unstitched(TileKey::root(Face::Forward)));
        let width = SEGMENTS as usize + 1;
        let position = |tile: &Tile, index| {
            tile.origin_m + DVec3::from(glam::Vec3::from_array(tile.terrain.position[index]))
        };
        for y in (0..width).step_by(2) {
            let start = position(&neighbor, y / 2 * width);
            let expected = start;
            let actual = position(&child, y * width + width - 1);
            assert_eq!(
                child.terrain.normal[y * width + width - 1],
                neighbor.terrain.normal[y / 2 * width]
            );
            // Orbital patch vertices are f32 offsets from different f64 origins.
            assert!(
                expected.distance(actual) < 0.4,
                "edge sample {y}: {} m",
                expected.distance(actual)
            );
        }
        let (ray, hit) = {
            let p = child.patch.key.center();
            let ray = (PLANET_RADIUS_M + 20_000.0) * p;
            (ray, child.hit(ray, -p, 2e6).unwrap())
        };
        assert!(hit.point.position_m.distance(ray) > 100.0);
        assert!(hit.point.normal.dot(hit.point.position_m.normalize()) > 0.9);
    }

    #[test]
    fn all_stitch_masks_cover_the_patch_with_outward_triangles() {
        use std::collections::BTreeMap;

        let n = SEGMENTS;
        let xy = |i| glam::IVec2::new((i % (n + 1)) as i32, (i / (n + 1)) as i32);
        for mask in 0..16 {
            let patch = Patch {
                coarser_edges: mask,
                ..Patch::unstitched(TileKey::root(Face::East))
            };
            let mut edges = BTreeMap::<_, u8>::new();
            let mut twice_area = 0;
            for y in 0..n {
                for x in 0..n {
                    for [a, b, c] in quad(patch, x, y) {
                        if a == b || b == c || c == a {
                            continue;
                        }
                        let area = (xy(b) - xy(a)).perp_dot(xy(c) - xy(a));
                        assert!(area > 0, "mask {mask} at {x},{y}");
                        twice_area += area;
                        for (a, b) in [(a, b), (b, c), (c, a)] {
                            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                        }
                    }
                }
            }
            assert_eq!(twice_area, 2 * (n * n) as i32);
            for ((a, b), uses) in edges {
                let a = xy(a);
                let b = xy(b);
                let edge = match (a.x == b.x, a.y == b.y) {
                    (true, false) if a.x == 0 => Some(Edge::Left),
                    (true, false) if a.x == n as i32 => Some(Edge::Right),
                    (false, true) if a.y == 0 => Some(Edge::Bottom),
                    (false, true) if a.y == n as i32 => Some(Edge::Top),
                    _ => None,
                };
                if let Some(edge) = edge {
                    assert_eq!(uses, 1);
                    assert_eq!(
                        (a - b).abs().max_element(),
                        1 + i32::from(mask & edge.mask() != 0)
                    );
                } else {
                    assert_eq!(uses, 2, "mask {mask}, internal edge {a} to {b}");
                }
            }
        }
    }

    #[test]
    fn measured_error_distinguishes_a_plane_sphere_and_subcell_ridge() {
        let key = TileKey::root(Face::East);
        let normal = DVec3::new(1.0, 0.1, -0.16).normalize();
        assert!(sampled_error(key, |p| PLANET_RADIUS_M / p.dot(normal)) < 1e-7);
        let sphere = sampled_error(key, |_| PLANET_RADIUS_M);
        assert!((9_000.0..12_000.0).contains(&sphere));
        let child = sampled_error(key.children()[0], |_| PLANET_RADIUS_M);
        assert!(child < sphere * 0.3);
        let probe = key.sample(4 * SEGMENTS, 4 * 13 + 2, 4 * 13 + 2);
        let ridge = sampled_error(key, |p| {
            PLANET_RADIUS_M + 30_000.0 * (1.0 - 300.0 * p.distance(probe)).max(0.0)
        });
        assert!(ridge >= sphere + 20_000.0);
    }

    #[test]
    fn every_cube_seam_shares_mixed_resolution_positions_and_ice_normals() {
        let mut world = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        world.bed_m = vec![400.0; world.bed_m.len()].into();
        for (i, climate) in Arc::make_mut(&mut world.climate).iter_mut().enumerate() {
            let p = world.surface.cells()[i].center;
            climate.grounded_ice_m = 1500.0 + 700.0 * p.dot(DVec3::new(0.3, 0.5, 0.8));
        }
        let landscape = Landscape::with_parent(Arc::new(world), ParentSource::Physical);
        for face in Face::ALL {
            let root = TileKey::root(face);
            let edge_child = |edge| match edge {
                Edge::Left | Edge::Bottom => 0,
                Edge::Right => 1,
                Edge::Top => 2,
            };
            for edge in Edge::ALL {
                let coarse = landscape.tile(Patch::unstitched(root.neighbor(edge)));
                let fine_key = root.children()[edge_child(edge)];
                let fine = landscape.tile(Patch {
                    key: fine_key,
                    coarser_edges: edge.mask(),
                    corner_levels: [0; 4],
                });
                compare_seam(&fine, &coarse, edge, 0.4);
            }
        }
    }

    fn compare_seam(fine: &Tile, coarse: &Tile, edge: Edge, tolerance_m: f64) {
        let width = SEGMENTS as usize + 1;
        let vertex = |j| match edge {
            Edge::Left => j * width,
            Edge::Right => j * width + width - 1,
            Edge::Bottom => j,
            Edge::Top => (width - 1) * width + j,
        };
        let position = |tile: &Tile, i| {
            tile.origin_m + glam::Vec3::from_array(tile.terrain.position[i]).as_dvec3()
        };
        let coarse_dirs: Vec<_> = directions(coarse.patch).collect();
        for (i, p) in directions(fine.patch).enumerate() {
            if !(0..width).step_by(2).any(|j| vertex(j) == i) {
                continue;
            }
            let j = coarse_dirs
                .iter()
                .position(|q| p.distance(*q) < 1e-14)
                .unwrap();
            assert!(position(fine, i).distance(position(coarse, j)) < tolerance_m);
            assert_eq!(fine.terrain.normal[i], coarse.terrain.normal[j]);
            assert_eq!(fine.bed_m[i], coarse.bed_m[j]);
        }
    }

    #[test]
    fn lake_uses_one_spill_limited_level_and_does_not_flood_an_unrelated_depression() {
        let mut world = Simulation::new(WorldSettings {
            frequency: 5,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        let lake = world.surface.cells()[0].center;
        let dry = world.surface.cells().last().unwrap().center;
        let members: Vec<_> = world
            .surface
            .cells()
            .iter()
            .enumerate()
            .filter(|(_, cell)| cell.center.dot(lake) > 0.91)
            .map(|(i, _)| i as u32)
            .collect();
        let mut bed = vec![180.0; world.bed_m.len()];
        for &i in &members {
            bed[i as usize] = 100.0;
        }
        *bed.last_mut().unwrap() = 60.0;
        world.bed_m = bed.into();
        for c in Arc::make_mut(&mut world.climate) {
            c.grounded_ice_m = 0.0;
            c.lake_depth_m = 0.0;
        }
        Arc::make_mut(&mut world.climate)[0].lake_depth_m = 50.0;
        test_lake_basin(&mut world, members, 120.0);
        let landscape = Landscape::with_parent(Arc::new(world), ParentSource::Physical);
        let sample = landscape.water_at(lake).unwrap();
        assert_eq!(sample.kind, WaterKind::Lake);
        assert_eq!(sample.basin, Some(BasinId(0)));
        assert_eq!(sample.level_m, 120.0);
        assert!((sample.depth_m - 20.0).abs() < 1e-9);
        assert!(landscape.water_at(dry).is_none());
        assert!(landscape.ecology_at(lake).is_none());
    }

    #[test]
    fn wet_valley_keeps_its_controls_and_shared_water_on_a_regional_mixed_lod_edge() {
        use terra_core::{simulation::Fidelity, time::PlanetTime};
        let mut simulation = Simulation::new(WorldSettings {
            seed: 31742,
            frequency: 35,
            ..Default::default()
        })
        .unwrap();
        simulation
            .advance_to(PlanetTime::at_year(45_000_000), Fidelity::Representative)
            .unwrap();
        let landscape = Landscape::new(Arc::new(simulation.snapshot()));
        let reach = landscape.macro_terrain().reach_from(22365).unwrap();
        assert_eq!(
            reach.id,
            ReachId {
                from: 22365,
                to: 22366
            }
        );
        let radius = PLANET_RADIUS_M + landscape.snapshot.sea_level_m;
        let mut last_level = f64::INFINITY;
        for i in 1..400 {
            let t = f64::from(i) / 400.0;
            let p = regional::channel_direction(&reach, t);
            let water = landscape.water_at(p).unwrap();
            assert_eq!(water.reach, Some(reach.id));
            assert_eq!(water.basin, Some(BasinId(22365)));
            assert!(water.level_m <= last_level);
            assert!(water.depth_m > 0.0 && water.depth_m < 4.0);
            last_level = water.level_m;
        }
        let upstream = TileKey::at(reach.direction_at(0.765), 9);
        let downstream = TileKey::at(reach.direction_at(0.770), 10);
        assert_ne!(upstream.parent(), downstream.parent().unwrap().parent());
        let fine_edge = Edge::ALL
            .into_iter()
            .find(|edge| downstream.neighbor(*edge).parent() == Some(upstream))
            .unwrap();
        let coarse = landscape.tile(Patch::unstitched(upstream));
        let fine = landscape.tile(Patch {
            coarser_edges: fine_edge.mask(),
            corner_levels: [upstream.level(); 4],
            ..Patch::unstitched(downstream)
        });
        let domain = upstream.parent().unwrap();
        let crossing = landscape
            .macro_terrain()
            .boundary_crossings(domain, 1e9)
            .into_iter()
            .find(|c| c.reach == reach.id && !c.entering)
            .unwrap();
        let p = crossing.direction;
        let water = landscape.water_at(p).unwrap();
        assert!((water.level_m - crossing.elevation_m).abs() < 1e-6);
        let hit = |tile: &Tile, metres: f64| {
            let q = (p + crossing.downstream * metres / radius).normalize();
            tile.hit(q * (radius + 1000.0), -q, 2000.0).unwrap()
        };
        let a = hit(&coarse, -0.1);
        let b = hit(&fine, 0.1);
        assert_eq!(a.water_kind, Some(WaterKind::River));
        assert_eq!(b.water_kind, a.water_kind);
        assert!((a.point.position_m.length() - b.point.position_m.length()).abs() < 0.003);
        let (start, end) = match fine_edge {
            Edge::Left => ((0, 0), (0, 1)),
            Edge::Right => ((1, 0), (1, 1)),
            Edge::Bottom => ((0, 0), (1, 0)),
            Edge::Top => ((0, 1), (1, 1)),
        };
        let seam = downstream
            .sample(1, start.0, start.1)
            .cross(downstream.sample(1, end.0, end.1))
            .normalize();
        let contour = |tile: &Tile| {
            tile.water
                .position
                .iter()
                .filter_map(|&local| {
                    let point = tile.origin_m + glam::Vec3::from_array(local).as_dvec3();
                    (seam.dot(point).abs() < 0.001
                        && point.distance(p * (radius + water.level_m)) < 75.0)
                        .then_some(point)
                })
                .collect::<Vec<_>>()
        };
        let a = contour(&coarse);
        let b = contour(&fine);
        assert!(a.len() > 3 && b.len() > 3);
        for (one, other) in [(&a, &b), (&b, &a)] {
            assert!(
                one.iter()
                    .all(|p| other.iter().any(|q| p.distance(*q) < 0.001))
            );
        }
        let oceanward = (2.0 * reach.end - reach.direction_at(0.999)).normalize();
        assert_eq!(
            landscape.water_at(oceanward).unwrap().kind,
            WaterKind::Ocean
        );
    }

    #[test]
    fn clipped_water_uses_the_same_coast_crossing_on_a_mixed_face_edge() {
        let mut world = Simulation::new(WorldSettings {
            frequency: 4,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        world.bed_m = world
            .surface
            .cells()
            .iter()
            .map(|cell| 2000.0 * cell.center.z + 250.0)
            .collect::<Vec<_>>()
            .into();
        for climate in Arc::make_mut(&mut world.climate) {
            climate.lake_depth_m = 0.0;
            climate.grounded_ice_m = 0.0;
        }
        let landscape = Landscape::with_parent(Arc::new(world), ParentSource::Physical);
        let root = TileKey::root(Face::East);
        let edge = Edge::Right;
        let fine = landscape.tile(Patch {
            key: root.children()[1],
            coarser_edges: edge.mask(),
            corner_levels: [0; 4],
        });
        let coarse = landscape.tile(Patch::unstitched(root.neighbor(edge)));
        compare_seam(&fine, &coarse, edge, 0.4);

        let plane_normal = DVec3::new(1.0, -1.0, 0.0).normalize();
        let positions = |tile: &Tile| {
            tile.water
                .position
                .iter()
                .enumerate()
                .filter_map(|(i, &point)| {
                    let point = tile.origin_m + glam::Vec3::from_array(point).as_dvec3();
                    (point.dot(plane_normal).abs() < 0.45 && point.z <= 0.0).then_some((
                        point,
                        tile.water_depth_m[i],
                        tile.water.normal[i],
                    ))
                })
                .collect::<Vec<_>>()
        };
        let a = positions(&fine);
        let b = positions(&coarse);
        assert!(a.iter().any(|&(_, d, _)| d == 0.0));
        assert!(a.iter().any(|&(_, d, _)| d > 200.0));
        for (this, other) in [(&a, &b), (&b, &a)] {
            for &(point, depth, normal) in this {
                assert!(
                    other.iter().any(|&(p, d, n)| {
                        point.distance(p) < 0.45 && depth == d && normal == n
                    })
                );
            }
        }
    }

    #[test]
    fn macro_transition_and_ground_queries_share_one_reference() {
        let world = Arc::new(
            Simulation::new(WorldSettings {
                seed: 60821,
                frequency: 8,
                ..Default::default()
            })
            .unwrap()
            .snapshot(),
        );
        let landscape = Landscape::new(world.clone());
        let near_edge = DVec3::new(1.0, 0.995, 0.258).normalize();
        let east_key = TileKey::at(near_edge, regional::LEVEL - 1);
        let edge = Edge::Right;
        let fine = landscape.tile(Patch {
            key: east_key.children()[1],
            coarser_edges: edge.mask(),
            corner_levels: [regional::LEVEL - 1; 4],
        });
        let coarse = landscape.tile(Patch::unstitched(east_key.neighbor(edge)));
        compare_seam(&fine, &coarse, edge, 0.003);
        let regional_key = TileKey::at(near_edge, regional::LEVEL);
        let regional_fine = landscape.tile(Patch {
            key: regional_key.children()[1],
            coarser_edges: edge.mask(),
            corner_levels: [regional::LEVEL; 4],
        });
        let regional_coarse = landscape.tile(Patch::unstitched(regional_key.neighbor(edge)));
        compare_seam(&regional_fine, &regional_coarse, edge, 0.003);

        let direction = world.marker.direction;
        let before = landscape.ground_at(direction);
        let patch = Patch::unstitched(TileKey::at(direction, crate::MAX_LEVEL));
        let local = landscape.tile(patch);
        let after = landscape.ground_at(direction);
        assert_eq!(before.position_m, after.position_m);
        assert_eq!(before.normal, after.normal);
        let origin = before.position_m + direction * 5.0;
        let hit = local.hit_surface(origin, -direction, 15.0, false).unwrap();
        assert!(hit.point.position_m.distance(before.position_m) < 0.10);
        assert!(hit.point.normal.dot(before.normal) > 0.98);
        let from_different_origin = local
            .hit_surface(origin + direction * 128.0, -direction, 150.0, false)
            .unwrap();
        assert!(
            from_different_origin
                .point
                .position_m
                .distance(hit.point.position_m)
                < 1e-7
        );
        assert!(landscape.geometric_error(patch.key).error_m < 0.10);
    }

    #[test]
    fn generating_regional_geometry_does_not_change_the_physical_trajectory() {
        use terra_core::{simulation::Fidelity, time::PlanetTime};
        let settings = WorldSettings {
            frequency: 2,
            ..Default::default()
        };
        let mut plain = Simulation::new(settings).unwrap();
        let mut with_terrain = Simulation::new(settings).unwrap();
        let snapshot = Arc::new(with_terrain.snapshot());
        let landscape = Landscape::new(Arc::clone(&snapshot));
        let direction = snapshot.marker.direction;
        let key = TileKey::at(direction, regional::LEVEL);
        let patch = Patch::unstitched(key);
        let fine = landscape.tile(patch);
        let other = Arc::new(with_terrain.snapshot());
        let reconstructed = Landscape::new(other).tile(patch);
        assert_eq!(fine.bed_m, reconstructed.bed_m);
        assert_eq!(fine.terrain.position, reconstructed.terrain.position);
        let target = PlanetTime::at_year(2_500_000);
        plain.advance_to(target, Fidelity::Representative).unwrap();
        with_terrain
            .advance_to(target, Fidelity::Representative)
            .unwrap();
        let plain = plain.snapshot();
        let compared = with_terrain.snapshot();
        assert_eq!(plain.bed_m.as_ref(), compared.bed_m.as_ref());
        assert_eq!(plain.carbon_ppm, compared.carbon_ppm);
    }
}
