//! Coarse macro drainage network.
//!
//! A priority-flood and downhill graph over the structural macro bed, rooted in
//! the ocean or in selected closed depressions. It produces basins, reaches,
//! outlets and tile boundary crossings that later stages use for valleys,
//! regional inflow and named water.
//!
//! # Identity and stability
//!
//! IDs are physical mesh indices, not cube tiles:
//!
//! * [`BasinId(u32)`](BasinId) is the catchment's terminal land cell.
//! * [`ReachId`] is a directed link between two physical cell IDs.
//!
//! Both are stable for the life of the same directed link. Rebuilding a parent
//! from the same `BedKey` yields the same IDs, which is what lets regional
//! solutions and materials agree across rebuilds.
//!
//! # Routing elevation
//!
//! `elevation` is the flood/routing potential above the snapshot sea datum in
//! metres, not necessarily the structural bed at that cell. It never increases
//! downstream. Ocean cells start at 0 and every newly discovered upstream cell
//! is entered at `max(bed, downstream potential + 0.01)`, so flat or rising
//! terrain still drains.
//!
//! See `docs/04-landscape.md` §2 (“Named drainage”).

use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
};

use glam::{DVec3, FloatExt};
use terra_core::{PLANET_RADIUS_M, hydrology::Drainage, mesh::Icosphere};

use crate::TileKey;

/// Identifies a catchment by its last land cell on the physical mesh.
///
/// The terminal cell is the final land cell in the catchment; it may still
/// drain into an adjacent ocean cell. The wrapped `u32` is a physical cell
/// index, so use it with `basin_at_cell`, not as a cube tile index.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BasinId(pub u32);

/// Ordered physical mesh cell IDs. Identity lasts as long as this directed link exists.
///
/// `from` is upstream and `to` is downstream. A new receiver changes the link and
/// therefore its ID; a rebuild with the same bed must reproduce it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReachId {
    pub from: u32,
    pub to: u32,
}

/// How a basin terminates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutletKind {
    /// The terminal reach reaches the sea; its mouth is moved onto the coastline.
    Ocean,
    /// The basin ends on land, either at a selected closed depression or at an
    /// all-land terminal.
    Closed,
}

/// A basin's terminal point and drainage summary.
#[derive(Clone, Copy, Debug)]
pub struct Outlet {
    pub basin: BasinId,
    pub kind: OutletKind,
    /// Shoreline mouth for an ocean outlet, terminal node for a closed outlet.
    pub direction: DVec3,
    /// Routing elevation in metres above sea datum. Ocean outlets exposed by
    /// `MacroTerrain` are set to 0 after shoreline truncation.
    pub elevation_m: f64,
    /// Sea datum for an ocean outlet. For a selected closed basin, the coarse
    /// physical spill estimate. No value for an all-land terminal.
    pub spill_elevation_m: Option<f64>,
    /// Total contributing area in square metres.
    pub contributing_area_m2: f64,
}

/// One directed link of the macro drainage network.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    pub id: ReachId,
    pub basin: BasinId,
    /// Upstream cell centre.
    pub start: DVec3,
    /// Downstream cell centre, or the shoreline mouth for an ocean reach.
    pub end: DVec3,
    /// A bend on the shared physical cell edge. Coastal truncation can omit it.
    pub bend: Option<DVec3>,
    /// Downhill routing potential above the common sea datum.
    pub start_elevation_m: f64,
    pub end_elevation_m: f64,
    /// Contributing area at the upstream end, in square metres.
    pub contributing_area_m2: f64,
}

impl Reach {
    /// Normalized chord direction at parameter `t` in `0..=1`.
    ///
    /// When a bend exists the reach is two straight legs; the parameter is
    /// split in proportion to chord length so `t` advances uniformly along the
    /// visible line rather than uniformly per leg.
    pub fn direction_at(&self, t: f64) -> DVec3 {
        let (a, b, lo, hi) = self.leg_at(t);
        a.lerp(b, (t - lo) / (hi - lo)).normalize()
    }

    /// The straight legs as `(start, end, t_start, t_end)`.
    ///
    /// A reach without a bend yields one leg over the whole `0..=1` parameter
    /// range.
    pub(crate) fn legs(&self) -> impl Iterator<Item = (DVec3, DVec3, f64, f64)> {
        let primary = self.bend.map_or((self.start, self.end, 0.0, 1.0), |bend| {
            let split = bend_split(self.start, bend, self.end);
            (self.start, bend, 0.0, split)
        });
        std::iter::once(primary).chain(self.bend.map(|bend| (bend, self.end, primary.3, 1.0)))
    }

    fn leg_at(&self, t: f64) -> (DVec3, DVec3, f64, f64) {
        let mut legs = self.legs();
        let first = legs.next().unwrap();
        if t < first.3 - 1e-12 {
            first
        } else {
            legs.next().unwrap_or(first)
        }
    }

    /// Cut the reach at `t` and move its downstream end onto the mouth.
    ///
    /// Used for ocean reaches after bisecting the shoreline; the end elevation
    /// becomes 0. A bend at or after `t` is dropped because it is now beyond the
    /// visible end.
    pub(crate) fn truncate_at(&mut self, t: f64) {
        let mouth = self.direction_at(t);
        if self
            .bend
            .is_some_and(|bend| t <= bend_split(self.start, bend, self.end))
        {
            self.bend = None;
        }
        self.end = mouth;
        self.end_elevation_m = 0.0;
    }

    /// Linearly interpolate the routing potential at `t`.
    pub fn elevation_at(&self, t: f64) -> f64 {
        self.start_elevation_m.lerp(self.end_elevation_m, t)
    }
}

/// A reach entering or leaving a cube tile boundary.
#[derive(Clone, Copy, Debug)]
pub struct BoundaryCrossing {
    pub reach: ReachId,
    pub basin: BasinId,
    /// Crossing direction on the unit sphere.
    pub direction: DVec3,
    /// Downstream tangent at the crossing, projected into the tangent plane.
    pub downstream: DVec3,
    /// Sea-relative routed grade at the crossing, in metres.
    pub elevation_m: f64,
    /// Canonical macro DEM elevation at the crossing, in metres. Filled by
    /// `MacroTerrain::boundary_crossings`, not by `crossings`.
    pub parent_bed_m: f64,
    pub contributing_area_m2: f64,
    /// True when the reach enters the domain, false when it leaves.
    pub entering: bool,
}

/// Coarse downhill network rooted in a single immutable macro geography.
///
/// A contributing area is a drainage boundary input, in square metres. The
/// network is built once per `BedKey`; it owns no public construction API.
pub(crate) struct MacroDrainage {
    /// Downstream cell for each land cell; `None` over the ocean and at a
    /// closed terminal.
    receiver: Box<[Option<u32>]>,
    /// Catchment ID for each land cell; `None` over the ocean. A terminal cell
    /// carries `BasinId(its own index)`.
    basin: Box<[Option<BasinId>]>,
    /// Routing potential in metres above sea datum.
    elevation: Box<[f64]>,
    /// Accumulated contributing area in square metres.
    area: Box<[f64]>,
    /// Coarse spill estimate for a selected closed depression, if any.
    closed_spill: Box<[Option<f64>]>,
    /// Valley path geometry for each receiver link.
    path: Box<[Option<Path>]>,
}

/// Priority-flood queue entry.
///
/// Ordering is potential first and cell ID second, so equal potentials drain in
/// a deterministic order regardless of heap implementation details.
#[derive(Clone, Copy, Debug)]
struct Frontier {
    level: f64,
    cell: u32,
}

impl Ord for Frontier {
    fn cmp(&self, other: &Self) -> Ordering {
        self.level
            .total_cmp(&other.level)
            .then(self.cell.cmp(&other.cell))
    }
}

impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Frontier {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Frontier {}

impl MacroDrainage {
    /// Build the network from the structural bed at physical cell centres.
    ///
    /// `bed_m` is metres above sea datum; `core` supplies the physical drainage
    /// basins used to seed selected closed depressions and the physical
    /// receivers used to prefer known downhill links. `seed` salts the bend
    /// noise, so the same world gives the same geometry.
    pub(crate) fn new(mesh: &Icosphere, bed_m: &[f64], core: &Drainage, seed: u32) -> Self {
        let cells = mesh.cells();
        let mut receiver = vec![None; cells.len()];
        let mut grade = vec![f64::INFINITY; cells.len()];
        let mut closed_spill = vec![None; cells.len()];
        let mut frontier = BinaryHeap::new();

        // Seed from ocean: every sea cell is at datum, and every sea cell
        // adjacent to land starts the flood.
        for (i, cell) in cells.iter().enumerate() {
            if bed_m[i] <= 0.0 {
                grade[i] = 0.0;
                if cell
                    .edge_neighbors()
                    .iter()
                    .any(|&j| bed_m[j as usize] > 0.0)
                {
                    frontier.push(Reverse(Frontier {
                        cell: i as u32,
                        level: 0.0,
                    }));
                }
            }
        }
        if frontier.is_empty() && bed_m.iter().all(|&h| h > 0.0) {
            // An all-land world still needs one terminal: start at its lowest
            // cell. The resulting basin is Closed with no spill estimate.
            let i = (0..cells.len())
                .min_by(|&a, &b| bed_m[a].total_cmp(&bed_m[b]))
                .unwrap();
            grade[i] = bed_m[i];
            frontier.push(Reverse(Frontier {
                cell: i as u32,
                level: grade[i],
            }));
        } else {
            // Give only large, deep physical depressions closed terminals. Starting
            // them at their spill priority prevents a low sink from capturing
            // the surrounding ocean-draining lowlands during the flood.
            for basin in core
                .basins
                .iter()
                .filter(|b| b.members.len() >= 8 && b.spill_m.is_finite())
            {
                let i = basin
                    .members
                    .iter()
                    .map(|&i| i as usize)
                    .min_by(|&a, &b| bed_m[a].total_cmp(&bed_m[b]))
                    .unwrap();
                if bed_m[i] > 0.0 && basin.spill_m - bed_m[i] >= 180.0 {
                    closed_spill[i] = Some(basin.spill_m);
                    grade[i] = bed_m[i];
                    frontier.push(Reverse(Frontier {
                        cell: i as u32,
                        level: basin.spill_m,
                    }));
                }
            }
        }

        // Flood outward. `downstream_first` is in pop order: a cell is always
        // finalised before the upstream neighbours that drain into it, so the
        // later reverse pass is a valid upstream-to-downstream accumulation
        // order.
        let mut downstream_first = Vec::new();
        while let Some(Reverse(Frontier { cell, level })) = frontier.pop() {
            let i = cell as usize;
            if bed_m[i] > 0.0 {
                downstream_first.push(cell);
            }
            for &neighbor in cells[i].edge_neighbors() {
                let j = neighbor as usize;
                if grade[j].is_infinite() {
                    grade[j] = bed_m[j].max(level + 0.01);
                    receiver[j] = Some(cell);
                    frontier.push(Reverse(Frontier {
                        cell: neighbor,
                        level: grade[j],
                    }));
                }
            }
        }
        // Where the potential slopes down, prefer steep descent over the
        // flood parent. Closed roots enter other routes only via the flood.
        for &i in &downstream_first {
            let i = i as usize;
            if receiver[i].is_none() {
                continue;
            }
            let gradient = |j: u32| {
                let j = j as usize;
                (grade[i] - grade[j]) / cells[i].center.distance(cells[j].center)
            };
            if let Some((j, slope)) = cells[i]
                .edge_neighbors()
                .iter()
                .copied()
                .filter(|&j| closed_spill[j as usize].is_none())
                .map(|j| (j, gradient(j)))
                .filter(|&(_, slope)| slope > 0.0)
                .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            {
                let spill_parent = receiver[i].unwrap();
                // Prefer the physical receiver when it is nearly as steep as
                // the best neighbour: that preserves drainage structure the
                // core already resolved. Never redirect into a selected closed
                // depression during this pass; those terminals are reached only
                // by the flood.
                if closed_spill[spill_parent as usize].is_none() {
                    receiver[i] = Some(
                        core.receiver[i]
                            .filter(|j| {
                                cells[i].edge_neighbors().contains(j)
                                    && closed_spill[*j as usize].is_none()
                                    && gradient(*j) >= 0.7 * slope
                            })
                            .unwrap_or(j),
                    );
                }
            }
        }
        // Basin IDs are inherited from the receiver; a receiver-less land cell
        // is its own terminal and therefore owns the ID. Areas start at cell
        // area and accumulate in upstream-to-downstream order.
        let mut area = vec![0.0; cells.len()];
        let mut basin = vec![None; cells.len()];
        for &i in &downstream_first {
            let i = i as usize;
            let id = receiver[i]
                .and_then(|j| basin[j as usize])
                .unwrap_or(BasinId(i as u32));
            basin[i] = Some(id);
            area[i] = cells[i].area_m2;
        }
        for i in downstream_first.into_iter().rev().map(|i| i as usize) {
            if let Some(j) = receiver[i] {
                area[j as usize] += area[i];
            }
        }
        let path = receiver
            .iter()
            .enumerate()
            .map(|(i, &j)| {
                let j = j? as usize;
                let left = &cells[i];
                let right = &cells[j];
                let mut common = left
                    .corners
                    .into_iter()
                    .filter(|v| right.corners.contains(v));
                let a = mesh.vertices()[common.next().unwrap() as usize];
                let b = mesh.vertices()[common.next().unwrap() as usize];
                let side = left.center.distance(right.center) * PLANET_RADIUS_M;
                // Strength saturates logarithmically with contributing area;
                // width grows from 6 km to 15 km and never exceeds 27% of the
                // cell spacing, so a valley cannot swallow its whole cell.
                let strength = crate::fields::feather((area[i] / 7.0e10).ln() / 3.0);
                // The bend stays on the shared edge. Each leg thus remains inside
                // its own cell even when neighboring watersheds are close.
                let warp = terra_core::terrain::value_noise((a + b) * 66.0, seed.wrapping_add(804));
                Some(Path {
                    bend: a.lerp(b, 0.5 + 0.16 * warp).normalize(),
                    strength,
                    width_m: (6_000.0 + 9_000.0 * strength).min(0.27 * side),
                })
            })
            .collect();
        Self {
            receiver: receiver.into_boxed_slice(),
            basin: basin.into_boxed_slice(),
            elevation: grade.into_boxed_slice(),
            area: area.into_boxed_slice(),
            closed_spill: closed_spill.into_boxed_slice(),
            path,
        }
    }

    /// Catchment ID for a physical cell, or `None` over the ocean.
    pub fn basin_at_cell(&self, cell: u32) -> Option<BasinId> {
        self.basin.get(cell as usize).copied().flatten()
    }

    /// Receiver cell, or `None` on the ocean and at a closed terminal.
    pub(crate) fn downstream_cell(&self, cell: usize) -> Option<usize> {
        self.receiver
            .get(cell)
            .copied()
            .flatten()
            .map(|i| i as usize)
    }

    /// Valley path geometry for the link leaving `cell`.
    pub(crate) fn path(&self, cell: usize) -> Option<Path> {
        self.path[cell]
    }

    /// Accumulated contributing area at `cell`, in square metres.
    pub(crate) fn area(&self, cell: usize) -> f64 {
        self.area[cell]
    }

    /// Build the reach leaving `from`, or `None` if it has no receiver.
    ///
    /// The returned end elevation is still the raw routing potential; ocean
    /// truncation happens in `MacroTerrain::reach_from`.
    pub(crate) fn reach_from(&self, mesh: &Icosphere, from: usize) -> Option<Reach> {
        let to = self.downstream_cell(from)?;
        Some(Reach {
            id: ReachId {
                from: from as u32,
                to: to as u32,
            },
            basin: self.basin[from]?,
            start: mesh.cells()[from].center,
            end: mesh.cells()[to].center,
            bend: self.path[from].map(|path| path.bend),
            start_elevation_m: self.elevation[from],
            end_elevation_m: self.elevation[to],
            contributing_area_m2: self.area[from],
        })
    }

    /// One outlet per terminal land cell.
    ///
    /// A coastal terminal keeps an ocean receiver and reports `Ocean`; a
    /// receiver-less terminal reports `Closed`. Ocean spill is reported as 0 at
    /// this stage; `MacroTerrain` replaces the direction with the shoreline
    /// mouth.
    pub(crate) fn outlets<'a>(&'a self, mesh: &'a Icosphere) -> impl Iterator<Item = Outlet> + 'a {
        self.basin.iter().enumerate().filter_map(|(i, &basin)| {
            let id = BasinId(i as u32);
            (basin == Some(id)).then(|| Outlet {
                basin: id,
                kind: if self.receiver[i].is_some() {
                    OutletKind::Ocean
                } else {
                    OutletKind::Closed
                },
                direction: mesh.cells()[i].center,
                elevation_m: self.elevation[i],
                spill_elevation_m: if self.receiver[i].is_some() {
                    Some(0.0)
                } else {
                    self.closed_spill[i]
                },
                contributing_area_m2: self.area[i],
            })
        })
    }
}

/// A bent valley path between two adjacent physical cell centres.
#[derive(Clone, Copy)]
pub(crate) struct Path {
    /// Bend on the shared cell edge, kept on the unit sphere.
    pub(crate) bend: DVec3,
    /// Material strength in `0..=1`, saturated by contributing area.
    pub(crate) strength: f64,
    /// Trough width in metres.
    pub(crate) width_m: f64,
}

impl Path {
    /// Distance in metres from `p` to the nearest leg, plus the path parameter.
    ///
    /// The parameter is measured along the whole bent path, with the bend split
    /// in proportion to chord length.
    pub(crate) fn distance(self, p: DVec3, a: DVec3, b: DVec3) -> (f64, f64) {
        let split = bend_split(a, self.bend, b);
        let (before, u) = distance_to_chord(p, a, self.bend);
        let (after, v) = distance_to_chord(p, self.bend, b);
        if before < after {
            (before, u * split)
        } else {
            (after, split.lerp(1.0, v))
        }
    }
}

/// Fraction of the path's `0..=1` parameter covered by the first leg.
fn bend_split(a: DVec3, bend: DVec3, b: DVec3) -> f64 {
    let first = a.distance(bend);
    first / (first + bend.distance(b))
}

/// Clip each reach against the four side planes of a cube domain.
///
/// The planes pass through the planet centre and the domain's tile edges, so
/// the test is exact on the sphere. Normalizing the chords leaves intersection
/// parameters unchanged. Only crossings strictly inside `0..=1` are emitted:
/// a reach endpoint that already lies in the domain is not a boundary event.
///
/// A reach can cross a domain more than once; at most two separated clipped
/// segments are returned. `parent_bed_m` is left at 0 for the caller to fill
/// from the canonical macro DEM.
pub(crate) fn crossings(
    domain: TileKey,
    reaches: impl Iterator<Item = Reach>,
) -> Vec<BoundaryCrossing> {
    let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, y)| domain.sample(1, x, y));
    let planes: [DVec3; 4] =
        std::array::from_fn(|i| corners[i].cross(corners[(i + 1) % 4]).normalize());
    let mut result = Vec::new();
    for reach in reaches {
        let mut covered = reach.legs().filter_map(|(a, b, lo, hi)| {
            let (enter, exit) = clip_leg(a, b, planes)?;
            Some((lo.lerp(hi, enter), lo.lerp(hi, exit)))
        });
        // Merge adjacent legs clipped at their shared bend; keep one further
        // disjoint interval if the path leaves and re-enters the domain.
        let Some(mut first) = covered.next() else {
            continue;
        };
        let mut separate = None;
        if let Some(other) = covered.next() {
            if other.0 - first.1 < 1e-12 {
                first.1 = other.1;
            } else {
                separate = Some(other);
            }
        }
        for (enter, exit) in std::iter::once(first).chain(separate) {
            for (t, entering) in [(enter, true), (exit, false)] {
                if !(1e-12..1.0 - 1e-12).contains(&t) {
                    continue;
                }
                let direction = reach.direction_at(t);
                let (a, b, _, _) = reach.leg_at(t);
                let tangent = b - a;
                result.push(BoundaryCrossing {
                    reach: reach.id,
                    basin: reach.basin,
                    direction,
                    // Tangent projected into the crossing's tangent plane.
                    downstream: (tangent - tangent.dot(direction) * direction).normalize(),
                    elevation_m: reach.elevation_at(t),
                    parent_bed_m: 0.0, // Populated from the canonical DEM by MacroTerrain.
                    contributing_area_m2: reach.contributing_area_m2,
                    entering,
                });
            }
        }
    }
    result
}

/// Liang–Barsky clipping of one chord against four great-circle half-spaces.
///
/// Returns the surviving parameter interval, or `None` when the chord lies
/// wholly outside or is degenerate.
fn clip_leg(start: DVec3, end: DVec3, planes: [DVec3; 4]) -> Option<(f64, f64)> {
    let mut enter: f64 = 0.0;
    let mut exit: f64 = 1.0;
    for n in planes {
        let a = n.dot(start);
        let b = n.dot(end);
        if (a <= 0.0 && b <= 0.0) || a.abs().max(b.abs()) < 1e-14 {
            return None;
        }
        if a < 0.0 {
            enter = enter.max(a / (a - b));
        } else if b < 0.0 {
            exit = exit.min(a / (a - b));
        }
    }
    (exit - enter > 1e-12).then_some((enter, exit))
}

/// Distance in metres from `p` to chord `a..b`, plus the clamped chord
/// parameter.
fn distance_to_chord(p: DVec3, a: DVec3, b: DVec3) -> (f64, f64) {
    let chord = b - a;
    let t = ((p - a).dot(chord) / chord.length_squared()).clamp(0.0, 1.0);
    (p.distance((a + t * chord).normalize()) * PLANET_RADIUS_M, t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Face;

    fn paired_crossing(a: DVec3, b: DVec3, first: TileKey, second: TileKey) {
        let link = Reach {
            id: ReachId { from: 2, to: 10 },
            basin: BasinId(10),
            start: a.normalize(),
            end: b.normalize(),
            bend: None,
            start_elevation_m: 200.0,
            end_elevation_m: 78.0,
            contributing_area_m2: 9.7e10,
        };
        let crossing = |tile| crossings(tile, std::iter::once(link));
        let exit = crossing(first);
        let entry = crossing(second);
        assert_eq!(exit.len(), 1);
        assert_eq!(entry.len(), 1);
        let (exit, entry) = (exit[0], entry[0]);
        assert!(!exit.entering && entry.entering);
        assert!(exit.direction.distance(entry.direction) < 1e-12);
        assert!(exit.downstream.distance(entry.downstream) < 1e-12);
        assert!((exit.elevation_m - entry.elevation_m).abs() < 1e-10);
        assert_eq!(exit.contributing_area_m2, link.contributing_area_m2);
        assert_eq!(exit.contributing_area_m2, entry.contributing_area_m2);
        assert_eq!((exit.reach, exit.basin), (entry.reach, entry.basin));
    }

    #[test]
    fn boundary_pair_agrees_across_faces_and_regional_domains() {
        paired_crossing(
            DVec3::new(1.0, 0.88, 0.23),
            DVec3::new(0.85, 1.0, 0.27),
            TileKey::root(Face::East),
            TileKey::root(Face::Forward),
        );
        let a = DVec3::new(1.0, -0.001, 0.0023);
        let b = DVec3::new(1.0, 0.001, 0.0027);
        paired_crossing(a, b, TileKey::at(a, 8), TileKey::at(b, 8));
    }
}
