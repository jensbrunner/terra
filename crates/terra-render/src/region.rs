//! A piece of country worn down by water, on the card: see `terra_world::region` and `worn` in `terrain.wgsl`.

use glam::DVec3;
use rayon::prelude::*;
use terra_world::{
    cube,
    region::{COARSER, Region},
};
use wgpu::*;

use crate::gpu::{Gpu, array_view};

const LEVELS: u32 = 10;

pub struct Laid {
    pub(super) frame: Buffer,
    pub(super) height: TextureView,
    pub(super) water: TextureView,
    /// Direction of its middle.
    pub(super) center: Option<DVec3>,
}

impl Laid {
    /// No region at all.
    pub fn none(gpu: &Gpu) -> Self {
        let blank = |label, format| {
            array_view(&gpu.texture(label, [1, 1, 2], format, TextureUsages::TEXTURE_BINDING))
        };
        Self {
            frame: frame(gpu, &[[-1e9; 4]; 3]),
            height: blank("no region", TextureFormat::R32Float),
            water: blank("no water", TextureFormat::Rgba32Float),
            center: None,
        }
    }

    pub fn new(gpu: &Gpu, region: &Region) -> Self {
        let side = region.side as u32;
        let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        let height = gpu.mipped(
            "region height",
            [side, side, 2],
            LEVELS,
            TextureDimension::D2,
            TextureFormat::R32Float,
            usage,
        );
        let wet = side / COARSER as u32;
        let water = gpu.texture(
            "region water",
            [wet, wet, 2],
            TextureFormat::Rgba32Float,
            usage,
        );
        for (layer, piece) in (0..).zip(&region.pieces) {
            write(
                gpu,
                &water,
                layer,
                0,
                wet,
                bytemuck::cast_slice(&piece.water),
            );
            write(
                gpu,
                &height,
                layer,
                0,
                side,
                bytemuck::cast_slice(&piece.height),
            );
            let mut level = halved(&piece.height, region.side);
            for k in 1..LEVELS {
                let n = side >> k;
                write(gpu, &height, layer, k, n, bytemuck::cast_slice(&level));
                level = halved(&level, n as usize);
            }
        }
        let (east, north) = cube::tangent(region.center);
        let half = region
            .cells_m
            .map(|c| (c * region.side as f64 * 0.5) as f32);
        let axis = |a: DVec3, w| a.as_vec3().extend(w).to_array();
        let cells = region.cells_m.map(|c| c as f32);
        Self {
            frame: frame(
                gpu,
                &[
                    axis(east, half[0]),
                    axis(north, half[1]),
                    [side as f32, cells[0], cells[1], 0.0],
                ],
            ),
            height: array_view(&height),
            water: array_view(&water),
            center: Some(region.center),
        }
    }
}

fn frame(gpu: &Gpu, rows: &[[f32; 4]; 3]) -> Buffer {
    gpu.filled("region", bytemuck::cast_slice(rows), BufferUsages::STORAGE)
}

/// Rows at a time, so that nothing as large as the whole has to be set aside for the way.
fn write(gpu: &Gpu, texture: &Texture, layer: u32, level: u32, n: u32, bytes: &[u8]) {
    let row = bytes.len() / n as usize;
    for (k, rows) in (0..).zip(bytes.chunks(row * 512)) {
        gpu.queue.write_texture(
            TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: Origin3d {
                    x: 0,
                    y: k * 512,
                    z: layer,
                },
                aspect: TextureAspect::All,
            },
            rows,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row as u32),
                rows_per_image: None,
            },
            Extent3d {
                width: n,
                height: (rows.len() / row) as u32,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit([]);
    }
}

fn halved(level: &[f32], n: usize) -> Vec<f32> {
    let half = n / 2;
    (0..half * half)
        .into_par_iter()
        .map(|i| {
            let at = i / half * 2 * n + i % half * 2;
            (level[at] + level[at + 1] + level[at + n] + level[at + n + 1]) * 0.25
        })
        .collect()
}
