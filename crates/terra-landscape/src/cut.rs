use std::{
    cmp::Ordering,
    collections::{BTreeSet, BinaryHeap},
};

use glam::DVec3;
use terra_core::PLANET_RADIUS_M;

use crate::{Edge, Face, MAX_LEVEL, TileKey};

pub const SEGMENTS: u32 = 24;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Patch {
    pub key: TileKey,
    /// Edges whose adjacent drawn leaf has half the resolution.
    pub coarser_edges: u8,
}

pub struct View {
    pub eye_m: DVec3,
    pub forward: DVec3,
    pub focal_pixels: f64,
    pub half_angle: f64,
    pub target_error_pixels: f64,
    pub maximum_level: u8,
    pub minimum_level: u8,
    pub budget: usize,
    pub refine_at: Option<(DVec3, u8)>,
}

pub fn select(view: &View) -> Vec<Patch> {
    let mut leaves = BTreeSet::from(Face::ALL.map(TileKey::root));
    let mut jobs = BinaryHeap::new();
    let insert = |job: TileKey, jobs: &mut BinaryHeap<Candidate>| {
        let error = error_pixels(job, view);
        if error > view.target_error_pixels && job.level() < view.maximum_level.min(MAX_LEVEL) {
            jobs.push(Candidate { key: job, error });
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
    leaves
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
                key,
                coarser_edges: edges,
            }
        })
        .collect()
}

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

fn cover(mut key: TileKey, leaves: &BTreeSet<TileKey>) -> Option<TileKey> {
    loop {
        if leaves.contains(&key) {
            return Some(key);
        }
        key = key.parent()?;
    }
}

fn error_pixels(key: TileKey, view: &View) -> f64 {
    if key.level() < view.minimum_level {
        return 1e9;
    }
    let center = key.center();
    let span = 2.0 / f64::from(1 << key.level());
    if let Some((anchor, level)) = view.refine_at
        && key.level() < level
        && TileKey::at(anchor, key.level()) == key
    {
        return 1e12 + f64::from(level - key.level());
    }
    let angular_radius = span * 0.75;
    if view.eye_m.normalize().dot(center) + angular_radius
        < (PLANET_RADIUS_M - 16_000.0) / view.eye_m.length()
    {
        return 0.0;
    }
    let delta = center * PLANET_RADIUS_M - view.eye_m;
    let radius = PLANET_RADIUS_M * angular_radius + 14_000.0;
    let distance = (delta.length() - radius).max(5.0);
    let direction = delta.normalize_or_zero();
    if delta.length() > radius
        && direction.dot(view.forward) < (view.half_angle + (radius / delta.length()).asin()).cos()
    {
        return 0.0;
    }
    let spacing = PLANET_RADIUS_M * span / f64::from(SEGMENTS);
    let curvature = spacing * spacing / (8.0 * PLANET_RADIUS_M);
    // The bounded octave bands contribute less vertical error as the grid resolves them.
    let relief = 0.05 * spacing.min(4_500.0) + 600.0 * (spacing / 85_000.0).min(1.0);
    view.focal_pixels * (curvature + relief) / distance
}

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
    fn covers_cube_seams_with_balanced_leaves() {
        let direction = DVec3::new(1.0, 1.0, 0.007).normalize();
        let cut = select(&View {
            eye_m: direction * (PLANET_RADIUS_M + 300.0),
            forward: -direction,
            focal_pixels: 1000.0,
            half_angle: 0.85,
            target_error_pixels: 1.6,
            maximum_level: 14,
            minimum_level: 1,
            budget: 280,
            refine_at: Some((direction, 14)),
        });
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
