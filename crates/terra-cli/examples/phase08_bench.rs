//! Probe ecology and canonical/drawn ground at the forest site.
//!
//! Reference world: seed 31742, frequency 35, 45 Myr, Representative fidelity.
//! Samples the 0.040994°N, 46.009°E forest site and compares canonical bed,
//! grounded ice, slope and ecology cover with the level-17 drawn tile. Despite
//! the name it measures no timing and compares nothing against legacy fixtures;
//! see `docs/06-cli-and-tools.md` §2.
//!
//! # Modes
//!
//! ```sh
//! cargo run --locked --release -p terra-cli --example phase08_bench -- [MODE]
//! ```
//!
//! - no argument — 51 × 34 grid: east −250..=250 m, north −90..=240 m, 10 m step;
//! - `--walk` — 131-point line at east 3 m, north 5..=70 m, 0.5 m step;
//! - `--scarp` — 51 × 46 transect: east −1250..=1250 m (50 m step), north
//!   140..=1040 m (20 m step);
//! - any other argument panics with `unknown bench probe`.
//!
//! # Output columns
//!
//! CSV on stdout with the header:
//!
//! ```text
//! east_m,north_m,bed_m,slope_deg,ice_m,forest,meadow,grade,wetness,canonical_wet,draw_wet
//! ```
//!
//! - `east_m`/`north_m` — offsets from the site in metres.
//! - `bed_m` — canonical bed relative to the snapshot sea datum.
//! - `slope_deg` — angle between the solid normal and the radial direction.
//! - `ice_m` — solid height above the canonical bed, i.e. reconstructed
//!   grounded ice.
//! - `forest`, `meadow`, `grade`, `wetness` — ecology cover fractions and grade;
//!   all zero when no ecology sample exists.
//! - `canonical_wet` — `true` when the canonical water query returns water.
//! - `draw_wet` — `true` when the unstitched level-17 drawn tile is water.

use std::{collections::HashMap, sync::Arc};

use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M,
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};
use terra_landscape::{Landscape, TileKey, cut::Patch};

fn main() {
    let mut sim = Simulation::new(WorldSettings {
        seed: 31742,
        frequency: 35,
        ..Default::default()
    })
    .unwrap();
    sim.advance_to(PlanetTime::at_year(45_000_000), Fidelity::Representative)
        .unwrap();
    let world = Arc::new(sim.snapshot());
    let datum = PLANET_RADIUS_M + world.sea_level_m;
    let source = Landscape::new(world);
    let (slat, clat) = 0.0409942033_f64.to_radians().sin_cos();
    let (slon, clon) = 46.0090268795_f64.to_radians().sin_cos();
    let center = DVec3::new(clat * clon, clat * slon, slat);
    let east = DVec3::Z.cross(center).normalize();
    let north = center.cross(east);
    let mut tiles = HashMap::new();
    println!(
        "east_m,north_m,bed_m,slope_deg,ice_m,forest,meadow,grade,wetness,canonical_wet,draw_wet"
    );
    let samples: Vec<(f64, f64)> = match std::env::args().nth(1).as_deref() {
        None => (-90..=240)
            .step_by(10)
            .flat_map(|n| {
                (-250..=250)
                    .step_by(10)
                    .map(move |e| (f64::from(e), f64::from(n)))
            })
            .collect(),
        Some("--walk") => (10..=140).map(|n| (3.0, f64::from(n) * 0.5)).collect(),
        Some("--scarp") => (140..=1040)
            .step_by(20)
            .flat_map(|n| {
                (-1250..=1250)
                    .step_by(50)
                    .map(move |e| (f64::from(e), f64::from(n)))
            })
            .collect(),
        Some(arg) => panic!("unknown bench probe {arg}"),
    };
    for (e, n) in samples {
        let p = (center + (east * e + north * n) / PLANET_RADIUS_M).normalize();
        let ground = source.ground_at(p);
        let bed = source.bed_m(p);
        let ice = ground.position_m.length() - datum - bed;
        let slope = ground.normal.dot(p).clamp(-1.0, 1.0).acos().to_degrees();
        let water = source.water_at(p).is_some();
        let key = TileKey::at(p, 17);
        let tile = tiles
            .entry(key)
            .or_insert_with(|| source.tile(Patch::unstitched(key)));
        let drawn = tile
            .hit(p * (datum + 20_000.0), -p, 40_000.0)
            .is_some_and(|hit| hit.is_water);
        let (forest, meadow, grade, wetness) =
            source.ecology_at(p).map_or((0.0, 0.0, 0.0, 0.0), |s| {
                (s.cover.forest, s.cover.herbaceous, s.grade, s.wetness)
            });
        println!(
            "{e},{n},{bed:.4},{slope:.4},{ice:.4},{forest:.5},{meadow:.5},{grade:.5},{wetness:.5},{water},{drawn}"
        );
    }
}
