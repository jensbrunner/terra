//! Characterization tests for the canonical derived surface.
//!
//! A canonical query must be a deterministic function of the physical snapshot:
//! two `Landscape` instances over the same snapshot, and the same instance before
//! and after building drawable tiles, must return identical values. Equality here
//! is same-process bit identity; no cross-platform golden float bits are claimed.

use std::{collections::BTreeSet, sync::Arc};

use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M,
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};
use terra_landscape::{Landscape, TileKey, WaterKind, cut::Patch};

const SEED: i32 = 31742;
const FREQUENCY: u32 = 6;

fn snapshot() -> Arc<terra_core::simulation::WorldSnapshot> {
    let mut simulation = Simulation::new(WorldSettings {
        seed: SEED,
        frequency: FREQUENCY,
        ..Default::default()
    })
    .expect("build simulation");
    simulation
        .advance_to(PlanetTime::at_year(500_000), Fidelity::Representative)
        .expect("advance simulation");
    Arc::new(simulation.snapshot())
}

fn sample_directions(world: &terra_core::simulation::WorldSnapshot) -> Vec<DVec3> {
    let mut directions = vec![
        DVec3::X,
        DVec3::Y,
        DVec3::Z,
        DVec3::new(1.0, 1.0, 1.0).normalize(),
    ];
    directions.extend(
        world
            .surface
            .cells()
            .iter()
            .step_by(17)
            .map(|cell| cell.center),
    );
    directions
}

fn assert_same_bits(label: &str, first: f64, second: f64) {
    assert_eq!(
        first.to_bits(),
        second.to_bits(),
        "{label} changed between canonical queries: {first} vs {second}"
    );
}

#[test]
fn canonical_queries_are_stable_across_instances_and_tile_builds() {
    let snapshot = snapshot();
    let first = Landscape::new(Arc::clone(&snapshot));
    let second = Landscape::new(Arc::clone(&snapshot));
    let directions = sample_directions(&snapshot);

    for direction in &directions {
        assert_same_bits("bed_m", first.bed_m(*direction), second.bed_m(*direction));
        assert_same_bits(
            "solid_m",
            first.solid_m(*direction),
            second.solid_m(*direction),
        );
        assert_same_bits(
            "grounded_ice_m",
            first.grounded_ice_m(*direction),
            second.grounded_ice_m(*direction),
        );
        assert_eq!(
            first.water_at(*direction),
            second.water_at(*direction),
            "water_at changed between instances"
        );
    }

    // Building display geometry must not move the canonical surface.
    let key = TileKey::at(snapshot.marker.direction, 4);
    let _ = first.tile(Patch::unstitched(key));
    for direction in &directions {
        assert_same_bits(
            "bed_m after tile",
            first.bed_m(*direction),
            second.bed_m(*direction),
        );
        assert_eq!(
            first.water_at(*direction),
            second.water_at(*direction),
            "water_at changed after building a tile"
        );
    }
}

#[test]
fn ground_and_water_queries_agree_with_the_canonical_heights() {
    let snapshot = snapshot();
    let landscape = Landscape::new(Arc::clone(&snapshot));
    let datum = PLANET_RADIUS_M + snapshot.sea_level_m;
    for direction in sample_directions(&snapshot) {
        let solid = landscape.solid_m(direction);
        let ground = landscape.ground_at(direction);
        let height = ground.position_m.length() - datum;
        assert!(
            (height - solid).abs() < 1e-6,
            "ground height {height} differs from solid {solid} at {direction:?}"
        );
        assert!((ground.position_m.normalize() - direction.normalize()).length() < 1e-12);

        // Water depth is measured from the same canonical solid surface.
        if let Some(water) = landscape.water_at(direction) {
            assert!(
                (water.depth_m - (water.level_m - solid)).abs() < 1e-6,
                "water depth inconsistent with level and solid at {direction:?}"
            );
            if solid <= 0.0 {
                assert_eq!(water.kind, WaterKind::Ocean);
            }
        }
    }
}

#[test]
fn the_deepest_cell_is_ocean_and_the_highest_cell_is_dry() {
    let snapshot = snapshot();
    let landscape = Landscape::new(Arc::clone(&snapshot));
    let cells = snapshot.surface.cells();
    let (deepest, _) = cells
        .iter()
        .enumerate()
        .min_by(|(i, _), (j, _)| snapshot.bed_m[*i].total_cmp(&snapshot.bed_m[*j]))
        .unwrap();
    let (highest, _) = cells
        .iter()
        .enumerate()
        .max_by(|(i, _), (j, _)| snapshot.bed_m[*i].total_cmp(&snapshot.bed_m[*j]))
        .unwrap();
    let deepest = landscape
        .water_at(cells[deepest].center)
        .expect("deep ocean is wet");
    assert_eq!(deepest.kind, WaterKind::Ocean);
    assert!(deepest.depth_m > 1_000.0);
    // The highest cell is above the datum, so it cannot be ocean water; a lake or
    // river may still exist there.
    assert!(
        landscape
            .water_at(cells[highest].center)
            .is_none_or(|water| water.kind != WaterKind::Ocean)
    );
    assert!(landscape.grounded_ice_m(cells[highest].center) >= 0.0);
}

#[test]
fn mixed_land_water_patches_report_a_shore_error() {
    let snapshot = snapshot();
    let landscape = Landscape::new(Arc::clone(&snapshot));
    // One representative key per level-4 tile; level 4 is coarse enough that a
    // coastline crossing a patch is common, and cheap enough to scan.
    let mut keys = BTreeSet::new();
    for cell in snapshot.surface.cells() {
        keys.insert(TileKey::at(cell.center, 4));
    }
    let deviations: Vec<_> = keys
        .iter()
        .map(|&key| (key, landscape.geometric_error(key)))
        .collect();
    let span = std::f64::consts::FRAC_PI_2 * PLANET_RADIUS_M / 16.0;
    let coastal: Vec<_> = deviations
        .iter()
        .filter(|(_, deviation)| deviation.shore_error_m > 0.0)
        .collect();
    assert!(!coastal.is_empty(), "the fixture should have a coast");
    assert!(
        deviations
            .iter()
            .any(|(_, deviation)| deviation.shore_error_m == 0.0),
        "uniform patches must stay at zero"
    );
    for (_, deviation) in coastal {
        assert!((deviation.shore_error_m - 0.20 * span).abs() < 1e-9);
    }
}
