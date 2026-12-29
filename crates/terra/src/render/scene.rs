//! What every pass can see: group 0 of `scene.wgsl`, and the land it is bound to.

use half::f16;
use terra_core::sphere::Padded;
use wgpu::{util::DeviceExt, *};

use crate::{
    bake::Bake,
    gpu::{Gpu, Layout, Slot},
    materials,
};

/// Everything the renderer needs of one baked world. Made on any thread.
pub struct Prepared {
    pub(super) bake: Bake,
    pub(super) maps: [TextureView; 3],
    pub(super) rivers: [Buffer; 3],
}

impl Prepared {
    pub fn new(gpu: &Gpu, bake: Bake) -> Self {
        let store = |label, bytes: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                // A world without rivers still needs something to bind.
                contents: if bytes.is_empty() { &[0; 64] } else { bytes },
                usage: BufferUsages::STORAGE,
            })
        };
        Self {
            maps: upload_maps(gpu, &bake),
            rivers: [
                store("reaches", bytemuck::cast_slice(&bake.rivers.reaches)),
                store("river bins", bytemuck::cast_slice(&bake.rivers.bins)),
                store("river lists", bytemuck::cast_slice(&bake.rivers.lists)),
            ],
            bake,
        }
    }
}

fn upload_maps(gpu: &Gpu, bake: &Bake) -> [TextureView; 3] {
    let stride = Padded(bake.size).stride() as u32;
    let make = |label, format, bytes: &[u8]| {
        gpu.device
            .create_texture_with_data(
                &gpu.queue,
                &TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: stride,
                        height: stride,
                        depth_or_array_layers: 6,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                util::TextureDataOrder::LayerMajor,
                bytes,
            )
            .create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            })
    };
    let halves = |data: &[[f32; 4]]| -> Vec<f16> {
        data.iter().flatten().map(|&v| f16::from_f32(v)).collect()
    };
    [
        make(
            "bake height",
            TextureFormat::R32Float,
            bytemuck::cast_slice(&bake.height),
        ),
        make(
            "bake climate",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&bake.climate))),
        ),
        make(
            "bake ground",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&bake.ground))),
        ),
    ]
}

/// What every world shares of the scene's bindings.
pub(super) struct Shared {
    pub luts: [TextureView; 3],
    pub linear: Sampler,
    repeat: Sampler,
    compare: Sampler,
    materials: TextureView,
    shape: TextureView,
}

/// What a group of scene bindings is made of besides what all worlds share.
pub(super) struct Bound<'a> {
    pub frame: &'a Buffer,
    pub tiles: &'a Buffer,
    pub heights: &'a TextureView,
    pub normals: &'a TextureView,
}

impl Shared {
    pub fn new(gpu: &Gpu, luts: [TextureView; 3], linear: Sampler, shape: TextureView) -> Self {
        Self {
            luts,
            linear,
            repeat: sampler(gpu, AddressMode::Repeat, None),
            compare: sampler(
                gpu,
                AddressMode::ClampToEdge,
                Some(CompareFunction::GreaterEqual),
            ),
            materials: materials::paint(gpu),
            shape,
        }
    }

    pub fn layout(gpu: &Gpu) -> Layout {
        gpu.layout(&[
            ("frame", Slot::Uniform),
            ("tiles", Slot::Read),
            ("heights", Slot::DataArray),
            ("normals", Slot::FloatArray),
            ("bake_height", Slot::FloatArray),
            ("bake_climate", Slot::FloatArray),
            ("bake_ground", Slot::FloatArray),
            ("transmittance", Slot::Float),
            ("multi", Slot::Float),
            ("irradiance", Slot::Float),
            ("linear", Slot::Sampler),
            ("repeat", Slot::Sampler),
            ("compare", Slot::Compare),
            ("materials", Slot::FloatArray),
            ("weather_map", Slot::FloatArray),
            ("cloud_shape", Slot::Volume),
        ])
    }

    pub fn bind(
        &self,
        gpu: &Gpu,
        layout: &Layout,
        bound: &Bound,
        maps: &[TextureView; 3],
        weather: &TextureView,
    ) -> BindGroup {
        let view = BindingResource::TextureView;
        gpu.bind(
            layout,
            &[
                ("frame", bound.frame.as_entire_binding()),
                ("tiles", bound.tiles.as_entire_binding()),
                ("heights", view(bound.heights)),
                ("normals", view(bound.normals)),
                ("bake_height", view(&maps[0])),
                ("bake_climate", view(&maps[1])),
                ("bake_ground", view(&maps[2])),
                ("transmittance", view(&self.luts[0])),
                ("multi", view(&self.luts[1])),
                ("irradiance", view(&self.luts[2])),
                ("linear", BindingResource::Sampler(&self.linear)),
                ("repeat", BindingResource::Sampler(&self.repeat)),
                ("compare", BindingResource::Sampler(&self.compare)),
                ("materials", view(&self.materials)),
                ("weather_map", view(weather)),
                ("cloud_shape", view(&self.shape)),
            ],
        )
    }
}

pub(super) fn sampler(
    gpu: &Gpu,
    address: AddressMode,
    compare: Option<CompareFunction>,
) -> Sampler {
    gpu.device.create_sampler(&SamplerDescriptor {
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        compare,
        anisotropy_clamp: if compare.is_none() { 8 } else { 1 },
        ..Default::default()
    })
}
