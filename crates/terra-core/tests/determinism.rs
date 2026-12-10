//! Characterization tests for the deterministic physical trajectory.
//!
//! These are fingerprints, not golden cross-platform float bits: every equality
//! below compares two runs produced by the same binary and platform. Cross-seed
//! and cross-frequency claims only require the values to differ. A single small
//! world keeps the suite cheap; the large scientific fixtures remain the
//! acceptance measurements.

use terra_core::{
    simulation::{Fidelity, Simulation, WorldSettings, WorldSnapshot},
    time::PlanetTime,
};

const SEED: i32 = 31742;
const FREQUENCY: u32 = 5;
const ONE_STEP_YEARS: u64 = 500_000;

/// Stable scalars that change when the physical trajectory changes.
#[derive(Debug, PartialEq)]
struct Fingerprint {
    years: u64,
    millis_of_year: u64,
    geography_revision: u64,
    cells: usize,
    seed: i32,
    frequency: u32,
    bed_sum: f64,
    bed_abs_sum: f64,
    bed_min: f64,
    bed_max: f64,
    temperature_sum: f64,
    precipitation_sum: f64,
    ice_sum: f64,
    sea_level_m: f64,
    ocean_m3: f64,
    water_m3: f64,
    carbon_ppm: f64,
}

fn fingerprint(world: &WorldSnapshot) -> Fingerprint {
    let mut bed_min = f64::INFINITY;
    let mut bed_max = f64::NEG_INFINITY;
    let (mut bed_sum, mut bed_abs_sum) = (0.0, 0.0);
    for &height in world.bed_m.iter() {
        bed_sum += height;
        bed_abs_sum += height.abs();
        bed_min = bed_min.min(height);
        bed_max = bed_max.max(height);
    }
    Fingerprint {
        years: world.time.years(),
        millis_of_year: world.time.millis_of_year(),
        geography_revision: world.geography_revision,
        cells: world.surface.cells().len(),
        seed: world.settings.seed,
        frequency: world.settings.frequency,
        bed_sum,
        bed_abs_sum,
        bed_min,
        bed_max,
        temperature_sum: world
            .climate
            .iter()
            .map(|cell| cell.annual_temperature_c)
            .sum(),
        precipitation_sum: world
            .climate
            .iter()
            .map(|cell| cell.annual_precipitation_mm)
            .sum(),
        ice_sum: world.climate.iter().map(|cell| cell.grounded_ice_m).sum(),
        sea_level_m: world.sea_level_m,
        ocean_m3: world.ocean_m3,
        water_m3: world.water_m3,
        carbon_ppm: world.carbon_ppm,
    }
}

fn world(seed: i32, frequency: u32, years: u64, fidelity: Fidelity) -> WorldSnapshot {
    let mut simulation = Simulation::new(WorldSettings {
        seed,
        frequency,
        ..Default::default()
    })
    .expect("build simulation");
    simulation
        .advance_to(PlanetTime::at_year(years), fidelity)
        .expect("advance simulation");
    simulation.snapshot()
}

#[test]
fn same_seed_frequency_and_history_reproduce_every_fingerprint_field() {
    let first = world(SEED, FREQUENCY, ONE_STEP_YEARS, Fidelity::Representative);
    let second = world(SEED, FREQUENCY, ONE_STEP_YEARS, Fidelity::Representative);
    assert_eq!(fingerprint(&first), fingerprint(&second));
    assert_eq!(first.bed_m.as_ref(), second.bed_m.as_ref());
    assert_eq!(first.time, second.time);
    assert_eq!(first.geography_revision, second.geography_revision);
}

#[test]
fn seed_and_frequency_select_different_worlds() {
    let base = world(SEED, FREQUENCY, 0, Fidelity::Representative);
    let different_seed = world(SEED + 1, FREQUENCY, 0, Fidelity::Representative);
    let different_frequency = world(SEED, FREQUENCY + 1, 0, Fidelity::Representative);
    assert_ne!(
        fingerprint(&base).bed_abs_sum,
        fingerprint(&different_seed).bed_abs_sum
    );
    assert_ne!(
        fingerprint(&base).cells,
        fingerprint(&different_frequency).cells
    );
    assert_ne!(
        fingerprint(&base).bed_abs_sum,
        fingerprint(&different_frequency).bed_abs_sum
    );
}

#[test]
fn time_advances_the_geology_tick_by_one_step() {
    let initial = world(SEED, FREQUENCY, 0, Fidelity::Representative);
    let advanced = world(SEED, FREQUENCY, ONE_STEP_YEARS, Fidelity::Representative);
    assert_eq!(initial.time.years(), 0);
    assert_eq!(advanced.time.years(), ONE_STEP_YEARS);
    assert_eq!(initial.geography_revision, 0);
    assert!(advanced.geography_revision > initial.geography_revision);
    assert_ne!(fingerprint(&initial), fingerprint(&advanced));
}

#[test]
fn fidelity_changes_weather_sampling_not_the_physical_bed_or_clock() {
    // One weather interval is enough to step `Weather` without paying for
    // geological-scale weather integration. Geography is unchanged either way.
    let target = PlanetTime::new(0, terra_core::time::MILLIS_PER_YEAR / 60).unwrap();
    let advance = |fidelity| {
        let mut simulation = Simulation::new(WorldSettings {
            seed: SEED,
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        simulation.advance_to(target, fidelity).unwrap();
        simulation.snapshot()
    };
    let representative = advance(Fidelity::Representative);
    let weather = advance(Fidelity::Weather);
    assert_eq!(representative.time, weather.time);
    assert_eq!(
        representative.geography_revision,
        weather.geography_revision
    );
    assert_eq!(representative.bed_m.as_ref(), weather.bed_m.as_ref());
    assert_eq!(representative.sea_level_m, weather.sea_level_m);
}
