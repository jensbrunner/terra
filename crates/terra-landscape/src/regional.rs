//! Nested regional erosion on top of the macro parent.
//!
//! A regional domain is one cube level-8 tile ([`LEVEL`], about 50 km across at
//! a face centre). Each domain is solved independently over three nested
//! regular grids (`SCALES` = 24, 48 and 96 intervals per edge) and agrees with
//! its neighbours through [`BoundaryCrossing`] values taken from the macro
//! network. The result refines the canonical bed; it is neither physical
//! simulation state nor a display-only effect.
//!
//! # Pipeline
//!
//! For each scale a domain:
//!
//! 1. samples the macro parent and its [`Conditioning`](crate::Conditioning);
//! 2. adds deterministic seed relief and protects the macro coast sign;
//! 3. routes water with a priority flood, including external reach inflow;
//! 4. incises channels, deposits sediment and stabilises the bed;
//! 5. carries the previous scale's residual and sediment into the next scale.
//!
//! Only the finest scale is published. [`Region::at`] evaluates that solution at
//! an arbitrary direction, adding the analytic corridor and seed terms that are
//! shared across domain borders.
//!
//! # Units and identities
//!
//! * [`RegionalSample::bed_m`], `routing_grade_m` and `sediment_m` are metres
//!   relative to the snapshot sea datum.
//! * Contributing area is square metres; widths, bank distance and incision are
//!   metres.
//! * `grade` and `routing_grade` name a *level*, not a slope: they are metres
//!   above the sea datum.
//! * [`ReachId`], [`BasinId`], [`Reach`], [`Outlet`] and [`BoundaryCrossing`]
//!   come from the macro network. This module consumes them and must not
//!   re-derive their identity or ordering; see `docs/04-landscape.md` §2.
//!
//! # Invariants
//!
//! * Reconstruction is derived: it reads the snapshot and macro parent but never
//!   writes back to `terra-core`. A test in `surface.rs` advances two identical
//!   simulations with and without regional geometry and compares the beds.
//! * Shared cube edges sample identically on both sides. The domain-local
//!   residual is faded to zero at the edge, while the analytic seed and corridor
//!   terms depend only on the direction.
//! * A rebuild after cache eviction is bit-identical, because no RNG state or
//!   iteration order escapes the solve.
//! * [`preserve_coast`] keeps the parent land/sea sign, so regional detail cannot
//!   invent a different continent.
//! * Channels are canonical estimates. They are not authoritative river volumes;
//!   `surface` decides whether water is actually visible.
//!
//! See `docs/04-landscape.md` §3.

use std::{
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, VecDeque},
    ops::Range,
    sync::{Arc, Mutex},
};

use glam::{DVec3, FloatExt};
use terra_core::{
    PLANET_RADIUS_M, mesh::Icosphere, simulation::WorldSnapshot, terrain::value_noise,
};

use crate::{
    BasinId, BoundaryCrossing, MacroSample, MacroTerrain, Outlet, OutletKind, Reach, ReachId,
    TileKey, fields::feather, macro_drainage::crossings,
};

/// Cube level of a regional domain.
///
/// One domain exists per level-8 tile: about 50 km across at a face centre and
/// finer near a face corner. Coarser sampling uses the macro parent directly;
/// finer sampling always reads this domain's 96-interval solution.
pub const LEVEL: u8 = 8;

/// Bin annual runoff into 100 mm steps, clamped to `0..=12`.
///
/// Only the bin, never the continuous value, participates in [`climate_key`].
/// That keeps cached regional morphology stable through small climate changes
/// while still rebuilding after a genuinely wetter or drier regime.
pub(crate) fn runoff_bin(annual_runoff_mm: f64) -> u8 {
    (annual_runoff_mm / 100.0).clamp(0.0, 12.0) as u8
}

/// Hash the binned runoff of every physical cell.
///
/// `Landscape::set_snapshot` compares this key to decide whether cached regional
/// morphology may survive a climate-only update. Fields that do not drive
/// regional erosion (temperature, wind, snow) are deliberately ignored.
pub(crate) fn climate_key(world: &WorldSnapshot) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut key = DefaultHasher::new();
    for c in world.climate.iter() {
        runoff_bin(c.annual_runoff_mm).hash(&mut key);
    }
    key.finish()
}
/// Nested grid intervals per domain edge: coarse routing, medium, then published.
const SCALES: [usize; 3] = [24, 48, 96];
/// Minimum contributing area for a represented macro reach, in square metres.
/// Ocean-ending reaches are kept regardless so every basin still has a mouth.
const MIN_REACH_AREA_M2: f64 = 2.5e10;
/// Maximum macro corridor half-width in metres.
const MAX_CORRIDOR_M: f64 = 2_800.0;
/// Solved domains retained in the LRU cache.
const CACHE_SIZE: usize = 72;

/// LRU cache of solved regional domains and their shared macro network.
///
/// The cache holds at most `CACHE_SIZE` domains keyed by [`TileKey`]. Eviction is
/// invisible: solving the same domain again from the same snapshot is
/// bit-identical (a test in this module rebuilds after eviction and compares).
#[derive(Default)]
pub struct Regions {
    network: Option<Arc<Network>>,
    cached: VecDeque<(TileKey, Arc<Region>)>,
}

impl Regions {
    /// Return the cached domain for `key`, solving and inserting it on a miss.
    ///
    /// The network is built once per `Regions` value and shared by all domains.
    /// After solving, the cache is checked again so a domain inserted by another
    /// thread wins and callers keep one `Arc` per key.
    pub fn get(
        cache: &Mutex<Self>,
        key: TileKey,
        parent: &MacroTerrain,
        world: &WorldSnapshot,
    ) -> Arc<Region> {
        let network = {
            let mut cache = cache.lock().unwrap();
            if let Some(region) = cache.touch(key) {
                return region;
            }
            Arc::clone(
                cache
                    .network
                    .get_or_insert_with(|| Arc::new(Network::new(parent, &world.surface))),
            )
        };
        let region = Arc::new(Region::new(key, parent, world, &network));
        let mut cache = cache.lock().unwrap();
        if let Some(existing) = cache.touch(key) {
            return existing;
        }
        if cache.cached.len() == CACHE_SIZE {
            cache.cached.pop_front();
        }
        cache.cached.push_back((key, Arc::clone(&region)));
        region
    }

    fn touch(&mut self, key: TileKey) -> Option<Arc<Region>> {
        // Adjacent samples usually hit the most recently used domain.
        if let Some((id, region)) = self.cached.back()
            && *id == key
        {
            return Some(Arc::clone(region));
        }
        if let Some(index) = self.cached.iter().rposition(|(id, _)| *id == key) {
            let entry = self.cached.remove(index).unwrap();
            let region = Arc::clone(&entry.1);
            self.cached.push_back(entry);
            return Some(region);
        }
        None
    }
}

/// Macro drainage restricted to reaches that materially shape a domain.
///
/// Reaches below `MIN_REACH_AREA_M2` are dropped unless they end at the sea, so
/// every basin still has a mouth. `upstream` stores a depth-first interval per
/// physical cell, letting external contributing area be attributed to and
/// subtracted from a reach's upstream subtree independent of iteration order.
struct Network {
    reaches: Vec<Reach>,
    outlets: Vec<Outlet>,
    /// Depth-first intervals make upstream membership and subtraction independent of page order.
    upstream: Vec<Range<usize>>,
}

impl Network {
    fn new(parent: &MacroTerrain, mesh: &Icosphere) -> Self {
        let mut donors = vec![Vec::new(); mesh.cells().len()];
        let mut roots = vec![true; mesh.cells().len()];
        let reaches: Vec<_> = parent.reaches().collect();
        for reach in &reaches {
            donors[reach.id.to as usize].push(reach.id.from as usize);
            roots[reach.id.from as usize] = false;
        }
        let mut upstream = vec![0..0; roots.len()];
        let mut cursor = 0;
        let mut stack = Vec::new();
        for (root, _) in roots.into_iter().enumerate().filter(|(_, root)| *root) {
            stack.push((root, false));
            while let Some((i, exit)) = stack.pop() {
                if exit {
                    upstream[i].end = cursor;
                } else {
                    upstream[i].start = cursor;
                    cursor += 1;
                    stack.push((i, true));
                    stack.extend(donors[i].iter().rev().map(|&j| (j, false)));
                }
            }
        }
        let reaches = reaches
            .into_iter()
            // An ocean-ending reach is kept even when small: it is the mouth the
            // domain needs to route water out instead of into a closed sink.
            .filter(|r| r.contributing_area_m2 >= MIN_REACH_AREA_M2 || r.end_elevation_m == 0.0)
            .collect();
        Self {
            reaches,
            outlets: parent.outlets().collect(),
            upstream,
        }
    }

    fn local_reaches(&self, key: TileKey) -> Vec<Reach> {
        let center = key.center();
        let radius = [(0, 0), (0, 1), (1, 0), (1, 1)]
            .map(|(x, y)| center.distance(key.sample(1, x, y)) * PLANET_RADIUS_M)
            .into_iter()
            .fold(0.0, f64::max)
            + MAX_CORRIDOR_M * 1.01;
        self.reaches
            .iter()
            .filter(|r| {
                r.legs()
                    .any(|(a, b, _, _)| distance_to_leg(center, a, b).0 <= radius)
            })
            .copied()
            .collect()
    }

    fn inflows(
        &self,
        crossings: &[BoundaryCrossing],
        mut represented: Vec<(usize, f64)>,
        mesh: &Icosphere,
    ) -> Vec<(DVec3, f64)> {
        // Aggregate the domain quadrature by physical cell, with a cap at that cell's area.
        represented.sort_unstable_by_key(|(cell, _)| *cell);
        let local: Vec<_> = represented
            .chunk_by(|a, b| a.0 == b.0)
            .map(|samples| {
                let i = samples[0].0;
                let area = samples.iter().map(|s| s.1).sum::<f64>();
                (self.upstream[i].start, area.min(mesh.cells()[i].area_m2))
            })
            .collect();
        self.partition_inflows(crossings, &local)
    }

    fn partition_inflows(
        &self,
        crossings: &[BoundaryCrossing],
        local: &[(usize, f64)],
    ) -> Vec<(DVec3, f64)> {
        let mut entering: Vec<_> = crossings
            .iter()
            .filter(|crossing| crossing.entering)
            .collect();
        // Smaller subtrees first. Along one reach the higher crossing is upstream.
        entering.sort_by(|a, b| {
            a.contributing_area_m2
                .total_cmp(&b.contributing_area_m2)
                .then_with(|| b.elevation_m.total_cmp(&a.elevation_m))
        });
        let mut assigned = Vec::<(usize, f64)>::new();
        entering
            .into_iter()
            .map(|crossing| {
                let range = &self.upstream[crossing.reach.from as usize];
                let sum = |areas: &[(usize, f64)]| {
                    areas
                        .iter()
                        .filter(|(index, _)| range.contains(index))
                        .map(|(_, area)| area)
                        .sum::<f64>()
                };
                let external =
                    (crossing.contributing_area_m2 - sum(local) - sum(&assigned)).max(0.0);
                assigned.push((range.start, external));
                (crossing.direction, external)
            })
            .collect()
    }
}

/// A regional estimate on the canonical macro reach.
///
/// A channel exists when the query falls inside a reach's 1.8-half-width support.
/// Its levels are canonical routing values in metres above the snapshot sea
/// datum, not solved free-surface hydraulics.
/// [`WaterSample`](crate::WaterSample) is the authority on whether liquid is
/// actually present.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionalChannel {
    /// Canonical macro reach this channel follows.
    pub reach: ReachId,
    /// Macro catchment that contains the reach.
    pub basin: BasinId,
    /// Routed hydraulic control (a level in metres above datum, not a slope).
    pub grade_m: f64,
    /// Contributing area at the reach source, in square metres.
    pub contributing_area_m2: f64,
    /// Bankfull half-width in metres, derived from contributing area.
    pub half_width_m: f64,
    /// True when the macro floor sits more than 5 m below `grade_m`: a store, not
    /// a channel. Renderers must still evaluate real water coverage separately.
    pub potential_storage: bool,
    /// Signed support in metres, positive inside this reach's bankfull corridor.
    pub bank_distance_m: f64,
    /// Water level in metres. An estuary approaches the sea datum while its
    /// routing potential stays intact.
    pub water_level_m: f64,
    /// Depth in metres of the marine notch carved at a low ocean mouth. Used to
    /// let the bed cross the datum without flipping the shoreline sign.
    pub(crate) marine_incision_m: f64,
}

/// Canonical regional estimate at one direction.
///
/// Produced by the regional solve and by `Landscape::regional_sample`. All heights
/// are metres relative to the snapshot sea datum; `sediment_m` is a derived
/// thickness, not core sediment mass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionalSample {
    /// Complete reconstructed bed (macro parent plus regional relief).
    pub bed_m: f64,
    /// Routing level used by water queries: the named reach grade inside a
    /// bankfull channel, otherwise the local flood-filled grade.
    pub routing_grade_m: f64,
    /// Contributing area in square metres; zero when no region applies.
    pub contributing_area_m2: f64,
    /// Deposited sediment thickness in metres.
    pub sediment_m: f64,
    /// Named channel when the point is inside a reach's bankfull support.
    pub channel: Option<RegionalChannel>,
}

/// One solved level-8 domain.
///
/// The vectors hold the finest-scale (96-interval) solution: `residual` is the
/// bed correction relative to the shared analytic seed, `fill` the flood depth
/// used as a local routing grade, `area` the contributing area and `sediment`
/// the deposited thickness. [`Region::at`] interpolates them bilinearly.
pub struct Region {
    pub(super) key: TileKey,
    seed: u32,
    reaches: Vec<Reach>,
    residual: Vec<f32>,
    fill: Vec<f32>,
    area: Vec<f32>,
    sediment: Vec<f32>,
}

impl Region {
    fn new(key: TileKey, parent: &MacroTerrain, world: &WorldSnapshot, network: &Network) -> Self {
        let reaches = network.local_reaches(key);
        let crossings = crossings(key, reaches.iter().copied());
        let outlets: Vec<_> = network
            .outlets
            .iter()
            .filter(|o| TileKey::at(o.direction, LEVEL) == key)
            .collect();
        let mut previous = Vec::new();
        let mut previous_intervals = 0;
        let mut region = Self {
            key,
            seed: world.settings.seed as u32,
            reaches,
            residual: Vec::new(),
            fill: Vec::new(),
            area: Vec::new(),
            sediment: Vec::new(),
        };
        for intervals in SCALES {
            // Each scale inherits the previous scale's residual and sediment by
            // bilinear interpolation, then re-routes at its own resolution.
            let grid = Grid::new(key, intervals, parent, world, &region.reaches);
            let (mut bed, mut sediment) = (Vec::new(), Vec::new());
            for i in 0..grid.base.len() {
                let (u, v) = grid.uv(i);
                let inherited = if previous_intervals == 0 {
                    (0.0, 0.0)
                } else {
                    previous_value(&previous, previous_intervals, u, v)
                };
                bed.push(grid.base[i] + inherited.0);
                sediment.push(inherited.1);
            }
            let inflow = network.inflows(&crossings, grid.represented.clone(), &world.surface);
            let mut inputs = grid.area.clone();
            for (direction, external) in inflow {
                // Snap slightly inward so an inflow feeds the interior instead of becoming
                // a second boundary sink at its own crossing.
                let (u, v) = coordinates(key, direction);
                let pad = 1.0 / intervals as f64;
                let i = grid.index(u.clamp(pad, 1.0 - pad), v.clamp(pad, 1.0 - pad));
                inputs[i] += external;
            }
            let mut controls = vec![None; bed.len()];
            // Unmapped tributaries can drain through an edge only where the shared bed
            // actually descends out of the domain. The backbone supplies explicit exits.
            for (i, control) in controls.iter_mut().enumerate() {
                if grid.base[i] <= 0.0 || grid.drains_outward(i, key, parent) {
                    *control = Some(grid.base[i]);
                }
            }
            for crossing in crossings.iter().filter(|c| !c.entering) {
                let (u, v) = coordinates(key, crossing.direction);
                controls[grid.index(u, v)] = Some(crossing.elevation_m);
            }
            for outlet in &outlets {
                let (u, v) = coordinates(key, outlet.direction);
                let i = grid.index(u, v);
                controls[i] = Some(match outlet.kind {
                    OutletKind::Ocean => 0.0,
                    OutletKind::Closed => grid.base[i],
                });
            }
            if controls.iter().all(Option::is_none) {
                // An unresolved depression can spill over its lowest boundary sample.
                let spill = (0..bed.len())
                    .filter(|&i| grid.edge(i))
                    .min_by(|&a, &b| bed[a].total_cmp(&bed[b]))
                    .unwrap();
                controls[spill] = Some(bed[spill]);
            }
            // Two passes are enough for the implicit scheme to converge at this
            // grid scale; more would cost time without changing the published bed.
            for _ in 0..2 {
                let route = Route::build(&grid, &bed, &controls, &inputs);
                erode(&grid, &route, &mut bed, &mut sediment);
                stabilize(&grid, &mut bed, &mut sediment);
                for (i, h) in bed.iter_mut().enumerate() {
                    // Domain edges are fixed controls. Elsewhere downcutting is
                    // limited by the local allowance and deposition to 40% of it.
                    let allowed = if grid.edge(i) { 0.0 } else { grid.limit[i] };
                    *h = h.clamp(grid.base[i] - allowed, grid.base[i] + 0.40 * allowed);
                    sediment[i] = sediment[i].min((*h - grid.base[i] + allowed).max(0.0));
                }
            }
            if intervals == SCALES[SCALES.len() - 1] {
                let residual: Vec<_> = bed.iter().zip(&grid.base).map(|(h, b)| h - b).collect();
                // Retarget broad net lowering before publishing. A shared analytic seed
                // supplies relief across borders, so only the smaller correction needs a collar.
                // The box mean spans ±7 cells: it removes basin-wide lowering while
                // leaving valley-scale incision intact.
                let mut integral = vec![0.0; (intervals + 2).pow(2)];
                let stride = intervals + 2;
                for (i, value) in residual.iter().enumerate() {
                    let j = (i / (intervals + 1) + 1) * stride + i % (intervals + 1) + 1;
                    integral[j] =
                        value + integral[j - 1] + integral[j - stride] - integral[j - stride - 1];
                }
                region.residual = residual
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let (x, y) = (i % (intervals + 1), i / (intervals + 1));
                        let (a, b) = (x.saturating_sub(7), y.saturating_sub(7));
                        let (c, d) = ((x + 8).min(intervals + 1), (y + 8).min(intervals + 1));
                        let mean = (integral[d * stride + c] + integral[b * stride + a]
                            - integral[b * stride + c]
                            - integral[d * stride + a])
                            / ((c - a) * (d - b)) as f64;
                        let (u, v) = grid.uv(i);
                        let limit = grid.limit[i] * 0.48;
                        ((r - 0.80 * mean).clamp(-limit, limit) * edge_weight(u, v)) as f32
                    })
                    .collect();
                let published: Vec<_> = grid
                    .base
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        preserve_coast(
                            *b + f64::from(region.residual[i]) * grid.protection[i],
                            grid.parent_bed[i],
                        )
                    })
                    .collect();
                let route = Route::build(&grid, &published, &controls, &inputs);
                region.fill = route
                    .filled
                    .iter()
                    .zip(&published)
                    .map(|(f, h)| (f - h).max(0.0) as f32)
                    .collect();
                region.area = route.area.into_iter().map(|a| a as f32).collect();
                region.sediment = sediment.into_iter().map(|s| s as f32).collect();
            } else {
                previous = bed
                    .iter()
                    .zip(&grid.base)
                    .zip(sediment)
                    .map(|((h, b), s)| (h - b, s))
                    .collect();
                previous_intervals = intervals;
            }
        }
        region
    }

    /// Conservative proximity test for feature sampling on an edge of this domain.
    ///
    /// The support is twice the bankfull half-width plus the caller's margin.
    /// Returning `true` only enables extra sampling; it never claims water.
    pub(crate) fn near_channel(&self, p: DVec3, margin_m: f64) -> bool {
        self.reaches.iter().any(|r| {
            let support = 2.0 * channel_half_width(r) + margin_m;
            r.legs()
                .any(|(a, b, _, _)| distance_to_leg(p, a, b).0 < support)
        })
    }

    /// Canonical regional sample at a unit direction.
    ///
    /// `site` must be the macro parent sample for the same direction and
    /// snapshot; it supplies the parent bed and conditioning used by the
    /// corridor and seed terms. The result includes the domain-local residual
    /// (faded to zero at shared edges), the nearest bankfull channel and the
    /// sediment thickness. It is the canonical value the mesh and the water
    /// query consume, not a display approximation.
    pub fn at(&self, p: DVec3, site: MacroSample) -> RegionalSample {
        self.at_spacing(p, site, 0.0)
    }

    /// Filter only the analytic ground-scale landforms for a draw grid. The
    /// routed surface and the regional erosion solution are shared at every tier.
    pub(super) fn at_spacing(&self, p: DVec3, site: MacroSample, spacing_m: f64) -> RegionalSample {
        let (u, v) = coordinates(self.key, p);
        let intervals = SCALES[SCALES.len() - 1];
        let interpolate = |values: &[f32]| bilinear(intervals, u, v, |i| f64::from(values[i]));
        let (corridor_bed, protection, channel) = corridor(&self.reaches, p, site.bed_m);
        // Seed relief is analytic in the direction and is faded by `protection` inside
        // the macro valley; both sides of a domain edge therefore evaluate it identically.
        let shared_bed = corridor_bed + protection * seed_relief(p, site, self.seed, intervals);
        let edge = edge_weight(u, v);
        let graded_bed = shared_bed + interpolate(&self.residual) * protection;
        let coast = feather(graded_bed / 20.0);
        let ground = if coast > 0.0 && protection > 0.0 {
            ground_relief(p, site, self.seed, spacing_m) * coast * protection
        } else {
            0.0
        };
        let raw_bed = graded_bed + ground;
        let marine_incision = channel.map_or(0.0, |c| c.marine_incision_m);
        // At a low ocean mouth the notch may take the land bed below the datum without
        // flipping the shoreline sign; elsewhere `preserve_coast` keeps the parent sign.
        let bed_m = if marine_incision > 0.0 && site.bed_m >= 0.0 {
            raw_bed.max(-marine_incision)
        } else {
            let bed = preserve_coast(raw_bed, site.bed_m);
            let outside_bank = channel.map_or(1.0, |reach| {
                feather(-reach.bank_distance_m / (0.65 * reach.half_width_m))
            });
            bed + outside_bank * shore_berms(p, site, bed, self.seed, spacing_m)
        };
        // Outside a named channel the local routing grade is the flood surface: bed plus
        // the filled depth. Both it and the residual fade out at the domain edge.
        let local_grade = bed_m + edge * interpolate(&self.fill);
        RegionalSample {
            bed_m,
            routing_grade_m: channel.map_or(local_grade, |c| c.grade_m),
            contributing_area_m2: channel.map_or_else(
                || edge * interpolate(&self.area),
                |c| c.contributing_area_m2,
            ),
            sediment_m: edge * protection * interpolate(&self.sediment),
            channel,
        }
    }
}

fn coordinates(key: TileKey, p: DVec3) -> (f64, f64) {
    // Use this face's frame even when the dominant-axis tie is owned by a different face.
    let a = key.sample(1, 0, 0);
    let normal = TileKey::root(key.face()).center();
    let project = |q: DVec3| q / q.dot(normal);
    let origin = project(a);
    let along = project(key.sample(1, 1, 0)) - origin;
    let across = project(key.sample(1, 0, 1)) - origin;
    let offset = project(p) - origin;
    (
        snap_coordinate(offset.dot(along) / along.length_squared()),
        snap_coordinate(offset.dot(across) / across.length_squared()),
    )
}

/// Snap near-boundary coordinates to exact 0 or 1.
///
/// Floating-point projection can leave an edge sample at `1 - 1e-16`; snapping
/// makes the edge test and the grid index exact, which keeps shared-edge samples
/// identical across domains and prevents a spurious half-cell offset.
fn snap_coordinate(value: f64) -> f64 {
    if value < 1e-10 {
        0.0
    } else if value > 1.0 - 1e-10 {
        1.0
    } else {
        value
    }
}

/// Fade domain-local contributions to zero over the outer tenth of the domain.
///
/// [`corridor`] and [`seed_relief`] are analytic in the direction, so they agree
/// on a shared edge. The solved residual, fill, area and sediment are not: they
/// are only meaningful inside this domain. Fading them at the edge makes both
/// neighbours return the same sample without blending two solves.
fn edge_weight(u: f64, v: f64) -> f64 {
    feather(u.min(v).min(1.0 - u).min(1.0 - v) * 10.0)
}

/// Keep the parent land/sea sign with a 1 cm buffer.
///
/// Regional relief is already bounded by the local allowance, but a seed bump or
/// an incised channel can still cross the datum. Land is kept at least 1 cm above
/// the datum and sea at least 1 cm below, so derived terrain can move the exact
/// coast by metres but cannot detach from the physical one.
fn preserve_coast(bed: f64, parent: f64) -> f64 {
    if parent >= 0.0 {
        bed.max(parent.min(0.01))
    } else {
        bed.min(parent.max(-0.01))
    }
}

/// Seed-relief amplitude factor in `0..=1`, from ruggedness, plateau and foreland.
fn relief_factor(site: MacroSample) -> f64 {
    let c = site.conditioning;
    (0.2 + 0.8 * c.ruggedness) * (1.0 - 0.65 * c.plateau)
}

/// Deterministic sub-macro relief in metres.
///
/// Three noise octaves at roughly 9.2, 4.6 and 2.3 km carry the amplitude. This term is
/// analytic in the direction and seed only, so it is identical in neighbouring
/// domains; it fades out at the coast (`site.bed_m / 170`). It is shared relief,
/// not a solved residual, and no RNG draw order is involved.
fn seed_relief(p: DVec3, site: MacroSample, seed: u32, intervals: usize) -> f64 {
    let coast = feather(site.bed_m / 170.0);
    if coast == 0.0 {
        return 0.0;
    }
    let c = site.conditioning;
    let upland = feather((site.physical_bed_m - 240.0) / 850.0);
    let alpine = feather((site.physical_bed_m - 810.0) / 510.0);
    let amplitude = (28.0 + 188.0 * relief_factor(site) + 96.0 * upland + 32.0 * c.deformation)
        * (1.0 - 0.74 * c.foreland);
    let mut detail = 0.0;
    for (scale, n) in SCALES
        .into_iter()
        .enumerate()
        .take_while(|(_, n)| *n <= intervals)
    {
        let frequency = 690.0 * f64::from(1 << scale);
        let weight = [1.0, 0.58, 0.33][scale];
        let noise = value_noise(p * frequency, seed.wrapping_add(n as u32));
        // Rounded crests at high elevations keep steep headwalls and softer
        // hollows. The same analytic signal crosses all domain boundaries.
        let crest = 1.0 - (noise * noise + 0.0036).sqrt();
        let ridge = 2.6 * (crest.powi(3) - 0.37);
        detail += weight * (noise + 0.85 * upland * (ridge - noise)) * amplitude;
        // Alpine headwalls are concentrated on connected crests. Excavate
        // shallower hollows between them while leaving foothills rounded.
        let headwall = ((crest - 0.38).max(0.0) / 0.56).powi(2);
        detail += weight * alpine * (740.0 * headwall - 220.0);
    }
    detail * coast
}

/// Ground-scale relief between the regional grid and the surface material.
fn ground_relief(p: DVec3, site: MacroSample, seed: u32, spacing_m: f64) -> f64 {
    // Suppress detail well before the Nyquist limit. Both sides of a stitched
    // edge receive the same nominal spacing and sample the same point.
    let resolved = |wavelength| 1.0 - feather((spacing_m / wavelength - 0.21) / 0.20);
    let broad = resolved(310.0);
    if broad == 0.0 {
        return 0.0;
    }

    let metres = p * PLANET_RADIUS_M;
    let noise =
        |q: DVec3, wavelength: f64, salt| value_noise(q / wavelength, seed.wrapping_add(salt));
    let c = site.conditioning;
    let style = 0.70 + 0.37 * c.ruggedness + 0.24 * (1.0 - c.foreland);
    let rises = broad * 12.0 * noise(metres, 310.0, 1949);
    let slopes = resolved(114.0);
    if slopes == 0.0 {
        return style * rises;
    }

    // Bend small hollows and ledges around the broader rises. Their signal is
    // planet-fixed and does not stop at domain or cube-face boundaries.
    let warp = DVec3::new(
        noise(metres, 164.0, 951),
        noise(metres, 155.0, 823),
        noise(metres, 173.0, 9511),
    );
    let landform = |wavelength: f64, salt, height: f64| {
        let weight = resolved(wavelength);
        if weight == 0.0 {
            return 0.0;
        }
        height * weight * noise(metres + 27.0 * warp, wavelength, salt)
    };
    let n = noise(metres + 30.0 * warp, 114.0, 2789);
    let hollow = 1.0 - (n * n + 0.018).sqrt();
    let shelves = slopes * (6.0 * n - 4.5 * (hollow.powi(5) - 0.28));
    style
        * (rises
            + shelves
            + landform(32.0, 1137, 4.55)
            + landform(11.5, 3379, 1.18)
            + landform(5.0, 311, 0.34))
}

/// Low berms on dry coastal flats. The sign-preserving floor can otherwise
/// leave broad tidal benches with exactly one centimetre of elevation.
fn shore_berms(p: DVec3, site: MacroSample, bed: f64, seed: u32, spacing_m: f64) -> f64 {
    let near_shore = feather(site.bed_m / 0.065) * (1.0 - feather(bed / 5.0));
    let coverage = near_shore * (1.0 - feather((spacing_m - 1.6) / 3.7));
    if coverage <= 0.0 {
        return 0.0;
    }
    let q = p * PLANET_RADIUS_M;
    let bar = 0.5 + 0.5 * value_noise(q / 17.0, seed.wrapping_add(14173));
    let ridge = 0.5 + 0.5 * value_noise(q / 6.7, seed.wrapping_add(3519));
    coverage * (0.64 * bar.powi(3) + 0.24 * ridge.powi(3))
}

/// Approximate great-circle distance in metres from `p` to the chord `a..b`.
///
/// Also returns the clamped parameter `t` along that chord. This is a planar
/// projection of a spherical point onto a straight leg; it is accurate at the
/// reach scales used here (tens of kilometres) and deliberately cheap.
fn distance_to_leg(p: DVec3, a: DVec3, b: DVec3) -> (f64, f64) {
    let normal = a.cross(b);
    let left = a.cross(p).dot(normal);
    let right = p.cross(b).dot(normal);
    let t = if left + right > 0.0 {
        (left / (left + right)).clamp(0.0, 1.0)
    } else if p.dot(a) >= p.dot(b) {
        0.0
    } else {
        1.0
    };
    (p.distance(a.lerp(b, t).normalize()) * PLANET_RADIUS_M, t)
}

/// Bankfull half-width in metres, a `0.30` power of contributing area.
///
/// Clamped to `25..=210 m`: narrow enough to stay inside the macro valley and
/// wide enough to survive the coarse regional grid. It is a canonical channel
/// width, not a surveyed bank.
fn channel_half_width(reach: &Reach) -> f64 {
    let size = (reach.contributing_area_m2 / MIN_REACH_AREA_M2).powf(0.30);
    (32.0 * size).clamp(25.0, 210.0)
}

/// Preserve the macro path at reach controls and regional crossings.
///
/// The narrow inner channel may wander within the existing broader valley, but
/// its ends fade back onto the macro leg: a `420 m` fade at each end and near a
/// cube corner, a wavelength of `85 × half-width` clamped to `2.3..=8.5 km`, and
/// a phase derived from the upstream cell ID. `t` uses the same parameter as
/// [`Reach::direction_at`]. This is the canonical inner path, in unit
/// directions; the returned value is normalized.
pub fn channel_direction(reach: &Reach, t: f64) -> DVec3 {
    let p = reach.direction_at(t);
    let (a, b, lo, hi) = reach
        .legs()
        .find(|leg| t <= leg.3)
        .expect("reach parameter in [0, 1]");
    let length_m = a.distance(b) * PLANET_RADIUS_M;
    let along = (t - lo) / (hi - lo) * length_m;
    let key = TileKey::at(p, LEVEL);
    let (u, v) = coordinates(key, p);
    // The shortest metre scale of the cube parameterization occurs at a corner.
    let edge_m = u.min(v).min(1.0 - u).min(1.0 - v) * 18_000.0;
    let fade = feather(along.min(length_m - along).min(edge_m) / 420.0);
    let width = channel_half_width(reach);
    let wavelength = (85.0 * width).clamp(2300.0, 8500.0);
    let phase = f64::from(reach.id.from % 23) * 0.37;
    let offset = 0.85 * width * fade * (std::f64::consts::TAU * along / wavelength + phase).sin();
    (p + a.cross(b).normalize_or_zero() * (offset / PLANET_RADIUS_M)).normalize()
}

/// Cut the macro corridor for every local reach at `p`.
///
/// Returns the bed after corridor incision, a protection factor in `0..=1` for
/// regional relief (zero inside the inner valley, one outside), and the closest
/// bankfull channel, if any. The macro reach is the routing datum: regional
/// erosion may deepen the channel and let the thin inner line wander inside the
/// valley, but it must not abandon the macro path or its crossing elevations.
///
/// `parent_bed` is the macro bed in metres above sea datum. All widths and
/// distances are metres; `grade` values are levels, not slopes.
fn corridor(reaches: &[Reach], p: DVec3, parent_bed: f64) -> (f64, f64, Option<RegionalChannel>) {
    let mut cut: f64 = 0.0;
    let mut marine_incision: f64 = 0.0;
    let mut protection: f64 = 1.0;
    let mut closest = f64::INFINITY;
    let mut channel = None;
    for r in reaches {
        let (macro_distance, t) = r
            .legs()
            .map(|(a, b, lo, hi)| {
                let (distance, t) = distance_to_leg(p, a, b);
                (distance, lo.lerp(hi, t))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        let size = (r.contributing_area_m2 / MIN_REACH_AREA_M2).powf(0.30);
        let width = channel_half_width(r);
        let valley = (820.0 * size).min(MAX_CORRIDOR_M);
        if macro_distance >= valley + width {
            continue;
        }
        // Inside a few channel widths, follow the wandered inner line so the
        // notch and banks track it. Farther out, use the straight macro leg so
        // the valley stays broad and reaches cannot cross each other.
        let distance = if macro_distance < 4.0 * width {
            p.distance(channel_direction(r, t)) * PLANET_RADIUS_M
        } else {
            macro_distance
        };
        let grade = r.elevation_at(t);
        let coast = feather(grade / 24.0);
        let mouth = r.end_elevation_m == 0.0;
        // An estuary approaches the sea datum (tidal grade) while its routing
        // potential stays intact, so it need not be re-routed through the sea.
        let tidal_grade = if mouth {
            grade * feather(grade / 3.0)
        } else {
            grade
        };
        // Carve a shallow notch at a low mouth so the bed can pass through the
        // datum and ocean water can occupy the estuary. It is bounded by the
        // routing grade and fades with distance from the channel line.
        let notch = if mouth {
            0.85 * feather(1.0 - grade / 3.0) * feather(1.0 - distance / width)
        } else {
            0.0
        };
        marine_incision = marine_incision.max(notch);
        // Near a mouth, keep some bank incision even at grade zero; otherwise the
        // final reach would flatten into the sea before the coastline.
        let coast = if mouth && grade < 24.0 {
            coast.max(0.60 * (1.0 - feather(grade / 24.0)))
        } else {
            coast
        };
        let depth = (0.9 + 0.48 * size).min(4.0) * coast + grade - tidal_grade;
        let grade_gap = parent_bed - grade;
        // Shallow grades across a high sampled sill need a wider cut. In a depression,
        // leave the physical storage floor and carry the same downhill control through it.
        let broad = feather(1.0 - macro_distance / valley);
        let inner = feather(1.0 - distance / (width * 2.2));
        cut = cut.max(grade_gap.max(0.0) * (broad + (1.0 - broad) * inner) + depth * inner);
        // Regional relief is fully suppressed at the channel and restored outside
        // 65% of the valley radius, protecting the macro path from being re-cut.
        protection = protection.min(feather(distance / (0.65 * valley)));
        if distance <= width * 1.8
            && (distance < closest - 1e-6
                || (distance <= closest + 1e-6
                    && channel.is_none_or(|c: RegionalChannel| {
                        c.contributing_area_m2 < r.contributing_area_m2
                    })))
        {
            // Ties at equal distance go to the larger contributing area, so a
            // trunk wins over a tributary meeting at the same point.
            closest = distance;
            channel = Some(RegionalChannel {
                reach: r.id,
                basin: r.basin,
                grade_m: grade,
                contributing_area_m2: r.contributing_area_m2,
                half_width_m: width,
                // More than 5 m of parent floor below grade means the flood
                // surface is ponded: report storage instead of an incised channel.
                potential_storage: grade_gap < -5.0,
                bank_distance_m: width - distance,
                water_level_m: tidal_grade,
                marine_incision_m: notch,
            });
        }
    }
    // Never remove more than the parent sea floor plus the marine notch. This
    // keeps a cut from tunnelling far below the datum on what is still land.
    (
        parent_bed - cut.min(parent_bed.max(0.0) + marine_incision),
        protection,
        channel,
    )
}

fn bilinear<F: Fn(usize) -> f64>(intervals: usize, u: f64, v: f64, value: F) -> f64 {
    let x = u * intervals as f64;
    let y = v * intervals as f64;
    let ix = (x as usize).min(intervals - 1);
    let iy = (y as usize).min(intervals - 1);
    let stride = intervals + 1;
    let i = ix + stride * iy;
    let tx = x - ix as f64;
    value(i).lerp(value(i + 1), tx).lerp(
        value(i + stride).lerp(value(i + stride + 1), tx),
        y - iy as f64,
    )
}

fn previous_value(values: &[(f64, f64)], intervals: usize, u: f64, v: f64) -> (f64, f64) {
    (
        bilinear(intervals, u, v, |i| values[i].0),
        bilinear(intervals, u, v, |i| values[i].1),
    )
}

/// One-domain regular grid and its immutable per-vertex inputs.
///
/// Directions use the domain face frame even when the dominant-axis tie points to
/// another face, so neighbouring solves evaluate a shared direction identically.
/// `area` is land-only input area; `control_area` is the full quadrature weight
/// used for the sediment budget; `limit` is the metres of allowed erosion and
/// `strength` the dimensionless erosive efficiency; `protection` suppresses
/// regional relief near macro reaches; `parent_bed` retains the macro sign.
struct Grid {
    intervals: usize,
    directions: Vec<DVec3>,
    base: Vec<f64>,
    area: Vec<f64>,
    control_area: Vec<f64>,
    strength: Vec<f64>,
    limit: Vec<f64>,
    represented: Vec<(usize, f64)>,
    protection: Vec<f64>,
    parent_bed: Vec<f64>,
}

impl Grid {
    fn new(
        key: TileKey,
        intervals: usize,
        parent: &MacroTerrain,
        world: &WorldSnapshot,
        reaches: &[Reach],
    ) -> Self {
        let seed = world.settings.seed as u32;
        let stride = intervals + 1;
        let normal = TileKey::root(key.face()).center();
        let step = 2.0 * PLANET_RADIUS_M / (f64::from(1 << LEVEL) * intervals as f64);
        let mut grid = Self {
            intervals,
            directions: Vec::with_capacity(stride * stride),
            base: Vec::with_capacity(stride * stride),
            area: Vec::with_capacity(stride * stride),
            control_area: Vec::with_capacity(stride * stride),
            strength: Vec::with_capacity(stride * stride),
            limit: Vec::with_capacity(stride * stride),
            represented: Vec::new(),
            protection: Vec::with_capacity(stride * stride),
            parent_bed: Vec::with_capacity(stride * stride),
        };
        for i in 0..stride * stride {
            let p = key.sample(intervals as u32, (i % stride) as u32, (i / stride) as u32);
            let site = parent.sample(p, step);
            let (bed, protection, _) = corridor(reaches, p, site.bed_m);
            let c = site.conditioning;
            let coast = feather(site.bed_m / 170.0);
            let latitude = p.z.abs();
            let cold = feather((latitude * 24.0 + site.bed_m.max(0.0) * 0.006 - 22.0) / 15.0);
            let mut runoff = 0.0;
            let cell = world
                .surface
                .visit_interpolation(p, |i, weight| {
                    if world.bed_m[i] >= 0.0 {
                        runoff += weight * f64::from(runoff_bin(world.climate[i].annual_runoff_mm));
                    }
                })
                .unwrap();
            let wetness = (0.24 + 0.76 * feather(runoff / 6.0)) * (1.0 - 0.90 * cold);
            let relief = relief_factor(site);
            let bed = preserve_coast(
                bed + protection * seed_relief(p, site, seed, intervals),
                site.bed_m,
            );
            // Spherical quad weight: the `dot(normal)^3` Jacobian plus half weights
            // on domain edges, so summed land area matches the physical cell area.
            let edge_x = i % stride == 0 || i % stride == intervals;
            let edge_y = i / stride == 0 || i / stride == intervals;
            let area = step.powi(2)
                * p.dot(normal).powi(3)
                * if edge_x { 0.5 } else { 1.0 }
                * if edge_y { 0.5 } else { 1.0 };
            // Runoff only accumulates over land. `control_area` still includes sea
            // so the sediment budget is not inflated at the coast.
            let land = if bed > 0.0 { area } else { 0.0 };
            if land > 0.0 {
                grid.represented.push((cell, land));
            }
            grid.directions.push(p);
            grid.base.push(bed);
            grid.protection.push(protection);
            grid.parent_bed.push(site.bed_m);
            grid.area.push(land);
            grid.control_area.push(area);
            grid.strength
                .push(wetness * (0.3 + c.erodibility) * protection * coast);
            grid.limit
                .push((32.0 + 300.0 * relief + 95.0 * c.deformation) * coast * protection);
        }
        grid
    }

    fn uv(&self, i: usize) -> (f64, f64) {
        let n = self.intervals;
        (
            (i % (n + 1)) as f64 / n as f64,
            (i / (n + 1)) as f64 / n as f64,
        )
    }

    fn index(&self, u: f64, v: f64) -> usize {
        let n = self.intervals as f64;
        (u * n).round() as usize + (v * n).round() as usize * (self.intervals + 1)
    }

    fn edge(&self, i: usize) -> bool {
        let (u, v) = self.uv(i);
        u == 0.0 || v == 0.0 || u == 1.0 || v == 1.0
    }

    /// Whether a boundary sample has a lower macro neighbour outside the domain.
    ///
    /// Only such edge samples may act as implicit drainage exits. A rising edge
    /// must not leak water, so this guards the routing controls rather than
    /// testing the regional bed.
    fn drains_outward(&self, i: usize, key: TileKey, parent: &MacroTerrain) -> bool {
        if !self.edge(i) {
            return false;
        }
        let n = self.intervals as i64;
        let (x, y) = (i as i64 % (n + 1), i as i64 / (n + 1));
        let outward = |v| match v {
            0 => -1,
            v if v == n => n + 1,
            v => v,
        };
        let p = key.sample_halo(self.intervals as u32, outward(x), outward(y));
        parent.sample(p, 0.0).bed_m < parent.sample(self.directions[i], 0.0).bed_m - 0.01
    }

    fn distance(&self, a: usize, b: usize) -> f64 {
        self.directions[a].distance(self.directions[b]) * PLANET_RADIUS_M
    }

    fn neighbors(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let n = self.intervals;
        let stride = n + 1;
        let (x, y) = (i % stride, i / stride);
        (y.saturating_sub(1)..=(y + 1).min(n)).flat_map(move |j| {
            (x.saturating_sub(1)..=(x + 1).min(n)).filter_map(move |k| {
                let next = j * stride + k;
                (next != i).then_some(next)
            })
        })
    }
}

/// Priority-flood routing over one domain grid.
///
/// Flood controls (sea, crossings, outlets) are the roots. `filled` is the
/// resulting flood surface, `receiver` follows strictly decreasing potential so
/// the graph is acyclic, and `order` lists vertices downstream-first. `area`
/// accumulates contributing area from the supplied `inputs`; it is the routed
/// quantity the erosion and water queries read, in square metres.
struct Route {
    receiver: Vec<Option<usize>>,
    /// Downstream first. Receivers have strictly lower routing potential.
    order: Vec<usize>,
    area: Vec<f64>,
    filled: Vec<f64>,
}

#[derive(Clone, Copy, Debug)]
struct Flood {
    height: f64,
    vertex: usize,
}

impl Ord for Flood {
    fn cmp(&self, other: &Self) -> Ordering {
        self.height
            .total_cmp(&other.height)
            .then(self.vertex.cmp(&other.vertex))
    }
}
impl Eq for Flood {}
impl PartialOrd for Flood {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Flood {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Route {
    /// Flood from every control and then refine receivers by steepest descent.
    ///
    /// The flood guarantees a drainage path out of every depression. The reverse
    /// pass then replaces each provisional receiver with the steepest lower
    /// neighbour so the final route follows the local grade rather than the
    /// flood discovery order. Area is accumulated in the same reverse pass.
    fn build(grid: &Grid, bed: &[f64], controls: &[Option<f64>], inputs: &[f64]) -> Self {
        let mut receiver = vec![None; bed.len()];
        let mut filled = vec![f64::INFINITY; bed.len()];
        let mut queue = BinaryHeap::new();
        let mut order = Vec::with_capacity(bed.len());
        for (i, control) in controls.iter().enumerate() {
            if let Some(height) = *control {
                filled[i] = height;
                queue.push(Reverse(Flood { height, vertex: i }));
            }
        }
        while let Some(Reverse(Flood { height, vertex })) = queue.pop() {
            order.push(vertex);
            for j in grid.neighbors(vertex) {
                if filled[j].is_infinite() {
                    receiver[j] = Some(vertex);
                    filled[j] = bed[j].max(height + 0.001);
                    queue.push(Reverse(Flood {
                        height: filled[j],
                        vertex: j,
                    }));
                }
            }
        }
        let mut area = inputs.to_vec();
        for &i in order.iter().rev() {
            if receiver[i].is_some() {
                let grade = |j| (filled[i] - filled[j]) / grid.distance(i, j);
                receiver[i] = grid
                    .neighbors(i)
                    .filter(|&j| filled[j] < filled[i])
                    .max_by(|&a, &b| grade(a).total_cmp(&grade(b)).then_with(|| b.cmp(&a)));
                area[receiver[i].unwrap()] += area[i];
            }
        }
        Self {
            receiver,
            order,
            area,
            filled,
        }
    }
}

/// Incise channels and deposit the eroded load downstream.
///
/// The first pass is an implicit downstream-first stream-power solve with zero
/// synthetic uplift, capped by a fraction of the local allowance. The second
/// pass carries the load downstream and deposits where transport capacity falls.
/// `sediment` is a derived thickness in metres, never core sediment mass.
fn erode(grid: &Grid, route: &Route, bed: &mut [f64], sediment: &mut [f64]) {
    let mut load = vec![0.0; bed.len()];
    for &i in &route.order {
        let Some(j) = route.receiver[i] else { continue };
        let distance = grid.distance(i, j);
        let area = (route.area[i] / 3.0e6).powf(0.44);
        let alpha = (190.0 * grid.strength[i] * area / distance).min(6.0);
        // n = 1 downstream-first implicit stream power with zero synthetic uplift.
        // The filled receiver is a spill control. It cannot incise the stored floor.
        let downstream = if route.filled[j] - bed[j] > 2.0 {
            route.filled[j]
        } else {
            bed[j]
        };
        let removal = implicit_drop(bed[i], downstream.max(0.0), alpha).min(grid.limit[i] * 0.28);
        bed[i] -= removal;
        sediment[i] = (sediment[i] - removal).max(0.0);
        load[i] += removal * grid.control_area[i];
    }
    for &i in route.order.iter().rev() {
        let Some(j) = route.receiver[i] else {
            // The virtual sediment load reaching a domain boundary, ocean or terminal
            // leaves the reconstruction budget rather than forcing a rim deposit.
            continue;
        };
        let slope = ((bed[i] - bed[j]) / grid.distance(i, j)).max(0.0);
        let capacity = 95.0 * slope * (route.area[i] / 3.0e6).sqrt() * grid.control_area[i];
        let deposit =
            ((load[i] - capacity).max(0.0) / grid.control_area[i]).min(0.08 * grid.limit[i]);
        bed[i] += deposit;
        sediment[i] += deposit;
        load[j] += load[i] - deposit * grid.control_area[i];
    }
}

/// One implicit stream-power step: the fraction `alpha / (1 + alpha)` of the drop.
///
/// Using the implicit form keeps the updated bed stable when `alpha` is large;
/// it never lowers the bed below its receiver.
fn implicit_drop(original: f64, receiver: f64, alpha: f64) -> f64 {
    (original - receiver).max(0.0) * alpha / (1.0 + alpha)
}

/// Move material off faces steeper than a 0.55 grade.
///
/// A fixed 16% of the excess above that grade is moved to the highest eligible
/// neighbour per pass, bounded by both allowances. Edges are excluded, so
/// stabilisation cannot export erosion budget or disturb shared-boundary samples.
fn stabilize(grid: &Grid, bed: &mut [f64], sediment: &mut [f64]) {
    let mut volume = vec![0.0; bed.len()];
    for i in 0..bed.len() {
        if grid.edge(i) || grid.limit[i] == 0.0 {
            continue;
        }
        let excess = |j| bed[i] - bed[j] - 0.55 * grid.distance(i, j);
        if let Some(j) = grid
            .neighbors(i)
            .filter(|&j| !grid.edge(j) && grid.limit[j] > 0.0)
            .max_by(|&a, &b| excess(a).total_cmp(&excess(b)))
        {
            let moved = 0.16
                * excess(j).clamp(0.0, grid.limit[i].min(grid.limit[j]))
                * grid.control_area[i].min(grid.control_area[j]);
            volume[i] -= moved;
            volume[j] += moved;
        }
    }
    for i in 0..bed.len() {
        let change = volume[i] / grid.control_area[i];
        bed[i] += change;
        sediment[i] = (sediment[i] + change).max(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edge, Landscape};
    use terra_core::simulation::{Simulation, WorldSettings};

    fn reach(a: DVec3, b: DVec3, from: u32, to: u32, upstream_area: f64) -> Reach {
        Reach {
            id: ReachId { from, to },
            basin: BasinId(2),
            start: a.normalize(),
            end: b.normalize(),
            bend: None,
            start_elevation_m: 150.0,
            end_elevation_m: 0.0,
            contributing_area_m2: upstream_area,
        }
    }

    #[test]
    fn implicit_stream_power_uses_the_updated_receiver_and_does_not_drain_storage_by_incising_it() {
        let mut bed = [0.0, 30.0, 60.0, 5.0];
        for i in 1..bed.len() {
            bed[i] -= implicit_drop(bed[i], bed[i - 1], 1.0);
        }
        assert_eq!(bed, [0.0, 15.0, 37.5, 5.0]);
    }

    #[test]
    fn external_area_is_partitioned_across_nested_crossings_and_reentry() {
        let network = Network {
            reaches: Vec::new(),
            outlets: Vec::new(),
            upstream: vec![1..3, 3..4, 0..4],
        };
        let entry = |from, y, height, area| BoundaryCrossing {
            reach: ReachId { from, to: from + 1 },
            basin: BasinId(2),
            direction: DVec3::new(1.0, y, 0.0).normalize(),
            downstream: DVec3::Y,
            elevation_m: height,
            parent_bed_m: height,
            contributing_area_m2: area,
            entering: true,
        };
        let upstream = entry(0, 0.0, 45.0, 40.0);
        let reentry = entry(0, 0.01, 40.0, 40.0);
        let branch = entry(1, 0.02, 38.0, 25.0);
        let downstream = entry(2, 0.03, 30.0, 100.0);
        let local = [(0, 10.0), (1, 5.0), (2, 15.0)];
        let result = network.partition_inflows(&[reentry, downstream, upstream, branch], &local);
        assert_eq!(
            result,
            vec![
                (branch.direction, 25.0),
                (upstream.direction, 20.0),
                (reentry.direction, 0.0),
                (downstream.direction, 25.0)
            ]
        );
        assert_eq!(
            result.iter().map(|(_, external)| external).sum::<f64>(),
            70.0
        );
    }

    #[test]
    fn corridor_cuts_a_sill_preserves_a_storage_floor_and_reaches_sea_level() {
        let r = reach(DVec3::X, DVec3::new(1.0, 0.04, 0.0), 0, 1, 9e10);
        for (t, bed) in [(0.15, 145.0), (0.45, 190.0), (0.7, 14.0), (1.0, 0.0)] {
            let (bed_m, protection, sample) = corridor(&[r], r.direction_at(t), bed);
            let channel = sample.unwrap();
            assert!((channel.grade_m - r.elevation_at(t)).abs() < 1e-10);
            assert!(protection < 1e-16);
            if bed > channel.grade_m {
                assert!(bed_m < channel.grade_m && !channel.potential_storage);
            } else if t == 1.0 {
                assert!((-0.85..=0.0).contains(&bed_m));
                assert_eq!(channel.water_level_m, 0.0);
            } else {
                assert!(channel.potential_storage && bed - bed_m < 3.0);
            }
        }
    }

    #[test]
    fn flood_is_acyclic_conserves_input_and_retains_closed_terminal() {
        let snapshot = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        let landscape = Landscape::new(Arc::new(snapshot));
        let parent = landscape.macro_terrain();
        let key = TileKey::at(DVec3::X, LEVEL);
        let grid = Grid::new(key, 4, parent, &landscape.snapshot, &[]);
        let mut bed: Vec<_> = (0..25).map(|i| 50.0 + (i % 5) as f64 * 4.0).collect();
        bed[12] = 10.0;
        let mut controls = vec![None; 25];
        controls[12] = Some(bed[12]);
        let mut inputs = vec![1.0; 25];
        inputs[2] += 80.0;
        let route = Route::build(&grid, &bed, &controls, &inputs);
        assert_eq!(route.area[12], 105.0);
        assert_eq!(route.order[0], 12);
        for (i, j) in route.receiver.iter().enumerate() {
            if let Some(j) = j {
                assert!(route.filled[*j] < route.filled[i]);
            } else {
                assert_eq!(i, 12);
            }
        }
    }

    #[test]
    fn neighboring_solves_share_crossings_and_are_stable_after_rebuilding() {
        let snapshot = Arc::new(
            Simulation::new(WorldSettings {
                seed: -17,
                frequency: 8,
                ..Default::default()
            })
            .unwrap()
            .snapshot(),
        );
        let terrain = Landscape::new(snapshot.clone());
        let parent = terrain.macro_terrain();
        let network = Network::new(parent, &snapshot.surface);
        let find_pair = |cross_face| {
            network
                .reaches
                .iter()
                .find_map(|r| {
                    for t in 1..128 {
                        let key = TileKey::at(r.direction_at(f64::from(t) / 128.0), LEVEL);
                        for event in crossings(key, std::iter::once(*r)) {
                            for edge in Edge::ALL {
                                let neighbor = key.neighbor(edge);
                                if (neighbor.face() != key.face()) != cross_face {
                                    continue;
                                }
                                if crossings(neighbor, std::iter::once(*r))
                                    .iter()
                                    .any(|other| {
                                        other.entering != event.entering
                                            && other.direction.distance(event.direction) < 1e-11
                                    })
                                {
                                    return Some((key, neighbor, event));
                                }
                            }
                        }
                    }
                    None
                })
                .expect("fixture must contain a crossing")
        };
        for cross_face in [false, true] {
            let (a, b, crossing) = find_pair(cross_face);
            let generate = |key| Region::new(key, parent, &snapshot, &network);
            let start = generate(a);
            let end = generate(b);
            let p = crossing.direction;
            let bed = parent.sample(p, 0.0);
            let upstream = start.at(p, bed);
            let downstream = end.at(p, bed);
            assert_eq!(upstream, downstream);
            let channel = upstream.channel.unwrap();
            assert_eq!(channel.reach, crossing.reach);
            assert_eq!(channel.basin, crossing.basin);
            assert_eq!(channel.contributing_area_m2, crossing.contributing_area_m2);
            assert!((channel.grade_m - crossing.elevation_m).abs() < 1e-8);
            let regenerated = generate(a);
            let p = a.sample(17, 7, 9);
            let bed = parent.sample(p, 0.0);
            assert_eq!(start.at(p, bed), regenerated.at(p, bed));
            for i in 0..=24 {
                if cross_face {
                    // At the corners and all shared edge samples, the residual is zero.
                    let edge = Edge::ALL.into_iter().find(|&e| a.neighbor(e) == b).unwrap();
                    let (u, v) = match edge {
                        Edge::Left => (0, i),
                        Edge::Right => (24, i),
                        Edge::Top => (i, 24),
                        Edge::Bottom => (i, 0),
                    };
                    let p = a.sample(24, u, v);
                    let bed = parent.sample(p, 0.0);
                    assert_eq!(start.at(p, bed), end.at(p, bed));
                }
            }
        }
    }

    #[test]
    fn evicting_a_region_does_not_change_its_samples() {
        let snapshot = Simulation::new(WorldSettings {
            seed: 60821,
            frequency: 8,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        let terrain = Landscape::new(Arc::new(snapshot));
        let parent = terrain.macro_terrain();
        let cache = Mutex::new(Regions::default());
        let key = TileKey::at(DVec3::X, LEVEL);
        let held = Regions::get(&cache, key, parent, &terrain.snapshot);
        for y in 0..4 {
            for x in 0..=CACHE_SIZE as u32 / 4 {
                let p = TileKey::root(crate::Face::West).sample(513, 2 * x + 1, 2 * y + 1);
                Regions::get(&cache, TileKey::at(p, LEVEL), parent, &terrain.snapshot);
            }
        }
        assert!(
            cache
                .lock()
                .unwrap()
                .cached
                .iter()
                .all(|(id, _)| *id != key)
        );
        let rebuilt = Regions::get(&cache, key, parent, &terrain.snapshot);
        let p = key.sample(24, 11, 11);
        let bed = parent.sample(p, 0.0);
        assert_eq!(held.at(p, bed), rebuilt.at(p, bed));
    }

    #[test]
    fn parent_ocean_mouths_and_confluences_keep_their_routed_grade() {
        let snapshot = Simulation::new(WorldSettings {
            frequency: 8,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        let terrain = Landscape::new(Arc::new(snapshot));
        let parent = terrain.macro_terrain();
        let network = Network::new(parent, &terrain.snapshot.surface);
        let mut ocean = 0;
        let mut confluences = 0;
        for r in &network.reaches {
            if r.end_elevation_m == 0.0 {
                ocean += 1;
                let parent_bed = parent.sample(r.end, 0.0).bed_m;
                let (bed, _, channel) = corridor(&[*r], r.end, parent_bed);
                assert!((-0.85001..=1e-5).contains(&bed));
                let channel = channel.unwrap();
                assert!(channel.grade_m.abs() < 1e-9);
                assert_eq!(channel.water_level_m, 0.0);
            } else if let Some(next) = parent.reach_from(r.id.to) {
                confluences += 1;
                assert_eq!(r.end, next.start);
                let (_, _, channel) = corridor(&[*r, next], r.end, r.end_elevation_m);
                assert!((channel.unwrap().grade_m - r.end_elevation_m).abs() < 1e-9);
                assert!(next.contributing_area_m2 > r.contributing_area_m2);
            }
        }
        assert!(ocean > 0 && confluences > 0);
    }
}
