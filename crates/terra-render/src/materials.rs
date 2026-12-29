//! Surface textures painted by the GPU once at startup.

use wgpu::*;

use crate::gpu::{Gpu, Slot, array_view, dispatch, mip_view};

const SIZE: u32 = 1024;
const LAYERS: u32 = 7;
const LEVELS: u32 = 11;

pub fn paint(gpu: &Gpu) -> TextureView {
    let texture = gpu.mipped(
        "materials",
        [SIZE, SIZE, LAYERS],
        LEVELS,
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
    );
    let level = |i| mip_view(&texture, i);
    let field = gpu.buffer(
        "material field",
        u64::from(SIZE * SIZE * LAYERS) * 8,
        BufferUsages::STORAGE,
    );
    let blank = gpu
        .texture(
            "blank",
            [1, 1, LAYERS],
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default());
    let layout = gpu.layout(&[
        ("out", Slot::StoreArray(TextureFormat::Rgba8Unorm)),
        ("field", Slot::Write),
        ("source", Slot::FloatArray),
    ]);
    let module = gpu.module("materials");
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut run = |entry, target: &TextureView, source: &TextureView, size: u32| {
        let group = gpu.bind(
            &layout,
            &[
                ("out", BindingResource::TextureView(target)),
                ("field", field.as_entire_binding()),
                ("source", BindingResource::TextureView(source)),
            ],
        );
        let pipeline = gpu.compute(&module, entry, &[&layout]);
        let groups = [size.div_ceil(8), size.div_ceil(8), LAYERS];
        dispatch(&mut encoder, &pipeline, 0, &[&group], groups);
    };
    run("paint", &level(0), &blank, SIZE);
    run("finish", &level(0), &blank, SIZE);
    for i in 1..LEVELS {
        run("shrink", &level(i), &level(i - 1), SIZE >> i);
    }
    gpu.queue.submit([encoder.finish()]);
    array_view(&texture)
}
