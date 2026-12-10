//! Projected-error cut selection for the draw quadtree.
//!
//! Given a [`View`], the previous split set and a per-tile geometric error in
//! metres, [`select`] returns the resident [`Patch`] set and its stitching
//! metadata. The renderer supplies revision-scoped error estimates; this module
//! knows nothing about terrain content, textures or revisions.
//!
//! # Rules
//!
//! * Start from the six level-0 faces and split while the projected error exceeds
//!   a pixel target, the level is below both the requested cap and [`MAX_LEVEL`],
//!   and the patch budget allows the split.
//! * A split propagates to coarser neighbours until the cut is **2:1 balanced**.
//! * Each patch records which edges face a coarser leaf (`coarser_edges`) and the
//!   coarsest incident level at each corner (`corner_levels`); `surface` uses both
//!   to sew shared vertices.
//! * A previous split stays eligible down to 75% of its threshold, damping
//!   flicker between frames.
//! * `focal_pixels × error_m / distance` is a conservative projected error, not a
//!   visibility guarantee.
//!
//! Units: lengths are metres, angles radians, `focal_pixels` and
//! `target_error_pixels` pixels, and levels are quadtree levels in
//! `0..=MAX_LEVEL`.
//!
//! See `docs/04-landscape.md` §5.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
};

use glam::DVec3;
use terra_core::PLANET_RADIUS_M;

use crate::{Edge, Face, MAX_LEVEL, TileKey};

/// Grid intervals per patch edge before channel refinement.
///
/// Each patch always uses `SEGMENTS` intervals, so a level-`L` patch covers
/// `1/2^L` of a face and a face edge spans `SEGMENTS × 2^L` intervals. This value
/// participates in vertex layout and stitching, so changing it changes draw
/// resources, not the canonical surface.
pub const SEGMENTS: u32 = 24;

/// One selected leaf and the stitching metadata its neighbours need.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Patch {
    /// Addressed quadtree tile.
    pub key: TileKey,
    /// Edges whose adjacent drawn leaf has half the resolution.
    pub coarser_edges: u8,
    /// Coarsest incident resolution at each corner, ordered by x + 2y.
    pub corner_levels: [u8; 4],
}

impl Patch {
    /// A patch with no coarser neighbours: corner levels equal its own level.
    pub const fn unstitched(key: TileKey) -> Self {
        Self {
            key,
            coarser_edges: 0,
            corner_levels: [key.level(); 4],
        }
    }
}

/// Camera and budget inputs for one cut selection.
///
/// All lengths are metres in the planet-fixed frame. `forward` must be a unit
/// direction. `focal_pixels` and `target_error_pixels` are in pixels, and
/// `half_angle` is the angular half-size of the view cone in radians.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    /// Eye position in geocentric metres.
    pub eye_m: DVec3,
    /// Unit view direction.
    pub forward: DVec3,
    /// Focal length in pixels for the projection.
    pub focal_pixels: f64,
    /// Angular half-size of the view cone, in radians.
    pub half_angle: f64,
    /// Split threshold in projected pixels.
    pub target_error_pixels: f64,
    /// Hard level cap; also clamped to [`MAX_LEVEL`].
    pub maximum_level: u8,
    /// Level every visible patch must reach before honest error is considered.
    pub minimum_level: u8,
    /// Maximum number of resident patches.
    pub budget: usize,
    /// Ground-mode anchor: prioritize refinement toward this direction and level.
    pub refine_at: Option<(DVec3, u8)>,
}

/// Conservative radial bounds and sampled error for one tile.
///
/// Produced by `Landscape::geometric_error`. `error_m` is the sampled maximum
/// deviation; the radii already include padding for culling. Like the sample it
/// comes from, this is a practical LOD signal, not a strict bound.
#[derive(Clone, Copy, Debug)]
pub struct Deviation {
    /// Sampled maximum radial deviation in metres.
    pub error_m: f64,
    /// Lower bound radius for culling, in metres.
    pub min_radius_m: f64,
    /// Upper bound radius for culling, in metres.
    pub max_radius_m: f64,
}

/// Selected resident patches and selection diagnostics.
pub struct Cut {
    /// Selected leaves in key order.
    pub patches: Vec<Patch>,
    /// Largest projected error among selected patches, in pixels.
    pub max_error_pixels: f64,
    /// Patches left above target because the budget was reached.
    pub budget_limited: usize,
    /// Patches left above target because the level cap was reached.
    pub level_limited: usize,
}

/// Select a 2:1-balanced set of draw patches.
///
/// `error_fn` must return metres for the same revision the caller will publish;
/// caching it across frames is the caller's job. `previous_splits` is the split
/// set from the last cut and only widens eligibility (75% threshold).
///
/// The budget check reserves three extra leaves per required split before
/// committing, so the returned set never exceeds `view.budget`. Patches still
/// above target at the level cap are counted in `level_limited`; those stopped by
/// budget are counted in `budget_limited`.
pub fn select(
    view: &View,
    previous_splits: &BTreeSet<TileKey>,
    mut error_m: impl FnMut(TileKey) -> Deviation,
) -> Cut {
    let mut leaves = BTreeSet::from(Face::ALL.map(TileKey::root));
    let mut jobs = BinaryHeap::new();
    let mut errors = BTreeMap::new();
    let mut insert = |key: TileKey, jobs: &mut BinaryHeap<Candidate>| {
        let projected = view.projected_error(key, &mut error_m);
        errors.insert(key, projected);
        // Two synthetic priorities order refinement when honest error is not the
        // only reason to split: the minimum level first, then the ground anchor.
        let priority = if key.level() < view.minimum_level {
            1e9
        } else if let Some((anchor, level)) = view.refine_at
            && key.level() < level
            && TileKey::at(anchor, key.level()) == key
        {
            1e12 + f64::from(level - key.level())
        } else {
            projected
        };
        // Hysteresis: a split kept from the previous cut needs only 75% of the
        // normal threshold, so a borderline patch does not oscillate per frame.
        let threshold = view.target_error_pixels
            * if previous_splits.contains(&key) {
                0.75
            } else {
                1.0
            };
        if priority > threshold && key.level() < view.maximum_level.min(MAX_LEVEL) {
            jobs.push(Candidate {
                key,
                error: priority,
            });
        }
    };
    for &root in &leaves {
        insert(root, &mut jobs);
    }
    while let Some(Candidate { key, .. }) = jobs.pop() {
        if !leaves.contains(&key) {
            continue;
        }
        // Splitting propagates towards coarser neighbors, which keeps the cut 2:1 balanced.
        let mut requirements = BTreeSet::new();
        requirements.insert(key);
        collect_neighbors(key, &leaves, &mut requirements);
        // Each removal adds four children, i.e. net +3 leaves per requirement.
        if leaves.len() + requirements.len() * 3 > view.budget {
            continue;
        }
        for key in requirements {
            leaves.remove(&key);
            for child in key.children() {
                leaves.insert(child);
                insert(child, &mut jobs);
            }
        }
    }
    let mut patches: Vec<_> = leaves
        .iter()
        .map(|&key| {
            let mut edges = 0;
            for edge in Edge::ALL {
                if cover(key.neighbor(edge), &leaves)
                    .is_some_and(|other| other.level() < key.level())
                {
                    edges |= edge.mask();
                }
            }
            Patch {
                coarser_edges: edges,
                ..Patch::unstitched(key)
            }
        })
        .collect();
    // Include leaves that meet only at a corner and coarse edges whose midpoint
    // touches two fine leaves. Cube integer coordinates also canonicalize face ties.
    let corner = |key: TileKey, i: u32| {
        let p = key.sample(1, i % 2, i / 2);
        (p / p.abs().max_element() * f64::from(1 << MAX_LEVEL))
            .round()
            .as_ivec3()
            .to_array()
    };
    let mut levels = BTreeMap::<_, u8>::new();
    for patch in &patches {
        for i in 0..4 {
            let edges = (if i % 2 == 0 { Edge::Left } else { Edge::Right }).mask()
                | (if i < 2 { Edge::Bottom } else { Edge::Top }).mask();
            let level = patch.key.level() - u8::from(patch.coarser_edges & edges != 0);
            levels
                .entry(corner(patch.key, i))
                .and_modify(|old| *old = (*old).min(level))
                .or_insert(level);
        }
    }
    let mut stats = Cut {
        patches: Vec::new(),
        max_error_pixels: 0.0,
        budget_limited: 0,
        level_limited: 0,
    };
    for patch in &mut patches {
        patch.corner_levels = std::array::from_fn(|i| levels[&corner(patch.key, i as u32)]);
        let error = errors[&patch.key];
        stats.max_error_pixels = stats.max_error_pixels.max(error);
        if error > view.target_error_pixels {
            if patch.key.level() == view.maximum_level.min(MAX_LEVEL) {
                stats.level_limited += 1;
            } else {
                stats.budget_limited += 1;
            }
        }
    }
    stats.patches = patches;
    stats
}

/// Add every coarser neighbour that must split to keep the cut 2:1 balanced.
///
/// The walk is recursive because splitting a coarse neighbour can expose another
/// neighbour two levels away; the caller's `BTreeSet` breaks cycles.
fn collect_neighbors(key: TileKey, leaves: &BTreeSet<TileKey>, list: &mut BTreeSet<TileKey>) {
    for edge in Edge::ALL {
        if let Some(other) = cover(key.neighbor(edge), leaves)
            && other.level() < key.level()
            && list.insert(other)
        {
            collect_neighbors(other, leaves, list);
        }
    }
}

/// Find the resident leaf that contains `key`, walking up until one is found.
///
/// Returns `None` only if `key` has no root leaf, which cannot happen for a valid
/// addressed tile.
fn cover(mut key: TileKey, leaves: &BTreeSet<TileKey>) -> Option<TileKey> {
    loop {
        if leaves.contains(&key) {
            return Some(key);
        }
        key = key.parent()?;
    }
}

impl View {
    /// Projected error in pixels for one candidate tile.
    ///
    /// Tiles below the horizon or outside the view cone return zero. Otherwise the
    /// error is `focal_pixels × error_m / distance`, using a conservative near
    /// distance so the estimate is not optimistic. The result is a scalar
    /// priority; it is not reused as a metric length.
    fn projected_error(&self, key: TileKey, error_m: &mut impl FnMut(TileKey) -> Deviation) -> f64 {
        let view = self;
        let center = key.center();
        let span = 2.0 / f64::from(1 << key.level());
        let angular_radius = span * 0.75;
        if view.eye_m.normalize().dot(center) + angular_radius
            < (PLANET_RADIUS_M - 16_000.0) / view.eye_m.length()
        {
            return 0.0;
        }
        let delta = center * PLANET_RADIUS_M - view.eye_m;
        let radius = PLANET_RADIUS_M * angular_radius + 14_000.0;
        let direction = delta.normalize_or_zero();
        if delta.length() > radius
            && direction.dot(view.forward)
                < (view.half_angle + (radius / delta.length()).asin()).cos()
        {
            return 0.0;
        }
        let Deviation {
            error_m,
            min_radius_m,
            max_radius_m,
        } = error_m(key);
        let middle = (min_radius_m + max_radius_m) * 0.5;
        let extent = angular_radius * max_radius_m + (max_radius_m - min_radius_m) * 0.5;
        let distance = (view.eye_m.distance(center * middle) - extent).max(5.0);
        view.focal_pixels * error_m / distance
    }
}

/// A split candidate ordered by priority, then by key for determinism.
struct Candidate {
    key: TileKey,
    error: f64,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Candidate {}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.error
            .total_cmp(&other.error)
            .then_with(|| other.key.cmp(&self.key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_error_and_hysteresis_choose_complete_cuts() {
        let root = TileKey::root(Face::East);
        let view = View {
            eye_m: DVec3::X * (PLANET_RADIUS_M + 9_000_000.0),
            forward: -DVec3::X,
            focal_pixels: 1000.0,
            half_angle: 0.8,
            target_error_pixels: 2.0,
            maximum_level: 1,
            minimum_level: 0,
            budget: 9,
            refine_at: None,
        };
        let deviation = |key, east_error| Deviation {
            error_m: if key == root { east_error } else { 0.0 },
            min_radius_m: PLANET_RADIUS_M,
            max_radius_m: PLANET_RADIUS_M,
        };
        let unit = view.projected_error(root, &mut |key| deviation(key, 1.0));
        let cut = |east_pixels, previous| {
            select(&view, &previous, |key| deviation(key, east_pixels / unit))
        };
        assert_eq!(cut(1.7, BTreeSet::new()).patches.len(), 6);
        assert_eq!(cut(2.1, BTreeSet::new()).patches.len(), 9);
        assert_eq!(cut(1.7, BTreeSet::from([root])).patches.len(), 9);
        assert_eq!(cut(1.4, BTreeSet::from([root])).patches.len(), 6);
        let limited = select(&View { budget: 6, ..view }, &BTreeSet::new(), |key| {
            deviation(key, 3.0 / unit)
        });
        assert_eq!(limited.patches.len(), 6);
        assert_eq!(limited.budget_limited, 1);
    }

    #[test]
    fn covers_cube_seams_with_balanced_leaves() {
        let direction = DVec3::new(1.0, 1.0, 0.007).normalize();
        let cut = select(
            &View {
                eye_m: direction * (PLANET_RADIUS_M + 300.0),
                forward: -direction,
                focal_pixels: 1000.0,
                half_angle: 0.85,
                target_error_pixels: 1.6,
                maximum_level: 14,
                minimum_level: 1,
                budget: 280,
                refine_at: Some((direction, 14)),
            },
            &BTreeSet::new(),
            |_| Deviation {
                error_m: 100.0,
                min_radius_m: PLANET_RADIUS_M,
                max_radius_m: PLANET_RADIUS_M,
            },
        )
        .patches;
        assert!(cut.len() < 281);
        assert!(cut.iter().any(|p| p.key.level() == 14));
        let keys = cut.iter().map(|p| p.key).collect();
        let area: f64 = cut
            .iter()
            .map(|p| 0.25_f64.powi(i32::from(p.key.level())))
            .sum();
        assert_eq!(area, 6.0);
        for patch in cut {
            for edge in Edge::ALL {
                if let Some(adjacent) = cover(patch.key.neighbor(edge), &keys) {
                    assert!(patch.key.level() - adjacent.level() <= 1);
                    assert_eq!(
                        patch.coarser_edges & edge.mask() != 0,
                        adjacent.level() < patch.key.level()
                    );
                }
            }
        }
    }
}
