//! Weather map and cloud noise, painted by the GPU once per world.

use glam::DVec3;
use wgpu::*;

use crate::gpu::{Gpu, Slot, array_view, dispatch, mip_view};

const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const WEATHER: u32 = 2048;
const SHAPE: u32 = 128;
/// Every cloud texture repeats within this distance, metres.
pub const PERIOD_M: f64 = 262_144.0;
/// How the wind moves them along the axes of the planet, metres a second.
pub const WIND: DVec3 = DVec3::new(7.0, -5.0, 1.0);

const USAGE: TextureUsages = TextureUsages::STORAGE_BINDING.union(TextureUsages::TEXTURE_BINDING);

/// Where clouds gather over a world with this climate.
pub fn weather(
    gpu: &Gpu,
    [height, climate, _]: &[TextureView; 3],
    linear: &Sampler,
) -> TextureView {
    let size = [WEATHER, WEATHER, 6];
    let weather = array_view(&gpu.texture("weather", size, FORMAT, USAGE));
    let layout = gpu.layout(&[
        ("land_climate", Slot::FloatArray),
        ("linear", Slot::Sampler),
        ("weather_out", Slot::StoreArray(FORMAT)),
        ("land_height", Slot::FloatArray),
    ]);
    let view = BindingResource::TextureView;
    let group = gpu.bind(
        &layout,
        &[
            ("land_climate", view(climate)),
            ("linear", BindingResource::Sampler(linear)),
            ("weather_out", view(&weather)),
            ("land_height", view(height)),
        ],
    );
    let pipeline = gpu.compute(&gpu.module("weather"), "weather", &[&layout]);
    gpu.submit(|encoder| {
        let groups = [WEATHER / 8, WEATHER / 8, 6];
        dispatch(encoder, &pipeline, 0, &[&group], groups);
    });
    weather
}

/// The noise that shapes every cloud.
pub fn shape(gpu: &Gpu) -> TextureView {
    noise(gpu, "cloud shape", "shape")
}

/// A tileable volume of noise painted by `entry` of `weather.wgsl`, with smaller copies of itself.
pub fn noise(gpu: &Gpu, label: &str, entry: &str) -> TextureView {
    let levels = SHAPE.ilog2() + 1;
    let dimension = TextureDimension::D3;
    let volume = gpu.mipped(label, [SHAPE; 3], levels, dimension, FORMAT, USAGE);
    let chain: Vec<_> = (0..levels).map(|k| mip_view(&volume, k)).collect();
    let layout = gpu.layout(&[("shape_out", Slot::StoreVolume(FORMAT))]);
    let view = BindingResource::TextureView;
    let group = gpu.bind(&layout, &[("shape_out", view(&chain[0]))]);
    let module = gpu.module("weather");
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let pipeline = gpu.compute(
        &module,
        entry,
        &[&gpu.layout(&[]), &gpu.layout(&[]), &layout],
    );
    dispatch(&mut encoder, &pipeline, 2, &[&group], [SHAPE / 4; 3]);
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
        let groups = (SHAPE >> k).div_ceil(4);
        dispatch(&mut encoder, &shrink, 1, &[&group], [groups; 3]);
    }
    gpu.queue.submit([encoder.finish()]);
    volume.create_view(&Default::default())
}
