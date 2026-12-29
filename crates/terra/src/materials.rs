//! Surface textures painted by the GPU once at startup.

use wgpu::*;

use crate::gpu::{Gpu, Slot};

const SIZE: u32 = 1024;
const LAYERS: u32 = 7;
const LEVELS: u32 = 11;

pub fn paint(gpu: &Gpu) -> TextureView {
    let texture = gpu.device.create_texture(&TextureDescriptor {
        label: Some("materials"),
        size: Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: LAYERS,
        },
        mip_level_count: LEVELS,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let level = |i| {
        texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            base_mip_level: i,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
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
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(size.div_ceil(8), size.div_ceil(8), LAYERS);
    };
    run("paint", &level(0), &blank, SIZE);
    run("finish", &level(0), &blank, SIZE);
    for i in 1..LEVELS {
        run("shrink", &level(i), &level(i - 1), SIZE >> i);
    }
    gpu.queue.submit([encoder.finish()]);
    texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    })
}
