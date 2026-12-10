//! Headless command surface for Terra.
//!
//! This binary is the scientific and automation entrypoint. It opens no window
//! and depends only on `terra-core`, `terra-landscape` and `glam`, so it shares
//! the same physical simulation as the desktop app without any rendering code.
//! Deep explanation: `docs/06-cli-and-tools.md`; file formats:
//! `docs/07-data-formats.md`.
//!
//! # Subcommands
//!
//! ```text
//! terra-cli simulate [--seed N] [--frequency N] [--years N] [--warmup-years N]
//!                    [--load PATH] [--save PATH] [--reference CSV] [--weather]
//! terra-cli terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS] [--regional-fields]
//! terra-cli --help
//! ```
//!
//! `--help` and `-h` as the first argument print the usage block and exit
//! successfully. Any other first argument that is not `simulate` or `terrain` is
//! an error. Errors print to stderr followed by the usage block and exit with
//! `ExitCode::FAILURE`. There is no JSON or other machine-readable error channel.
//!
//! # `simulate` flags
//!
//! - `--seed N` — signed 32-bit seed. Default 31742.
//! - `--frequency N` — icosphere frequency. Default 35 (24,500 cells).
//! - `--years N` — years to advance after warm-up. Default 0.
//! - `--warmup-years N` — untimed advance before the measured interval.
//! - `--load PATH` — load a version-1 checkpoint instead of generating a world.
//! - `--save PATH` — save the final world after advancing.
//! - `--reference CSV` — compare the final snapshot with a legacy Kotlin
//!   fixture; see `reference::compare` for the schema and reported metrics.
//! - `--weather` — use 60-step weather fidelity instead of representative
//!   seasons. This flag takes no value; every other flag consumes one.
//!
//! Durations are elapsed years relative to the newly generated or loaded world.
//! Warm-up is advanced before the timer starts, so the printed rate covers only
//! warm-up end → target. `--seed` and `--frequency` are rejected together with
//! `--load` because the checkpoint owns them; target-time and duration overflow
//! are errors.
//!
//! # `simulate` output
//!
//! The summary is human-readable stdout, not JSON/CSV:
//!
//! ```text
//! <PlanetTime display>
//! Seed <seed> · frequency <frequency> · <cells> cells · <steps> geological steps
//! Land <pct>% · sea datum <m> m · mean temperature <t> °C · CO₂ <ppm> ppm
//! Advanced <years> years in <s> s (<rate> Myr/s)
//! ```
//!
//! The last line is printed only when `--years` is non-zero. Land fraction and
//! mean annual temperature are area-weighted over the whole sphere; the
//! geological-step count is the snapshot's geology tick. `--reference` appends
//! its comparison after the summary.
//!
//! # `terrain`
//!
//! `terrain` always generates a fresh world at the requested seed and age,
//! advances it at Representative fidelity and cannot load a checkpoint or take
//! `--weather`. It delegates to `terrain_survey::run`, which documents the
//! scenes, sampling grid and output files.

mod arguments;
mod csv;
mod reference;
mod terrain_survey;

use std::{io, process::ExitCode, time::Instant};

use terra_core::{mesh::SURFACE_AREA_M2, simulation::Simulation, time::PlanetTime};

const USAGE: &str = "terra-cli simulate [--seed N] [--frequency N] [--years N] [--warmup-years N]
                   [--load PATH] [--save PATH] [--reference CSV] [--weather]
Years and warm-up are elapsed relative to the newly generated or loaded world.
Representative seasonal climate is used unless --weather is supplied.
terra-cli terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS] [--regional-fields]";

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
        return terrain_survey::run(arguments::parse_terrain(args)?);
    }
    if subcommand != "simulate" {
        return Err(bad("unknown subcommand").into());
    }
    let arguments::SimulateOptions {
        settings,
        years,
        warmup,
        load,
        save,
        reference,
        fidelity,
        has_seed_or_frequency,
    } = arguments::parse_simulate(args)?;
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
