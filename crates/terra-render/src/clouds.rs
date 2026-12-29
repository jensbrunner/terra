//! Cloud noise, painted by the GPU once, and how clouds move.

use wgpu::*;

use crate::gpu::{Gpu, Slot, dispatch, mip_view};

const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const SHAPE: u32 = 128;
/// Every cloud texture repeats within this distance, metres.
pub const PERIOD_M: f64 = 262_144.0;

const USAGE: TextureUsages = TextureUsages::STORAGE_BINDING.union(TextureUsages::TEXTURE_BINDING);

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
