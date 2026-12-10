//! Typed argument parsing for the headless command line.
//!
//! `main` dispatches the subcommand and these parsers translate the remaining
//! tokens into options. Error text and precedence match the former inline parsing:
//! value flags consume the next token, `--weather` takes none, unknown options and
//! missing values are `InvalidInput`, and later repetitions of a value flag win.
//!
//! See `docs/06-cli-and-tools.md`.

use std::{io, path::PathBuf};

use terra_core::simulation::{Fidelity, WorldSettings};

/// Parsed `terra-cli simulate` invocation.
#[derive(Debug)]
pub struct SimulateOptions {
    pub settings: WorldSettings,
    pub years: u64,
    pub warmup: u64,
    pub load: Option<PathBuf>,
    pub save: Option<PathBuf>,
    pub reference: Option<PathBuf>,
    pub fidelity: Fidelity,
    /// Whether `--seed` or `--frequency` was supplied; rejected with `--load`.
    pub has_seed_or_frequency: bool,
}

/// Parse `simulate` flags after the subcommand.
pub fn parse_simulate(
    mut args: impl Iterator<Item = String>,
) -> Result<SimulateOptions, Box<dyn std::error::Error>> {
    let bad = |reason| io::Error::new(io::ErrorKind::InvalidInput, reason);
    let mut options = SimulateOptions {
        settings: WorldSettings::default(),
        years: 0,
        warmup: 0,
        load: None,
        save: None,
        reference: None,
        fidelity: Fidelity::Representative,
        has_seed_or_frequency: false,
    };
    while let Some(key) = args.next() {
        if key == "--weather" {
            options.fidelity = Fidelity::Weather;
            continue;
        }
        let value = args.next().ok_or_else(|| bad("missing argument value"))?;
        match key.as_str() {
            "--seed" => {
                options.settings.seed = value.parse()?;
                options.has_seed_or_frequency = true;
            }
            "--frequency" => {
                options.settings.frequency = value.parse()?;
                options.has_seed_or_frequency = true;
            }
            "--years" => options.years = value.parse()?,
            "--warmup-years" => options.warmup = value.parse()?,
            "--load" => options.load = Some(PathBuf::from(value)),
            "--save" => options.save = Some(PathBuf::from(value)),
            "--reference" => options.reference = Some(PathBuf::from(value)),
            _ => return Err(bad("unknown option").into()),
        }
    }
    Ok(options)
}

/// Parsed `terra-cli terrain` invocation.
#[derive(Debug, PartialEq, Eq)]
pub struct TerrainOptions {
    pub directory: PathBuf,
    pub seed: i32,
    pub age: u64,
    pub regional: bool,
}

/// Parse `terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS] [--regional-fields]`.
///
/// Anything after the optional `--regional-fields` token is ignored, matching the
/// documented command shape.
pub fn parse_terrain(
    mut args: impl Iterator<Item = String>,
) -> Result<TerrainOptions, Box<dyn std::error::Error>> {
    let directory = PathBuf::from(args.next().ok_or("survey output directory required")?);
    let seed = args.next().unwrap_or_else(|| "31742".into()).parse()?;
    let age = args.next().unwrap_or_else(|| "0".into()).parse()?;
    let regional = match args.next().as_deref() {
        Some("--regional-fields") => true,
        None => false,
        _ => return Err("expected --regional-fields".into()),
    };
    Ok(TerrainOptions {
        directory,
        seed,
        age,
        regional,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_simulate(tokens: &[&str]) -> Result<SimulateOptions, Box<dyn std::error::Error>> {
        super::parse_simulate(tokens.iter().map(|token| (*token).to_owned()))
    }

    fn parse_terrain(tokens: &[&str]) -> Result<TerrainOptions, Box<dyn std::error::Error>> {
        super::parse_terrain(tokens.iter().map(|token| (*token).to_owned()))
    }

    #[test]
    fn simulate_defaults_are_the_reference_world_and_representative_climate() {
        let options = parse_simulate(&[]).unwrap();
        assert_eq!(options.settings.seed, 31742);
        assert_eq!(options.settings.frequency, 35);
        assert_eq!(options.years, 0);
        assert_eq!(options.warmup, 0);
        assert_eq!(options.fidelity, Fidelity::Representative);
        assert!(!options.has_seed_or_frequency);
        assert!(options.load.is_none() && options.save.is_none() && options.reference.is_none());
    }

    #[test]
    fn simulate_value_flags_are_typed_and_last_repetition_wins() {
        let options = parse_simulate(&[
            "--seed",
            "1",
            "--seed",
            "-7",
            "--frequency",
            "8",
            "--years",
            "1000",
            "--warmup-years",
            "10",
            "--load",
            "in.ckpt",
            "--save",
            "out.ckpt",
            "--reference",
            "ref.csv",
            "--weather",
        ])
        .unwrap();
        assert_eq!(options.settings.seed, -7);
        assert_eq!(options.settings.frequency, 8);
        assert_eq!(options.years, 1000);
        assert_eq!(options.warmup, 10);
        assert_eq!(
            options.load.as_deref(),
            Some(std::path::Path::new("in.ckpt"))
        );
        assert_eq!(
            options.save.as_deref(),
            Some(std::path::Path::new("out.ckpt"))
        );
        assert_eq!(
            options.reference.as_deref(),
            Some(std::path::Path::new("ref.csv"))
        );
        assert_eq!(options.fidelity, Fidelity::Weather);
        assert!(options.has_seed_or_frequency);
    }

    #[test]
    fn simulate_rejects_unknown_options_missing_values_and_bad_numbers() {
        assert_eq!(
            parse_simulate(&["--bogus", "1"]).unwrap_err().to_string(),
            "unknown option"
        );
        assert_eq!(
            parse_simulate(&["--seed"]).unwrap_err().to_string(),
            "missing argument value"
        );
        assert!(parse_simulate(&["--frequency", "wide"]).is_err());
        assert!(parse_simulate(&["--years", "-1"]).is_err());
    }

    #[test]
    fn terrain_defaults_and_optional_schema() {
        let options = parse_terrain(&["out"]).unwrap();
        assert_eq!(options.directory, PathBuf::from("out"));
        assert_eq!(options.seed, 31742);
        assert_eq!(options.age, 0);
        assert!(!options.regional);

        let options =
            parse_terrain(&["out", "42", "5000000", "--regional-fields", "ignored"]).unwrap();
        assert_eq!(options.seed, 42);
        assert_eq!(options.age, 5_000_000);
        assert!(options.regional);
    }

    #[test]
    fn terrain_rejects_missing_directory_bad_numbers_and_unknown_trailing_flag() {
        assert_eq!(
            parse_terrain(&[]).unwrap_err().to_string(),
            "survey output directory required"
        );
        assert!(parse_terrain(&["out", "seed"]).is_err());
        assert_eq!(
            parse_terrain(&["out", "1", "2", "--other"])
                .unwrap_err()
                .to_string(),
            "expected --regional-fields"
        );
    }
}
