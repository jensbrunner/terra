use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::PathBuf,
    sync::Arc,
};

use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M,
    simulation::{Fidelity, Simulation, WorldSettings, WorldSnapshot},
    time::PlanetTime,
};
use terra_landscape::Landscape;

const SAMPLES: usize = 257;
const WIDTH_M: f64 = 64_000.0;

pub fn run(mut arguments: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(arguments.next().ok_or("survey output directory required")?);
    let seed = arguments.next().unwrap_or_else(|| "31742".into()).parse()?;
    let age = arguments.next().unwrap_or_else(|| "0".into()).parse()?;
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
            let mut height = Vec::with_capacity(SAMPLES * SAMPLES);
            let step = WIDTH_M / (SAMPLES - 1) as f64;
            for y in 0..SAMPLES {
                for x in 0..SAMPLES {
                    let sx = x as f64 * step - WIDTH_M / 2.0;
                    let sy = WIDTH_M / 2.0 - y as f64 * step;
                    height.push(landscape.bed_m(
                        (direction + (sx * east + sy * north) / PLANET_RADIUS_M).normalize(),
                    ));
                }
            }
            let name = landform.name();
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
            save_hillshade(folder.join(format!("{name}.pgm")), &height, step)?;
        } else {
            println!("{}: no matching reference cell", landform.name());
        }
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

fn save_hillshade(path: PathBuf, bed: &[f64], step: f64) -> io::Result<()> {
    let sun = DVec3::new(-0.5, 0.5, 0.6).normalize();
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
    slopes.sort_by(f64::total_cmp);
    println!(
        "  slope p50 {:.2}°, p90 {:.2}°",
        slopes[slopes.len() / 2],
        slopes[slopes.len() * 9 / 10]
    );
    output.flush()
}
