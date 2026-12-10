//! Macro-map and metric outputs for the visual lab.
//!
//! [`write()`] builds a `MacroTerrain` from the **displayed** snapshot (not the
//! newest publication) and writes a globe view plus a 1,000 km regional view near
//! the camera. It is a diagnostic of macro conditioning, not a rendered frame:
//! colours, PGMs and text are generated directly and never go through the GPU.
//!
//! # Outputs
//!
//! For each projection (`macro-world`, `macro-region`):
//!
//! - `<name>.png` — a 3-column × 5-row contact sheet. Columns are raw physical
//!   bed, the frozen Phase 02 DEM, and the conditioned macro bed; rows are DEM
//!   colour, left-lit relief, right-lit relief, land/sea mask, and the drainage
//!   overlay (blue reaches and outlets, cyan ocean outlet, orange closed basin).
//! - `<name>-conditioning.png` — macro conditioning channels as RGB
//!   (ruggedness, foreland, plateau), dark for ocean.
//! - `<name>-raw.pgm`, `<name>-02.pgm`, `<name>-03.pgm` — P5 16-bit rasters at
//!   1 m per code with sea level encoded as 12,000.
//!
//! `macro-metrics.txt` adds build time, the selected region centre, land/shelf
//! fractions, water-column volume, residual statistics against the physical bed,
//! outlet and reach checks, and cross-face boundary pairing. It is evidence for
//! “conditioning preserved the shoreline sign”, not a beauty score.
//!
//! See `PLAN/results/03-RESULTS.md`, `PLAN/results/04-RESULTS.md` and
//! `docs/04-landscape.md`.

use std::{fmt::Write as _, fs, path::Path, time::Instant};

use bevy::{
    asset::RenderAssetUsages,
    prelude::Image,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, mesh::SURFACE_AREA_M2, simulation::WorldSnapshot};
use terra_landscape::{Edge, Face, MacroSample, MacroTerrain, OutletKind, TileKey};

use super::phase02::Phase02;

/// Minimum contributing area for a drainage line or outlet to be drawn and for a
/// reach to count as “major” in the metrics.
const MIN_AREA_M2: f64 = 1.2e11;
/// Half-width of the regional projection, in metres (so the map spans 2,000 km).
const RANGE_M: f64 = 1_000_000.0;

/// Either the whole globe or a tangent-plane region around a chosen centre.
#[derive(Clone, Copy)]
enum Projection {
    Globe,
    Region {
        center: DVec3,
        east: DVec3,
        north: DVec3,
    },
}

impl Projection {
    /// Map normalized image coordinates to a unit direction.
    fn direction(self, u: f64, v: f64) -> DVec3 {
        match self {
            Self::Globe => {
                let (a, b) = ((u - 0.5) * std::f64::consts::TAU).sin_cos();
                let (s, c) = ((0.5 - v) * std::f64::consts::PI).sin_cos();
                DVec3::new(c * b, c * a, s)
            }
            Self::Region {
                center,
                east,
                north,
            } => {
                let scale = RANGE_M / PLANET_RADIUS_M;
                (center + scale * ((u - 0.5) * east + (0.5 - v) * north)).normalize()
            }
        }
    }

    /// Inverse of [`Projection::direction`]: pixel index, or `None` outside the
    /// frame or behind the region tangent plane.
    fn pixel(self, p: DVec3, width: usize, height: usize) -> Option<(usize, usize)> {
        let (u, v) = match self {
            Self::Globe => (
                0.5 + p.y.atan2(p.x) / std::f64::consts::TAU,
                0.5 - p.z.clamp(-1.0, 1.0).asin() / std::f64::consts::PI,
            ),
            Self::Region {
                center,
                east,
                north,
            } => {
                let depth = p.dot(center);
                if depth <= 0.0 {
                    return None;
                }
                let scale = PLANET_RADIUS_M / (RANGE_M * depth);
                (0.5 + scale * p.dot(east), 0.5 - scale * p.dot(north))
            }
        };
        if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
            Some(((u * width as f64) as usize, (v * height as f64) as usize))
        } else {
            None
        }
    }
}

/// Write the complete macro-map evidence set for `world` into `directory`.
///
/// `view` is the camera direction; the regional centre is the highest-scoring
/// visible land cell (`bed > 400 m`, `dot(view) > 0.4`, score weighted by
/// ruggedness and deformation), falling back to `view` when none qualifies. The
/// function does no GPU work and is safe to call while the app is paused; the
/// caller invokes it only on the `settled` capture when `--lab-macro-maps` is set.
pub(super) fn write(directory: &Path, world: &WorldSnapshot, view: DVec3) {
    let start = Instant::now();
    let macro_terrain = MacroTerrain::new(world);
    let build_ms = start.elapsed().as_secs_f64() * 1000.0;
    let phase02 = Phase02 { snapshot: world };
    let region = world
        .surface
        .cells()
        .iter()
        .enumerate()
        .filter(|(i, cell)| world.bed_m[*i] > 400.0 && cell.center.dot(view) > 0.40)
        .max_by(|(i, cell), (j, other)| {
            let score = |id: usize, direction: DVec3| {
                let field = macro_terrain.sample(direction, 0.0).conditioning;
                world.bed_m[id].min(3000.0) * (0.35 + field.ruggedness + 0.7 * field.deformation)
            };
            score(*i, cell.center).total_cmp(&score(*j, other.center))
        })
        .map_or(view, |(_, cell)| cell.center);
    let (east, north) = crate::camera::tangent(region);
    let mut report = format!(
        "build_ms={build_ms:.3}\nregion_center={:?}\n{}",
        region.to_array(),
        metrics(world, &macro_terrain)
    );
    for (name, projection, width, height) in [
        ("macro-world", Projection::Globe, 600, 300),
        (
            "macro-region",
            Projection::Region {
                center: region,
                east,
                north,
            },
            440,
            440,
        ),
    ] {
        let directions: Vec<_> = (0..width * height)
            .map(|i| {
                projection.direction(
                    (i % width) as f64 / width as f64 + 0.5 / width as f64,
                    (i / width) as f64 / height as f64 + 0.5 / height as f64,
                )
            })
            .collect();
        let samples: Vec<_> = directions
            .iter()
            .map(|&p| macro_terrain.sample(p, 0.0))
            .collect();
        let beds = [
            samples.iter().map(|s| s.physical_bed_m).collect::<Vec<_>>(),
            samples
                .iter()
                .zip(&directions)
                .map(|(s, &p)| phase02.bed_with_base(p, s.physical_bed_m))
                .collect(),
            samples.iter().map(|s| s.bed_m).collect(),
        ];
        if matches!(projection, Projection::Region { .. }) {
            for (id, bed) in beds.iter().enumerate() {
                let mut heights = bed.clone();
                heights.sort_unstable_by(f64::total_cmp);
                let mut slopes = Vec::new();
                let radius = 4;
                for y in radius..height - radius {
                    for x in radius..width - radius {
                        let index = y * width + x;
                        if beds[0][index] <= 0.0 {
                            continue;
                        }
                        let grade = |step: usize| {
                            (bed[index + step] - bed[index - step])
                                / (directions[index + step].distance(directions[index - step])
                                    * PLANET_RADIUS_M)
                        };
                        slopes.push(
                            grade(radius)
                                .hypot(grade(radius * width))
                                .atan()
                                .to_degrees(),
                        );
                    }
                }
                slopes.sort_unstable_by(f64::total_cmp);
                if !slopes.is_empty() {
                    writeln!(report, "region_variant_{id}_relief_p90_minus_p10_m={:.2}\nregion_variant_{id}_slope_p50_p90_deg={:.3},{:.3}",
                        heights[heights.len() * 9 / 10] - heights[heights.len() / 10],
                        slopes[slopes.len() / 2], slopes[slopes.len() * 9 / 10],
                    ).unwrap();
                }
            }
        }
        let mut plates = vec![[14, 18, 23, 255]; width * 3 * height * 5];
        for (column, bed) in beds.iter().enumerate() {
            for (i, &h) in bed.iter().enumerate() {
                let x = i % width;
                let y = i / width;
                let angle = |a: usize, b: usize| {
                    let distance = directions[a].distance(directions[b]) * PLANET_RADIUS_M;
                    (bed[b] - bed[a]) / distance
                };
                let dx = angle(
                    y * width + x.saturating_sub(1),
                    y * width + (x + 1).min(width - 1),
                );
                let dy = angle(
                    y.saturating_sub(1) * width + x,
                    (y + 1).min(height - 1) * width + x,
                );
                let shade = |lx| {
                    let normal = DVec3::new(-7.0 * dx, -7.0 * dy, 1.0).normalize();
                    let tone =
                        36.0 + 214.0 * normal.dot(DVec3::new(lx, -0.64, 0.48)).clamp(0.0, 1.0);
                    let gray = tone as u8;
                    if h >= 0.0 {
                        [gray, gray, gray, 255]
                    } else {
                        [gray / 3, gray / 2, (gray as f32 * 0.66) as u8, 255]
                    }
                };
                let mask = if h >= 0.0 {
                    [234, 225, 199, 255]
                } else {
                    [24, 52, 80, 255]
                };
                for (row, color) in [
                    dem(h),
                    shade(-0.60),
                    shade(0.60),
                    mask,
                    if h >= 0.0 {
                        [202, 193, 171, 255]
                    } else {
                        [28, 56, 79, 255]
                    },
                ]
                .into_iter()
                .enumerate()
                {
                    plates[(row * height + y) * (3 * width) + column * width + x] = color;
                }
            }
            let mut raster =
                format!("P5\n# 1 m per code, sea level = 12000\n{width} {height}\n65535\n")
                    .into_bytes();
            raster.extend(
                bed.iter()
                    .flat_map(|h| ((12_000.0 + h).round() as u16).to_be_bytes()),
            );
            fs::write(
                directory.join(format!("{name}-{}.pgm", ["raw", "02", "03"][column])),
                raster,
            )
            .unwrap();
        }
        let mut mark = |column: usize, p, color| {
            if let Some((x, y)) = projection.pixel(p, width, height) {
                plates[(4 * height + y) * 3 * width + column * width + x] = color;
            }
        };
        for (i, (receiver, &area)) in world
            .drainage
            .receiver
            .iter()
            .zip(&world.drainage.land_area_m2)
            .enumerate()
        {
            if area >= MIN_AREA_M2
                && let Some(j) = receiver
            {
                let cells = world.surface.cells();
                let a = cells[i].center;
                let b = cells[*j as usize].center;
                for step in 0..=96 {
                    let p = a.lerp(b, f64::from(step) / 96.0).normalize();
                    let color = [23, 105, 164, 255];
                    mark(0, p, color);
                    mark(1, p, color);
                }
            }
        }
        for reach in macro_terrain
            .reaches()
            .filter(|r| r.contributing_area_m2 >= MIN_AREA_M2)
        {
            for step in 0..=96 {
                mark(
                    2,
                    reach.direction_at(f64::from(step) / 96.0),
                    [23, 105, 164, 255],
                );
            }
        }
        for outlet in macro_terrain
            .outlets()
            .filter(|o| o.contributing_area_m2 >= MIN_AREA_M2)
        {
            let color = match outlet.kind {
                OutletKind::Ocean => [43, 217, 216, 255],
                OutletKind::Closed => [188, 77, 28, 255],
            };
            mark(2, outlet.direction, color);
        }
        png(
            &directory.join(format!("{name}.png")),
            3 * width,
            5 * height,
            plates,
        );
        png(
            &directory.join(format!("{name}-conditioning.png")),
            width,
            height,
            samples.iter().map(conditioning_color).collect(),
        );
    }
    fs::write(directory.join("macro-metrics.txt"), report).unwrap();
}

/// DEM colour ramp: blue-green water below the datum, tan-to-green land above.
/// Stops are fixed so the same height always maps to the same code.
fn dem(h: f64) -> [u8; 4] {
    if h < 0.0 {
        let depth = ((-h) / 6500.0).clamp(0.0, 1.0);
        [
            31 - (depth * 22.0) as u8,
            87 - (depth * 60.0) as u8,
            131 - (depth * 68.0) as u8,
            255,
        ]
    } else {
        let h = (h / 3800.0).clamp(0.0, 1.0);
        [
            108 + (142.0 * h.sqrt()) as u8,
            151 + (98.0 * h.powi(3)) as u8,
            94 + (151.0 * h.powi(2)) as u8,
            255,
        ]
    }
}

/// Colour the three conditioning channels directly; ocean is a flat dark blue.
/// This is a channel view, not a natural surface.
fn conditioning_color(site: &MacroSample) -> [u8; 4] {
    let field = site.conditioning;
    if site.bed_m <= 0.0 {
        return [22, 35, 52, 255];
    }
    [
        (38.0 + 190.0 * field.ruggedness) as u8,
        (38.0 + 190.0 * field.foreland) as u8,
        (38.0 + 190.0 * field.plateau) as u8,
        255,
    ]
}

/// Encode RGBA8 pixels as an sRGB PNG via Bevy's image encoder.
///
/// The output uses `Rgba8UnormSrgb`, matching the lab's still encoding, so a map
/// and a still can be compared without a gamma step. Allocation is main-world only;
/// the image is dropped after saving.
fn png(path: &Path, width: usize, height: usize, pixels: Vec<[u8; 4]>) {
    Image::new(
        Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels.into_flattened(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD,
    )
    .try_into_dynamic()
    .unwrap()
    .save(path)
    .unwrap();
}

/// Build the `macro-metrics.txt` body.
///
/// The global block samples a 720 × 360 grid with uniform longitude and uniform
/// `sin(latitude)`, so every cell has equal area. It reports land/shelf fractions,
/// changed land mask, water-column volume, residual mean/p95/max against the
/// physical bed, outlet counts/areas, the sea-mouth error, reach descent and
/// bed-reversal checks, and cross-face boundary pairing. These are invariants the
/// macro reconstruction must preserve (not a target for tuning the palette).
fn metrics(world: &WorldSnapshot, parent: &MacroTerrain) -> String {
    // Uniform longitude and uniform sin(latitude) give equal pixel area.
    let mut raw_land = 0;
    let mut conditioned_land = 0;
    let mut raw_shelf = 0;
    let mut conditioned_shelf = 0;
    let mut coast_changes = 0;
    let mut raw_water = 0.0;
    let mut conditioned_water = 0.0;
    let mut residual = 0.0;
    let mut max_residual: f64 = 0.0;
    let count = 720 * 360;
    let mut differences = Vec::with_capacity(count);
    for i in 0..count {
        let u = (i % 720) as f64 + 0.5;
        let z = 1.0 - 2.0 * ((i / 720) as f64 + 0.5) / 360.0;
        let p = Projection::Globe.direction(u / 720.0, 0.5 - z.asin() / std::f64::consts::PI);
        let sample = parent.sample(p, 0.0);
        let (a, b) = (sample.physical_bed_m, sample.bed_m);
        raw_land += usize::from(a > 0.0);
        conditioned_land += usize::from(b > 0.0);
        coast_changes += usize::from((a > 0.0) != (b > 0.0));
        raw_shelf += usize::from((-200.0..=0.0).contains(&a));
        conditioned_shelf += usize::from((-200.0..=0.0).contains(&b));
        raw_water += (-a).max(0.0);
        conditioned_water += (-b).max(0.0);
        residual += b - a;
        max_residual = max_residual.max((b - a).abs());
        differences.push((b - a).abs());
    }
    differences.sort_unstable_by(f64::total_cmp);
    let pct = |samples| 100.0 * samples as f64 / count as f64;
    let mut report = format!(
        "mesh={}\nraw_land_pct={:.4}\nmacro_land_pct={:.4}\nchanged_land_mask_pct={:.4}\nraw_shelf_pct={:.4}\nmacro_shelf_pct={:.4}\nraw_column_volume_m3={:.7e}\nmacro_column_volume_m3={:.7e}\nresidual_mean_m={:.3}\nabs_residual_p95_m={:.3}\nabs_residual_max_m={max_residual:.3}\n",
        world.surface.cells().len(),
        pct(raw_land),
        pct(conditioned_land),
        pct(coast_changes),
        pct(raw_shelf),
        pct(conditioned_shelf),
        raw_water * SURFACE_AREA_M2 / count as f64,
        conditioned_water * SURFACE_AREA_M2 / count as f64,
        residual / count as f64,
        differences[count * 95 / 100],
    );

    let (mut ocean, mut closed, mut ocean_area, mut closed_area) = (0, 0, 0.0, 0.0);
    let mut mouth_error: f64 = 0.0;
    for outlet in parent.outlets() {
        match outlet.kind {
            OutletKind::Ocean => {
                ocean += 1;
                ocean_area += outlet.contributing_area_m2;
                mouth_error = mouth_error.max(parent.sample(outlet.direction, 0.0).bed_m.abs());
            }
            OutletKind::Closed => {
                closed += 1;
                closed_area += outlet.contributing_area_m2;
            }
        }
    }
    let (mut reaches, mut major, mut uphill, mut bed_reverse, mut max_bed_gap) =
        (0, 0, 0, 0, 0.0_f64);
    for reach in parent.reaches() {
        reaches += 1;
        uphill += usize::from(reach.end_elevation_m >= reach.start_elevation_m);
        if reach.contributing_area_m2 < MIN_AREA_M2 {
            continue;
        }
        major += 1;
        let mut last = reach.start_elevation_m;
        let mut reverse = false;
        for step in 1..=16 {
            let t = f64::from(step) / 16.0;
            let bed = parent.sample(reach.direction_at(t), 0.0).bed_m;
            reverse |= bed > last + 0.25;
            max_bed_gap = max_bed_gap.max((bed - reach.elevation_at(t)).abs());
            last = bed;
        }
        bed_reverse += usize::from(reverse);
    }
    let mut cross_face = 0;
    let mut unpaired = 0;
    let root_crossings = Face::ALL.map(|face| parent.boundary_crossings(TileKey::root(face), 0.0));
    for (face, links) in Face::ALL.into_iter().zip(&root_crossings) {
        let domain = TileKey::root(face);
        for link in links {
            cross_face += 1;
            let paired = Edge::ALL.into_iter().any(|edge| {
                root_crossings[domain.neighbor(edge).face() as usize]
                    .iter()
                    .any(|other| {
                        link.reach == other.reach
                            && link.entering != other.entering
                            && (link.elevation_m - other.elevation_m).abs() < 1e-7
                            && link.direction.distance(other.direction) < 1e-10
                    })
            });
            unpaired += usize::from(!paired);
        }
    }
    writeln!(report, "ocean_outlets={ocean}\nclosed_outlets={closed}\nocean_area_m2={ocean_area:.7e}\nclosed_area_m2={closed_area:.7e}\nmax_shore_mouth_error_m={mouth_error:.9}\nreaches={reaches}\nnon_descending_grade={uphill}\nmajor_reaches={major}\nmajor_reaches_with_bed_reversals={bed_reverse}\nmajor_max_bed_to_grade_m={max_bed_gap:.3}\nroot_boundary_events={cross_face}\nunpaired_root_boundary_events={unpaired}").unwrap();
    report
}
