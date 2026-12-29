//! How fast does the simulation run? Prints seconds per step at a few ages and grid sizes.
use std::time::Instant;
use terra_core::{
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};

fn main() {
    let frequency = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(35);
    let steps: u64 = std::env::args()
        .nth(2)
        .and_then(|a| a.parse().ok())
        .unwrap_or(60);
    let mut world = Simulation::new(WorldSettings {
        seed: 31742,
        frequency,
        ..Default::default()
    })
    .expect("world");
    let step = world.geological_step_years();
    let began = Instant::now();
    let mut worst = 0.0_f64;
    for k in 1..=steps {
        let s = Instant::now();
        world
            .advance_to(PlanetTime::at_year(k * step), Fidelity::Representative)
            .expect("advance");
        worst = worst.max(s.elapsed().as_secs_f64());
    }
    let t = began.elapsed().as_secs_f64();
    println!(
        "grid {frequency}: {} cells, step {step} years, {:.0} ms a step (worst {:.0}), {:.2} million years a second",
        world.snapshot().bed_m.len(),
        t / steps as f64 * 1e3,
        worst * 1e3,
        steps as f64 * step as f64 / 1e6 / t
    );
}
