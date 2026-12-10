//! Longitudinal diagnosis of one canonical macro reach.
//!
//! Generates the reference world (seed 31742, frequency 35) and advances it to
//! 45 Myr at Representative fidelity, then samples shared reach `22365` at 401
//! stations and 13 cross-section offsets. It exists to explain “canonical water
//! exists but the drawn mesh is dry” failures by comparing canonical water with
//! unstitched level 9–12 tile hit tests. See `docs/06-cli-and-tools.md` §2.
//!
//! # Usage
//!
//! ```sh
//! cargo run --locked --release -p terra-cli --example phase07_water -- [--mouth]
//! ```
//!
//! Without `--mouth` the stations span the whole reach (`t = 0..=1`); with
//! `--mouth` they are compressed into the last 0.5 % (`t = 0.995..=1`) to inspect
//! the outlet. Any other argument is ignored; the example only tests for
//! `--mouth`.
//!
//! # Output
//!
//! One diagnostic line on stderr with physical ocean area and volume, the
//! lake-depth integral and total water. Then a CSV header and 401 × 13 rows on
//! stdout:
//!
//! ```text
//! t,offset_m,lat,lon,domain,bed_m,solid_m,grade_m,water_m,from,to,basin,storage,draw9,draw10,draw11,draw12
//! ```
//!
//! - `t` — fraction along the reach; `offset_m` — cross-stream offset in metres.
//! - `lat`/`lon` — degrees; `domain` — debug form of the regional `TileKey`.
//! - `bed_m`, `solid_m`, `grade_m` — reconstructed bed, solid surface and routing
//!   grade in metres relative to the snapshot sea datum.
//! - `water_m` — canonical water surface in metres, or `NaN` when dry.
//! - `from`, `to` — reach cell IDs (0 when there is no channel); `basin` — basin
//!   ID (0 when none); `storage` — `true`/`false` potential-storage flag.
//! - `draw9`..`draw12` — `1` when an unstitched tile at that level reports water
//!   at the sample, otherwise `0`.
//!
//! Every tap is printed even when the sample has no channel; rows are not
//! clamped, sorted or filtered.

use std::{collections::HashMap, sync::Arc};

use terra_core::{
    PLANET_RADIUS_M,
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};
use terra_landscape::{Landscape, REGIONAL_DOMAIN_LEVEL, Reach, TileKey, cut::Patch};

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
    let mut physical_area = 0.0;
    let mut lake_volume = 0.0;
    for (i, cell) in world.surface.cells().iter().enumerate() {
        if world.bed_m[i] < 0.0 {
            physical_area += cell.area_m2;
        }
        lake_volume += world.climate[i].lake_depth_m * cell.area_m2;
    }
    eprintln!(
        "physical ocean area {physical_area:.0} m², ocean {:.0} m³, lake depth integral {lake_volume:.0} m³, total water {:.0} m³",
        world.ocean_m3, world.water_m3
    );
    let landscape = Landscape::new(world);
    let reach = landscape.macro_terrain().reach_from(22365).unwrap();
    let mouth = std::env::args().any(|arg| arg == "--mouth");
    let mut tiles = HashMap::new();
    println!(
        "t,offset_m,lat,lon,domain,bed_m,solid_m,grade_m,water_m,from,to,basin,storage,draw9,draw10,draw11,draw12"
    );
    for i in 0..=400 {
        let fraction = f64::from(i) / 400.0;
        let t = if mouth {
            0.995 + fraction * 0.005
        } else {
            fraction
        };
        let center = center_at(&reach, t);
        let across = center
            .cross(
                center_at(&reach, (t + 0.00001).min(1.0))
                    - center_at(&reach, (t - 0.00001).max(0.0)),
            )
            .normalize();
        for offset in [
            -120.0, -75.0, -50.0, -35.0, -20.0, -10.0, 0.0, 10.0, 20.0, 35.0, 50.0, 75.0, 120.0,
        ] {
            let p = (center + offset / PLANET_RADIUS_M * across).normalize();
            let s = landscape.regional_sample(p);
            let solid = landscape.solid_m(p);
            let water = landscape.water_m(p).unwrap_or(f64::NAN);
            let (from, to, basin, storage) = s.channel.map_or((0, 0, 0, false), |c| {
                (c.reach.from, c.reach.to, c.basin.0, c.potential_storage)
            });
            print!(
                "{t:.5},{offset},{:.9},{:.9},\"{:?}\",{:.4},{solid:.4},{:.4},{water:.4},{from},{to},{basin},{storage}",
                p.z.asin().to_degrees(),
                p.y.atan2(p.x).to_degrees(),
                TileKey::at(p, REGIONAL_DOMAIN_LEVEL),
                s.bed_m,
                s.routing_grade_m
            );
            for level in 9..=12 {
                let key = TileKey::at(p, level);
                let tile = tiles
                    .entry(key)
                    .or_insert_with(|| landscape.tile(Patch::unstitched(key)));
                let hit = tile.hit_surface(p * (datum + 20_000.0), -p, 50_000.0, true);
                print!(",{}", u8::from(hit.is_some_and(|h| h.is_water)));
            }
            println!();
        }
    }
}

fn center_at(reach: &Reach, t: f64) -> glam::DVec3 {
    terra_landscape::channel_direction(reach, t)
}
