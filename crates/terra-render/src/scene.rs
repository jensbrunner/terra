//! What every pass can see: group 0 of `scene.wgsl`, and the land it is bound to.

use half::f16;
use terra_world::sphere::Padded;
use wgpu::{util::DeviceExt, *};

use terra_world::carve::Maps;

use crate::{
    gpu::{Gpu, Layout, Slot},
    materials,
};

/// Everything the renderer needs of one baked world. Made on any thread.
pub struct Uploaded {
    pub(super) maps: Maps,
    pub(super) textures: [TextureView; 3],
    pub(super) rivers: [Buffer; 3],
}

impl Uploaded {
    pub fn new(gpu: &Gpu, maps: Maps) -> Self {
        let store = |label, bytes: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                // A world without rivers still needs something to bind.
                contents: if bytes.is_empty() { &[0; 64] } else { bytes },
                usage: BufferUsages::STORAGE,
            })
        };
        Self {
            textures: upload_maps(gpu, &maps),
            rivers: [
                store("reaches", bytemuck::cast_slice(&maps.rivers.reaches)),
                store("river bins", bytemuck::cast_slice(&maps.rivers.bins)),
                store("river lists", bytemuck::cast_slice(&maps.rivers.lists)),
            ],
            maps,
        }
    }
}

fn upload_maps(gpu: &Gpu, maps: &Maps) -> [TextureView; 3] {
    let stride = Padded(maps.size).stride() as u32;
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
            "maps height",
            TextureFormat::R32Float,
            bytemuck::cast_slice(&maps.height),
        ),
        make(
            "maps climate",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&maps.climate))),
        ),
        make(
            "maps ground",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&maps.ground))),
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
            ("land_height", Slot::FloatArray),
            ("land_climate", Slot::FloatArray),
            ("land_ground", Slot::FloatArray),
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
                ("land_height", view(&maps[0])),
                ("land_climate", view(&maps[1])),
                ("land_ground", view(&maps[2])),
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
