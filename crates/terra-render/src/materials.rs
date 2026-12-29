//! Surface textures painted by the GPU once at startup.

use wgpu::*;

use crate::gpu::{Gpu, Slot, array_view, dispatch, mip_view};

const SIZE: u32 = 2048;
const LAYERS: u32 = 9;
const LEVELS: u32 = 12;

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
        u64::from(SIZE * SIZE) * 8,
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
        ("which", Slot::Uniform),
    ]);
    let module = gpu.module("materials");
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut run =
        |entry, target: &TextureView, source: &TextureView, size: u32, layer: Option<u32>| {
            let which = gpu.filled(
                "material layer",
                bytemuck::bytes_of(&[layer.unwrap_or(0), 0, 0, 0]),
                BufferUsages::UNIFORM,
            );
            let group = gpu.bind(
                &layout,
                &[
                    ("out", BindingResource::TextureView(target)),
                    ("field", field.as_entire_binding()),
                    ("source", BindingResource::TextureView(source)),
                    ("which", which.as_entire_binding()),
                ],
            );
            let pipeline = gpu.compute(&module, entry, &[&layout]);
            let groups = [
                size.div_ceil(8),
                size.div_ceil(8),
                layer.map_or(LAYERS, |_| 1),
            ];
            dispatch(&mut encoder, &pipeline, 0, &[&group], groups);
        };
    for layer in 0..LAYERS {
        let own = texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            base_mip_level: 0,
            mip_level_count: Some(1),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        run("paint", &own, &blank, SIZE, Some(layer));
        run("finish", &own, &blank, SIZE, Some(layer));
    }
    for i in 1..LEVELS {
        run("shrink", &level(i), &level(i - 1), SIZE >> i, None);
    }
    gpu.queue.submit([encoder.finish()]);
    array_view(&texture)
}
