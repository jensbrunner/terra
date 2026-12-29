//! PNG output and CPU debug maps of a bake.

use std::{fs, io, path::Path};

use glam::{DVec2, DVec3};
use terra_core::cube;

use crate::bake::{Bake, GUTTER};

pub fn write_png(path: &Path, size: [u32; 2], rgba: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut encoder = png::Encoder::new(
        io::BufWriter::new(fs::File::create(path)?),
        size[0],
        size[1],
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(io::Error::other)
}

fn texel(bake: &Bake, d: DVec3) -> usize {
    let (face, uv) = cube::locate(d);
    let stride = bake.size + 2 * GUTTER;
    let p = (uv * 0.5 + 0.5) * bake.size as f64;
    let at = |t: f64| (t as usize).min(bake.size - 1) + GUTTER;
    (face * stride + at(p.y)) * stride + at(p.x)
}

/// Hillshaded equirectangular map, or a window of it in degrees.
pub fn debug_map(bake: &Bake, path: &Path, center: DVec2, span: f64, width: u32) -> io::Result<()> {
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
                    bake,
                    DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()),
                )
            };
            let i = at(lon, lat);
            let h = bake.height[i];
            let e = 0.0016;
            let dx = bake.height[at(lon + e / lat.cos(), lat)] - h;
            let dy = bake.height[at(lon, lat + e)] - h;
            let shade = (0.75 + (-dx + dy) / 2500.0).clamp(0.15, 1.3);
            let river = bake.drained[i];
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
