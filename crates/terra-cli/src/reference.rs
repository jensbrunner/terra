use std::{
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
};

use terra_core::{mesh::SURFACE_AREA_M2, simulation::WorldSnapshot};

/// Compare with the per-cell CSV produced by the archived Kotlin physics.
pub fn compare(snapshot: &WorldSnapshot, file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    let mut lines = BufReader::new(File::open(file)?).lines();
    let header = lines
        .next()
        .transpose()?
        .ok_or_else(|| invalid("empty reference fixture"))?;
    let required = [
        format!("seed={}", snapshot.settings.seed),
        format!("frequency={}", snapshot.settings.frequency),
        format!("years={}", snapshot.time.years()),
    ];
    if snapshot.time.millis_of_year() != 0
        || required.iter().any(|r| !header.split(' ').any(|s| s == r))
    {
        return Err(invalid("reference seed, frequency or time differs").into());
    }
    let mut metrics = [Metric::default(); 7];
    let mut count = 0;
    let mut plate_agreement = 0.0;
    let mut routing_agreement = 0.0;
    let mut reference_land = 0.0;
    for row in lines.skip(2) {
        let row = row?;
        let fields: Vec<_> = row.split(',').collect();
        if count >= snapshot.surface.cells().len()
            || fields.len() != 29
            || fields[0].parse::<usize>()? != count
        {
            return Err(invalid("invalid CSV row or cell order").into());
        }
        let index = count;
        count += 1;
        let area = snapshot.surface.cells()[index].area_m2 / SURFACE_AREA_M2;
        let c = &snapshot.climate[index];
        for (metric, value, field) in [
            (0, snapshot.bed_m[index], 13),
            (1, c.annual_temperature_c, 20),
            (2, c.annual_precipitation_mm, 21),
            (3, c.grounded_ice_m, 22),
            (4, c.annual_runoff_mm, 23),
            (5, c.tree_fraction, 27),
            (6, c.soil_water_mm, 26),
        ] {
            let reference = fields[field].parse::<f64>()?;
            metrics[metric].add(value, reference, area);
        }
        if !fields[14].parse::<bool>()? {
            reference_land += area;
        }
        if fields[15].parse::<u32>()? == snapshot.geology[index].plate_id {
            plate_agreement += area;
        }
        let target = snapshot.drainage.receiver[index].map_or(-1, |i| i as i32);
        if fields[24].parse::<i32>()? == target {
            routing_agreement += area;
        }
    }
    if count != snapshot.surface.cells().len() {
        return Err(invalid("truncated reference fixture").into());
    }
    println!(
        "Kotlin reference land {:.2}% · plate assignment agreement {:.2}% · receiver agreement {:.2}%",
        100.0 * reference_land,
        100.0 * plate_agreement,
        100.0 * routing_agreement
    );
    for (name, metric) in [
        "Bed (m)",
        "Temperature (°C)",
        "Precipitation (mm/yr)",
        "Ice (m)",
        "Runoff (mm/yr)",
        "Tree fraction",
        "Soil water (mm)",
    ]
    .into_iter()
    .zip(metrics)
    {
        println!(
            "{name}: Rust mean {:.6}, Kotlin mean {:.6}, RMSE {:.6}, max error {:.6}",
            metric.rust_mean,
            metric.reference_mean,
            metric.square_error.sqrt(),
            metric.max_error
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct Metric {
    rust_mean: f64,
    reference_mean: f64,
    square_error: f64,
    max_error: f64,
}

impl Metric {
    fn add(&mut self, value: f64, reference: f64, area: f64) {
        let error = value - reference;
        self.rust_mean += value * area;
        self.reference_mean += reference * area;
        self.square_error += error * error * area;
        self.max_error = self.max_error.max(error.abs());
    }
}
