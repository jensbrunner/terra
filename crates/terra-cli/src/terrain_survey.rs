//! Deterministic 64 km terrain surveys exported by `terra-cli terrain`.
//!
//! The command generates a fresh world (never a checkpoint), advances it to the
//! requested age at Representative fidelity, and samples six landform scenes on
//! a 257 × 257 grid covering a 64 km square at 250 m spacing. Deep explanation:
//! `docs/06-cli-and-tools.md`; output formats: `docs/07-data-formats.md` §3.
//!
//! # Usage
//!
//! ```text
//! terra-cli terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS] [--regional-fields]
//! ```
//!
//! `SEED` defaults to 31742 and `WORLD_AGE_YEARS` to 0. The next argument, if
//! present, must be exactly `--regional-fields`; any later arguments are ignored.
//! The output directory is created if needed. Frequency is always the default 35,
//! and the command cannot load a checkpoint or take `--weather`.
//!
//! # Scenes
//!
//! Each scene selects the land cell with the highest score (ocean cells are
//! never candidates):
//!
//! | Name | Score |
//! | --- | --- |
//! | `mountain` | highest bed |
//! | `coast` | land with an ocean neighbour, closest to 45 m bed |
//! | `wet-hills` | bed in (250, 980) m, maximum annual precipitation |
//! | `arid` | bed > 380 m and \|z\| < 0.63 (≈ \|latitude\| < 39°), minimum precipitation |
//! | `floodplain` | bed < 450 m, maximum river discharge |
//! | `glaciated` | grounded ice > 50 m, maximum ice |
//!
//! A scene with no matching land cell prints `<name>: no matching reference cell`
//! and writes no files for that scene.
//!
//! # Sampling grid
//!
//! The square is centred on the selected direction. East is `Z × center` and
//! north is `center × east`, so row 0 is the northern edge and column 0 the
//! western edge. The step is `64_000 / 256 = 250 m`; offsets are applied in a
//! tangent plane and every direction is re-normalized, so the physical spacing is
//! nominal rather than exact on the sphere.
//!
//! # Outputs
//!
//! For each scene `<name>`:
//!
//! - `<name>.csv` — comment header, then 257 rows × 257 comma-separated
//!   reconstructed bed heights in metres relative to the snapshot sea datum,
//!   with four decimal places.
//! - `<name>.pgm` — 257 × 257 binary P5 hillshade from a fixed light.
//! - with `--regional-fields`:
//!   - `<name>-regional.csv` — one row per sample, columns below;
//!   - `<name>-opposite.pgm` — the same hillshade from the opposite light.
//!
//! # Regional columns
//!
//! ```text
//! x_m,y_m,physical_bed_m,macro_bed_m,regional_bed_m,routing_grade_m,
//! contributing_area_m2,sediment_m,annual_runoff_mm,reach_from,reach_to,potential_storage
//! ```
//!
//! `x_m`/`y_m` are metres from the scene centre (x east, y north).
//! `physical_bed_m` is the authoritative core bed, `macro_bed_m` the
//! geology-conditioned parent and `regional_bed_m` the final reconstructed bed.
//! `routing_grade_m`, `contributing_area_m2`, `sediment_m`, `annual_runoff_mm`
//! are the regional reconstruction and environment values at the sample.
//! `reach_from`/`reach_to`/`potential_storage` (a boolean) are empty when the
//! sample has no regional channel.
//!
//! # Timing output
//!
//! Per scene the command prints centre latitude/longitude and relief, then slope
//! p50/p90. With `--regional-fields` it also prints the number of distinct
//! regional-level domains sampled and the p50/p95/max wall time of the first
//! sample in each such domain (the `regional_sample` call plus its bookkeeping).
//! That timing is diagnostic only; it does not measure landscape construction,
//! tile cuts or I/O.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M,
    simulation::{Fidelity, Simulation, WorldSettings, WorldSnapshot},
    time::PlanetTime,
};
use terra_landscape::{Landscape, REGIONAL_DOMAIN_LEVEL, TileKey, sample_environment};

const SAMPLES: usize = 257;
const WIDTH_M: f64 = 64_000.0;

/// Run `terra-cli terrain` from parsed options.
///
/// Defaults are seed 31742 and year 0. A fresh Representative-climate world is
/// generated for every run; checkpoints are neither read nor written. The module
/// header documents the six scene scores, the 257 × 257 grid, every output file
/// and the regional column schema.
pub fn run(options: crate::arguments::TerrainOptions) -> Result<(), Box<dyn std::error::Error>> {
    let crate::arguments::TerrainOptions {
        directory: folder,
        seed,
        age,
        regional,
    } = options;
    let mut first_samples_ms = Vec::new();
    let mut seen = HashSet::new();
    let mut simulation = Simulation::new(WorldSettings {
        seed,
        ..Default::default()
    })?;
    simulation.advance_to(PlanetTime::at_year(age), Fidelity::Representative)?;
    let snapshot = Arc::new(simulation.snapshot());
    let landscape = Landscape::new(Arc::clone(&snapshot));
    fs::create_dir_all(&folder)?;
    for landform in Landform::SCENES {
        if let Some(direction) = center(&snapshot, landform) {
            let east = DVec3::Z.cross(direction).normalize_or_zero();
            let north = direction.cross(east).normalize_or_zero();
            let name = landform.name();
            let mut fields = regional
                .then(|| File::create(folder.join(format!("{name}-regional.csv"))))
                .transpose()?
                .map(BufWriter::new);
            if let Some(fields) = &mut fields {
                fields.write_all(crate::csv::regional_header().as_bytes())?;
            }
            let mut height = Vec::with_capacity(SAMPLES * SAMPLES);
            let step = WIDTH_M / (SAMPLES - 1) as f64;
            for y in 0..SAMPLES {
                for x in 0..SAMPLES {
                    let sx = x as f64 * step - WIDTH_M / 2.0;
                    let sy = WIDTH_M / 2.0 - y as f64 * step;
                    let p = (direction + (sx * east + sy * north) / PLANET_RADIUS_M).normalize();
                    let start = Instant::now();
                    let sample = landscape.regional_sample(p);
                    height.push(sample.bed_m);
                    if let Some(fields) = &mut fields {
                        if seen.insert(TileKey::at(p, REGIONAL_DOMAIN_LEVEL)) {
                            first_samples_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                        }
                        let parent = landscape.macro_terrain().sample(p, step);
                        let (environment, _) = sample_environment(&snapshot, p).unwrap();
                        write!(
                            fields,
                            "{sx:.1},{sy:.1},{:.4},{:.4},{:.4},{:.4},{:.3},{:.4},{:.3},",
                            parent.physical_bed_m,
                            parent.bed_m,
                            sample.bed_m,
                            sample.routing_grade_m,
                            sample.contributing_area_m2,
                            sample.sediment_m,
                            environment.annual_runoff_mm
                        )?;
                        if let Some(c) = sample.channel {
                            writeln!(
                                fields,
                                "{},{},{}",
                                c.reach.from, c.reach.to, c.potential_storage
                            )?;
                        } else {
                            writeln!(fields, ",,")?;
                        }
                    }
                }
            }
            if let Some(fields) = &mut fields {
                fields.flush()?;
            }
            let mut grid = BufWriter::new(File::create(folder.join(format!("{name}.csv")))?);
            writeln!(
                grid,
                "# {name}, seed {seed}, year {age}, 64 km square, 250 m spacing, bed relative to sea in metres"
            )?;
            for row in height.chunks(SAMPLES) {
                for (x, value) in row.iter().enumerate() {
                    if x > 0 {
                        write!(grid, ",")?;
                    }
                    write!(grid, "{value:.4}")?;
                }
                writeln!(grid)?;
            }
            let (low, high) = height
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &h| {
                    (a.min(h), b.max(h))
                });
            println!(
                "{name}: latitude {:.3}°, longitude {:.3}°, relief {:.1} m",
                direction.z.asin().to_degrees(),
                direction.y.atan2(direction.x).to_degrees(),
                high - low
            );
            save_hillshade(
                folder.join(format!("{name}.pgm")),
                &height,
                step,
                DVec3::new(-0.5, 0.5, 0.6),
                true,
            )?;
            if regional {
                save_hillshade(
                    folder.join(format!("{name}-opposite.pgm")),
                    &height,
                    step,
                    DVec3::new(0.5, -0.5, 0.6),
                    false,
                )?;
            }
        } else {
            println!("{}: no matching reference cell", landform.name());
        }
    }
    if !first_samples_ms.is_empty() {
        first_samples_ms.sort_by(f64::total_cmp);
        let n = first_samples_ms.len();
        println!(
            "First sample per geographic domain: {n}, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
            first_samples_ms[n / 2],
            first_samples_ms[n * 95 / 100],
            first_samples_ms[n - 1],
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Landform {
    Mountain,
    Coast,
    WetHills,
    Arid,
    Floodplain,
    Glacier,
}
impl Landform {
    const SCENES: [Self; 6] = [
        Self::Mountain,
        Self::Coast,
        Self::WetHills,
        Self::Arid,
        Self::Floodplain,
        Self::Glacier,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Mountain => "mountain",
            Self::Coast => "coast",
            Self::WetHills => "wet-hills",
            Self::Arid => "arid",
            Self::Floodplain => "floodplain",
            Self::Glacier => "glaciated",
        }
    }
}

fn center(world: &WorldSnapshot, view: Landform) -> Option<DVec3> {
    world
        .surface
        .cells()
        .iter()
        .enumerate()
        .filter_map(|(i, cell)| {
            let bed = world.bed_m[i];
            let climate = world.climate[i];
            let coast = cell
                .edge_neighbors()
                .iter()
                .any(|&j| world.bed_m[j as usize] < 0.0);
            if bed < 0.0 {
                return None;
            }
            let metrics = match view {
                Landform::Mountain => Some(bed),
                Landform::Coast => coast.then_some(-(bed - 45.0).abs()),
                Landform::WetHills => {
                    (bed > 250.0 && bed < 980.0).then_some(climate.annual_precipitation_mm)
                }
                Landform::Arid => (bed > 380.0 && cell.center.z.abs() < 0.63)
                    .then_some(-climate.annual_precipitation_mm),
                Landform::Floodplain => (bed < 450.0).then_some(climate.river_discharge_m3_s),
                Landform::Glacier => {
                    (climate.grounded_ice_m > 50.0).then_some(climate.grounded_ice_m)
                }
            };
            metrics.map(|score| (score, cell.center))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, center)| center)
}

fn save_hillshade(
    path: PathBuf,
    bed: &[f64],
    step: f64,
    sun: DVec3,
    print_stats: bool,
) -> io::Result<()> {
    let sun = sun.normalize();
    let mut output = BufWriter::new(File::create(path)?);
    writeln!(output, "P5\n{SAMPLES} {SAMPLES}\n255")?;
    let mut slopes = Vec::with_capacity(bed.len());
    for y in 0..SAMPLES {
        for x in 0..SAMPLES {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(SAMPLES - 1));
            let (t, b) = (y.saturating_sub(1), (y + 1).min(SAMPLES - 1));
            let dx = (bed[y * SAMPLES + r] - bed[y * SAMPLES + l]) / ((r - l) as f64 * step);
            let dy = (bed[t * SAMPLES + x] - bed[b * SAMPLES + x]) / ((b - t) as f64 * step);
            let normal = DVec3::new(-dx, -dy, 1.0).normalize();
            slopes.push(dx.hypot(dy).atan().to_degrees());
            let light = (0.18 + 0.82 * normal.dot(sun).max(0.0)).powf(0.85);
            output.write_all(&[(255.0 * light) as u8])?;
        }
    }
    if print_stats {
        slopes.sort_by(f64::total_cmp);
        println!(
            "  slope p50 {:.2}°, p90 {:.2}°",
            slopes[slopes.len() / 2],
            slopes[slopes.len() * 9 / 10]
        );
    }
    output.flush()
}
