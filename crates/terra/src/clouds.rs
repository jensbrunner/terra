//! Weather map and cloud noise, painted by the GPU once per world.

use wgpu::*;

use crate::gpu::{Gpu, Slot};

const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const WEATHER: u32 = 2048;
const SHAPE: u32 = 128;
/// Every cloud texture repeats within this distance, metres.
pub const PERIOD_M: f64 = 262_144.0;

fn make(
    gpu: &Gpu,
    label: &str,
    size: [u32; 3],
    dimension: TextureDimension,
    levels: u32,
) -> Texture {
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
}

/// Where clouds gather over a world with this climate.
pub fn weather(gpu: &Gpu, climate: &TextureView, linear: &Sampler) -> TextureView {
    let weather = make(
        gpu,
        "weather",
        [WEATHER, WEATHER, 6],
        TextureDimension::D2,
        1,
    )
    .create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    });
    let layout = gpu.layout(&[
        ("bake_climate", Slot::FloatArray),
        ("linear", Slot::Sampler),
        ("weather_out", Slot::StoreArray(FORMAT)),
    ]);
    let view = BindingResource::TextureView;
    let group = gpu.bind(
        &layout,
        &[
            ("bake_climate", view(climate)),
            ("linear", BindingResource::Sampler(linear)),
            ("weather_out", view(&weather)),
        ],
    );
    let pipeline = gpu.compute(&gpu.module("weather"), "weather", &[&layout]);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(WEATHER / 8, WEATHER / 8, 6);
    }
    gpu.queue.submit([encoder.finish()]);
    weather
}

/// The noise that shapes every cloud.
pub fn shape(gpu: &Gpu) -> TextureView {
    let levels = SHAPE.ilog2() + 1;
    let volume = make(gpu, "cloud shape", [SHAPE; 3], TextureDimension::D3, levels);
    let chain: Vec<_> = (0..levels)
        .map(|k| {
            volume.create_view(&TextureViewDescriptor {
                base_mip_level: k,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    let layout = gpu.layout(&[("shape_out", Slot::StoreVolume(FORMAT))]);
    let view = BindingResource::TextureView;
    let group = gpu.bind(&layout, &[("shape_out", view(&chain[0]))]);
    let module = gpu.module("weather");
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let pipeline = gpu.compute(
            &module,
            "shape",
            &[&gpu.layout(&[]), &gpu.layout(&[]), &layout],
        );
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(2, &group, &[]);
        pass.dispatch_workgroups(SHAPE / 4, SHAPE / 4, SHAPE / 4);
    }
    let step = gpu.layout(&[
        ("finer", Slot::Volume),
        ("coarser", Slot::StoreVolume(FORMAT)),
    ]);
    let shrink = gpu.compute(&module, "shrink", &[&gpu.layout(&[]), &step]);
    for k in 1..chain.len() {
        let group = gpu.bind(
            &step,
            &[("finer", view(&chain[k - 1])), ("coarser", view(&chain[k]))],
        );
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&shrink);
        pass.set_bind_group(1, &group, &[]);
        let groups = (SHAPE >> k).div_ceil(4);
        pass.dispatch_workgroups(groups, groups, groups);
    }
    gpu.queue.submit([encoder.finish()]);
    volume.create_view(&Default::default())
}
