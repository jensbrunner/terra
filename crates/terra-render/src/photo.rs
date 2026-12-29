//! Pictures written to disk.

use std::{fs, io, path::Path};

use wgpu::*;

use crate::{Renderer, View, gpu::Gpu, read_buffer};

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

/// Settle and save one view.
pub fn photograph(
    gpu: &Gpu,
    renderer: &mut Renderer,
    size: [u32; 2],
    view: &View,
    frames: u32,
    path: &Path,
) {
    renderer.settle(gpu, &view.camera, view.clearance);
    let studio = Studio::new(gpu, renderer.output, size);
    for frame in 0..frames {
        let view = View {
            time: view.time + f64::from(frame) / 60.0,
            snap: true,
            cut: frame == 0,
            ..*view
        };
        renderer.render(gpu, &studio.view, size, &view);
    }
    studio.save(gpu, path);
}

/// An offscreen image that can be written to disk.
pub struct Studio {
    target: Texture,
    pub view: TextureView,
    read: Buffer,
    row: u32,
    size: [u32; 2],
}

impl Studio {
    pub fn new(gpu: &Gpu, format: TextureFormat, size: [u32; 2]) -> Self {
        let target = gpu.texture(
            "studio",
            [size[0], size[1], 1],
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let row = (size[0] * 4).next_multiple_of(256);
        Self {
            view: target.create_view(&Default::default()),
            read: gpu.buffer(
                "studio read",
                u64::from(row * size[1]),
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            ),
            target,
            row,
            size,
        }
    }

    pub fn save(&self, gpu: &Gpu, path: &Path) {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.read,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.row),
                    rows_per_image: None,
                },
            },
            self.target.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let data = read_buffer(gpu, &self.read);
        let bytes: &[u8] = bytemuck::cast_slice(&data);
        let mut pixels: Vec<u8> = bytes
            .chunks_exact(self.row as usize)
            .flat_map(|r| &r[..self.size[0] as usize * 4])
            .copied()
            .collect();
        if matches!(
            self.target.format(),
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
        ) {
            pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p.swap(0, 2));
        }
        write_png(path, self.size, &pixels).expect("write capture");
    }
}
