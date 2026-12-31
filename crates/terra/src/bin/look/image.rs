//! PNG output and CPU debug maps of a maps.

use std::{fs, io, path::Path};

use glam::{DVec2, DVec3};
use rayon::prelude::*;
use terra_world::{cube, sphere::Cells};

use terra_render::photo::write_png;
use terra_world::carve::Maps;

fn texel(maps: &Maps, d: DVec3) -> usize {
    let (face, uv) = cube::locate(d);
    maps.index(face, uv)
}

/// Hillshaded equirectangular map, or a window of it in degrees.
pub fn debug_map(maps: &Maps, path: &Path, center: DVec2, span: f64, width: u32) -> io::Result<()> {
    let height = width / 2;
    let step = span / f64::from(width);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let lon = (center.x + (f64::from(x) - f64::from(width) / 2.0) * step).to_radians();
            let lat = (center.y - (f64::from(y) - f64::from(height) / 2.0) * step)
                .clamp(-89.9, 89.9)
                .to_radians();
            let at = |lon: f64, lat: f64| {
                texel(
                    maps,
                    DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()),
                )
            };
            let i = at(lon, lat);
            let h = maps.height[i];
            let e = 0.0016;
            let dx = maps.height[at(lon + e / lat.cos(), lat)] - h;
            let dy = maps.height[at(lon, lat + e)] - h;
            let shade = (0.75 + (-dx + dy) / 2500.0).clamp(0.15, 1.3);
            let river = maps.drained[i];
            let mut c = if h <= 0.0 {
                let t = (-h / 5000.0).clamp(0.0, 1.0);
                [70.0 - 50.0 * t, 130.0 - 70.0 * t, 170.0 - 60.0 * t]
            } else {
                let t = (h / 5000.0).clamp(0.0, 1.0);
                [110.0 + 140.0 * t, 140.0 + 100.0 * t, 90.0 + 150.0 * t].map(|c| c * shade)
            };
            if h > 0.0 && river > 15.0 {
                c = [30.0, 70.0, 200.0];
            }
            pixels.extend(c.map(|c| c.clamp(0.0, 255.0) as u8));
            pixels.push(255);
        }
    }
    write_png(path, [width, height], &pixels)
}

pub fn read_png(path: &Path) -> io::Result<([u32; 2], Vec<u8>)> {
    let mut reader = png::Decoder::new(io::BufReader::new(fs::File::open(path)?))
        .read_info()
        .map_err(io::Error::other)?;
    let mut pixels = vec![0; reader.output_buffer_size().expect("image size")];
    let info = reader.next_frame(&mut pixels).map_err(io::Error::other)?;
    Ok(([info.width, info.height], pixels))
}

/// Crop and enlarge part of a PNG, or lay several out side by side, for close review.
pub fn sheet(
    paths: &[&Path],
    crop: [u32; 4],
    zoom: u32,
    columns: usize,
    out: &Path,
) -> io::Result<()> {
    let mut cells = Vec::new();
    for path in paths {
        let ([width, height], pixels) = read_png(path)?;
        let [x0, y0, w, h] = if crop[2] == 0 {
            [0, 0, width, height]
        } else {
            crop
        };
        let step = if crop[2] == 0 { columns as u32 } else { 1 };
        let [cw, ch] = [w * zoom / step, h * zoom / step];
        let mut cell = Vec::with_capacity((cw * ch * 4) as usize);
        for y in 0..ch {
            for x in 0..cw {
                // Box filter when shrinking, nearest when enlarging.
                let mut sum = [0_u32; 3];
                for j in 0..step {
                    for i in 0..step {
                        let px = (x0 + x * step / zoom + i).min(width - 1);
                        let py = (y0 + y * step / zoom + j).min(height - 1);
                        let at = ((py * width + px) * 4) as usize;
                        for c in 0..3 {
                            sum[c] += u32::from(pixels[at + c]);
                        }
                    }
                }
                cell.extend(sum.map(|s| (s / (step * step)) as u8));
                cell.push(255);
            }
        }
        cells.push((cw, ch, cell));
    }
    let (cw, ch) = (cells[0].0, cells[0].1);
    if cells.iter().any(|c| (c.0, c.1) != (cw, ch)) {
        return Err(io::Error::other("all images must have the same size"));
    }
    let rows = cells.len().div_ceil(columns);
    let [w, h] = [cw * columns as u32, ch * rows as u32];
    let mut sheet = vec![0; (w * h * 4) as usize];
    for (i, (_, _, cell)) in cells.iter().enumerate() {
        for y in 0..ch {
            let to = (((i / columns) as u32 * ch + y) * w + (i % columns) as u32 * cw) as usize * 4;
            let from = (y * cw * 4) as usize;
            sheet[to..to + cw as usize * 4].copy_from_slice(&cell[from..from + cw as usize * 4]);
        }
    }
    write_png(out, [w, h], &sheet)
}

/// The whole planet flat, lit from the north-west, with its rivers.
pub fn relief(cells: Cells, height: &[f32], worn: &[[f32; 2]], path: &Path) -> io::Result<()> {
    let (w, h) = (4096_usize, 2048_usize);
    let pixels: Vec<u8> = (0..w * h)
        .into_par_iter()
        .flat_map_iter(|p| {
            let at = |x: f64, y: f64| {
                let lon = (x / w as f64 * 360.0 - 180.0).to_radians();
                let lat = (90.0 - y / h as f64 * 180.0).to_radians();
                cells.index(DVec3::new(
                    lat.cos() * lon.cos(),
                    lat.cos() * lon.sin(),
                    lat.sin(),
                ))
            };
            let (x, y) = ((p % w) as f64 + 0.5, (p / w) as f64 + 0.5);
            let i = at(x, y);
            let z = height[i];
            let color = if z <= 0.0 {
                let deep = (1.0 + z / 5000.0).clamp(0.0, 1.0);
                [20.0 + 60.0 * deep, 40.0 + 90.0 * deep, 90.0 + 90.0 * deep]
            } else if worn[i][1] > 15.0 {
                [40.0, 90.0, 200.0]
            } else {
                let fall = height[at(x - 1.5, y - 1.5)] - height[at(x + 1.5, y + 1.5)];
                let light = (0.62 - fall / 1500.0).clamp(0.1, 1.2);
                let high = (z / 4000.0).clamp(0.0, 1.0);
                [
                    120.0 + 110.0 * high,
                    150.0 + 60.0 * high,
                    90.0 + 130.0 * high,
                ]
                .map(|c| c * light)
            };
            let [r, g, b] = color.map(|c: f32| c.clamp(0.0, 255.0) as u8);
            [r, g, b, 255]
        })
        .collect();
    write_png(path, [w as u32, h as u32], &pixels)
}

/// The river all rivers take their bends from, at three ages, each in four strips.
pub fn meander(path: &Path) {
    for age in [0, 20, 40, 59] {
        let picture = &terra_world::meander::pictures()[age];
        let long: f64 = picture.course.windows(2).map(|p| p[0].distance(p[1])).sum();
        println!(
            "age {age}: {:.2} times as long as straight, {} lakes",
            long / 2400.0,
            picture.lakes.len()
        );
    }
    const W: usize = 2200;
    const H: usize = 1320;
    const SCALE: usize = 4;
    let mut pixels = [112, 104, 78, 255].repeat(W * H);
    for (row, age) in [0, 10, 40].into_iter().enumerate() {
        let picture = &terra_world::meander::pictures()[age];
        let mut dot = |p: glam::DVec2, wide: f64| {
            if p.x >= 2200.0 {
                return;
            }
            let strip = (p.x / 550.0) as usize;
            let c = glam::DVec2::new(p.x % 550.0, p.y + 13.0) * SCALE as f64;
            let top = (row * 4 + strip) * 110;
            let r = wide * 0.5 * SCALE as f64;
            for y in (c.y - r).max(0.0) as usize..=(c.y + r).max(0.0) as usize {
                for x in (c.x - r).max(0.0) as usize..=(c.x + r).max(0.0) as usize {
                    let inside = glam::DVec2::new(x as f64, y as f64).distance(c) <= r;
                    if inside && x < W && y + top < H {
                        pixels[((y + top) * W + x) * 4..][..3].copy_from_slice(&[60, 92, 104]);
                    }
                }
            }
        };
        let mut line = |points: &[glam::DVec2], wide: &dyn Fn(f64) -> f64| {
            for (k, p) in points.windows(2).enumerate() {
                let t = k as f64 / points.len() as f64;
                (0..4).for_each(|s| dot(p[0].lerp(p[1], f64::from(s) / 4.0), wide(t)));
            }
        };
        line(&picture.course, &|_| 1.0);
        for (full, lake) in &picture.lakes {
            line(lake, &|t| {
                (0.15 + 0.75 * full) * (t * (1.0 - t) * 4.0).sqrt()
            });
        }
    }
    terra_render::photo::write_png(path, [W as u32, H as u32], &pixels).expect("write picture");
}

/// A piece of a region as a shaded map with its water, whole or only `crop` cells of its middle.
pub fn country(region: &terra_world::region::Region, piece: usize, crop: usize, path: &Path) {
    const W: usize = 1600;
    let side = region.side;
    let land = &region.pieces[piece];
    let cell = region.cells_m[piece] as f32;
    let long = if crop == 0 { side - 2 } else { crop };
    let first = (side - long) / 2;
    let step = long as f32 / W as f32;
    let half = side / terra_world::region::COARSER;
    let (low, high) = land
        .height
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
    let around = (step.round() as usize).max(1);
    let pixels: Vec<u8> = (0..W * W)
        .flat_map(|i| {
            let x = first + ((i % W) as f32 * step) as usize;
            let y = first + ((W - 1 - i / W) as f32 * step) as usize;
            let (x, y) = (
                x.clamp(around, side - 1 - around),
                y.clamp(around, side - 1 - around),
            );
            let h = |x: usize, y: usize| land.height[y * side + x];
            let run = 2.0 * around as f32 * cell;
            let (dx, dy) = (
                (h(x + around, y) - h(x - around, y)) / run,
                (h(x, y + around) - h(x, y - around)) / run,
            );
            let n = glam::Vec3::new(-dx * 1.6, -dy * 1.6, 1.0).normalize();
            let light = n.dot(glam::Vec3::new(-0.5, 0.6, 0.62)).max(0.0) * 0.95 + 0.12;
            let t = (h(x, y) - low) / (high - low).max(1.0);
            let water = land.water[(y / 2).min(half - 1) * half + (x / 2).min(half - 1)];
            if water[0] < step * cell * 0.5 {
                return [40, 80, 150, 255];
            }
            let tint = [0.55 + 0.45 * t, 0.62 + 0.30 * t, 0.42 + 0.45 * t];
            let [r, g, b] = tint.map(|c| (c * light * 255.0).min(255.0) as u8);
            [r, g, b, 255]
        })
        .collect();
    println!("{}: {low:.0} to {high:.0} m", path.display());
    terra_render::photo::write_png(path, [W as u32; 2], &pixels).expect("write picture");
}
