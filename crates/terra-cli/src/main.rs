mod reference;
mod terrain_survey;

use std::{io, path::PathBuf, process::ExitCode, time::Instant};

use terra_core::{
    mesh::SURFACE_AREA_M2,
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};

const USAGE: &str = "terra-cli simulate [--seed N] [--frequency N] [--years N] [--warmup-years N]
                   [--load PATH] [--save PATH] [--reference CSV] [--weather]
Years and warm-up are elapsed relative to the newly generated or loaded world.
Representative seasonal climate is used unless --weather is supplied.
terra-cli terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS]";

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("{error}\n{USAGE}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let bad = |reason| io::Error::new(io::ErrorKind::InvalidInput, reason);
    let mut args = std::env::args().skip(1);
    let subcommand = args.next().unwrap_or_else(|| "--help".into());
    if subcommand == "--help" || subcommand == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    if subcommand == "terrain" {
        return terrain_survey::run(args);
    }
    if subcommand != "simulate" {
        return Err(bad("unknown subcommand").into());
    }
    let mut settings = WorldSettings::default();
    let mut years = 0_u64;
    let mut warmup = 0_u64;
    let mut load = None;
    let mut save = None;
    let mut reference = None;
    let mut fidelity = Fidelity::Representative;
    let mut has_seed_or_frequency = false;
    while let Some(key) = args.next() {
        if key == "--weather" {
            fidelity = Fidelity::Weather;
            continue;
        }
        let value = args.next().ok_or_else(|| bad("missing argument value"))?;
        match key.as_str() {
            "--seed" => {
                settings.seed = value.parse()?;
                has_seed_or_frequency = true;
            }
            "--frequency" => {
                settings.frequency = value.parse()?;
                has_seed_or_frequency = true;
            }
            "--years" => years = value.parse()?,
            "--warmup-years" => warmup = value.parse()?,
            "--load" => load = Some(PathBuf::from(value)),
            "--save" => save = Some(PathBuf::from(value)),
            "--reference" => reference = Some(PathBuf::from(value)),
            _ => return Err(bad("unknown option").into()),
        }
    }
    let mut simulation = if let Some(path) = load {
        if has_seed_or_frequency {
            return Err(bad("seed and frequency must come from the loaded world").into());
        }
        Simulation::load(&path)?
    } else {
        Simulation::new(settings)?
    };
    let time = simulation.time();
    let at = |additional_years: u64| -> io::Result<_> {
        let year = time
            .years()
            .checked_add(additional_years)
            .ok_or_else(|| bad("target time overflows"))?;
        PlanetTime::new(year, time.millis_of_year()).ok_or_else(|| bad("invalid subyear"))
    };
    let target = at(warmup
        .checked_add(years)
        .ok_or_else(|| bad("duration overflows"))?)?;
    simulation.advance_to(at(warmup)?, fidelity)?;
    let start = Instant::now();
    simulation.advance_to(target, fidelity)?;
    let elapsed = start.elapsed().as_secs_f64();
    if let Some(path) = save {
        simulation.save(&path)?;
    }
    let state = simulation.snapshot();
    let area = state
        .surface
        .cells()
        .iter()
        .zip(state.bed_m.iter())
        .filter(|&(_, &h)| h >= 0.0)
        .map(|(cell, _)| cell.area_m2)
        .sum::<f64>();
    let mean_temperature = state
        .surface
        .cells()
        .iter()
        .zip(state.climate.iter())
        .map(|(cell, climate)| climate.annual_temperature_c * cell.area_m2 / SURFACE_AREA_M2)
        .sum::<f64>();
    println!("{}", state.time);
    println!(
        "Seed {} · frequency {} · {} cells · {} geological steps",
        state.settings.seed,
        state.settings.frequency,
        state.surface.cells().len(),
        state.geography_revision
    );
    println!(
        "Land {:.2}% · sea datum {:.3} m · mean temperature {:.2} °C · CO₂ {:.1} ppm",
        100.0 * area / SURFACE_AREA_M2,
        state.sea_level_m,
        mean_temperature,
        state.carbon_ppm
    );
    if years > 0 {
        println!(
            "Advanced {years} years in {elapsed:.3} s ({:.4} Myr/s)",
            years as f64 / elapsed / 1e6
        );
    }
    if let Some(file) = reference {
        reference::compare(&state, &file)?;
    }
    Ok(())
}
