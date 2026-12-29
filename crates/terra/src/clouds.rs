//! Weather map and cloud noise, painted by the GPU once per world.

use wgpu::*;

use crate::gpu::{Gpu, Slot};

const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const WEATHER: u32 = 2048;
const SHAPE: u32 = 128;
/// Every cloud texture repeats within this distance, metres.
pub const PERIOD_M: f64 = 262_144.0;

pub fn paint(
    gpu: &Gpu,
    climate: &TextureView,
    height: &TextureView,
    linear: &Sampler,
) -> [TextureView; 2] {
    let make = |label, size: [u32; 3], dimension, levels| {
        gpu.device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: size[2],
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension,
            format: FORMAT,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    let weather = make("weather", [WEATHER, WEATHER, 6], TextureDimension::D2, 1).create_view(
        &TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        },
    );
    let levels = SHAPE.ilog2() + 1;
    let volume = make("cloud shape", [SHAPE; 3], TextureDimension::D3, levels);
    let chain: Vec<_> = (0..levels)
        .map(|k| {
            volume.create_view(&TextureViewDescriptor {
                base_mip_level: k,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    let layout = gpu.layout(&[
        Slot::FloatArray,
        Slot::FloatArray,
        Slot::Sampler,
        Slot::StoreArray(FORMAT),
        Slot::StoreVolume(FORMAT),
    ]);
    let view = BindingResource::TextureView;
    let group = gpu.bind(
        &layout,
        &[
            view(climate),
            view(height),
            BindingResource::Sampler(linear),
            view(&weather),
            view(&chain[0]),
        ],
    );
    let module = gpu.module("weather");
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    for (entry, groups) in [
        ("weather", [WEATHER / 8, WEATHER / 8, 6]),
        ("shape", [SHAPE / 4; 3]),
    ] {
        let pipeline = gpu.compute(&module, entry, &[&layout]);
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
    }
    let step = gpu.layout(&[Slot::Volume, Slot::StoreVolume(FORMAT)]);
    let shrink = gpu.compute(&module, "shrink", &[&gpu.layout(&[]), &step]);
    for k in 1..chain.len() {
        let group = gpu.bind(&step, &[view(&chain[k - 1]), view(&chain[k])]);
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&shrink);
        pass.set_bind_group(1, &group, &[]);
        let groups = (SHAPE >> k).div_ceil(4);
        pass.dispatch_workgroups(groups, groups, groups);
    }
    gpu.queue.submit([encoder.finish()]);
    [weather, volume.create_view(&Default::default())]
}
