//! The sky: its lookup tables, the clouds, and the dome of it the water mirrors.

use wgpu::*;

use super::{
    common::{HDR, attachment, screen, target},
    timer::Timer,
};
use crate::gpu::{Gpu, Layout, Raster, Slot, dispatch};

/// Transmittance, multiple scattering and irradiance, worked out once.
pub fn luts(gpu: &Gpu, linear: &Sampler) -> [TextureView; 3] {
    let store = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
    let lut = |label, w, h| {
        gpu.texture(label, [w, h, 1], HDR, store)
            .create_view(&Default::default())
    };
    let luts = [
        lut("transmittance", 256, 64),
        lut("multiple scattering", 32, 32),
        lut("irradiance", 64, 32),
    ];
    build_luts(gpu, &luts, linear);
    luts
}

fn build_luts(gpu: &Gpu, luts: &[TextureView; 3], linear: &Sampler) {
    let module = gpu.module("luts");
    let view = BindingResource::TextureView;
    // One output at a time, so no pass reads a texture it also writes.
    let spare = |w, h| {
        gpu.texture(
            "spare",
            [w, h, 1],
            HDR,
            TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default())
    };
    let tiny = spare(4, 4);
    let spares = [spare(256, 64), spare(32, 32), spare(64, 32)];
    let write = gpu.layout(&[
        ("transmittance_out", Slot::Store(HDR)),
        ("multi_out", Slot::Store(HDR)),
        ("irradiance_out", Slot::Store(HDR)),
    ]);
    let read = gpu.layout(&[
        ("transmittance", Slot::Float),
        ("multi", Slot::Float),
        ("linear", Slot::Sampler),
    ]);
    for (i, (entry, size)) in [
        ("build_transmittance", [256_u32, 64]),
        ("build_multi", [32, 32]),
        ("build_irradiance", [64, 32]),
    ]
    .into_iter()
    .enumerate()
    {
        let out = |k| view(if k == i { &luts[k] } else { &spares[k] });
        let input = |k: usize| view(if k < i { &luts[k] } else { &spares[2] });
        let [a, b, c] = if i == 2 {
            [view(&spares[0]), view(&spares[1]), view(&luts[2])]
        } else {
            [out(0), out(1), view(&tiny)]
        };
        let outputs = gpu.bind(
            &write,
            &[
                ("transmittance_out", a),
                ("multi_out", b),
                ("irradiance_out", c),
            ],
        );
        let inputs = gpu.bind(
            &read,
            &[
                ("transmittance", input(0)),
                ("multi", input(1)),
                ("linear", BindingResource::Sampler(linear)),
            ],
        );
        let pipeline = gpu.compute(&module, entry, &[&write, &read]);
        gpu.submit(|encoder| {
            let groups = [size[0].div_ceil(8), size[1].div_ceil(8), 1];
            dispatch(encoder, &pipeline, 0, &[&outputs, &inputs], groups);
        });
    }
}

struct Pipelines {
    clouds: RenderPipeline,
    mirror: RenderPipeline,
}

/// The half-size pictures of the clouds, and what they are drawn against.
pub struct Clouds {
    pub light: TextureView,
    pub place: TextureView,
    pub group: BindGroup,
}

pub struct Sky {
    pub mirror: TextureView,
    clouds: Layout,
    nothing: Layout,
    empty: BindGroup,
    pipelines: Pipelines,
}

impl Sky {
    pub fn new(gpu: &Gpu, scene: &Layout, stored: &Layout) -> Self {
        let clouds = gpu.layout(&[("depth", Slot::Depth)]);
        let nothing = gpu.layout(&[]);
        Self {
            mirror: target(gpu, "sky mirror", HDR, [256, 96]),
            empty: gpu.bind(&nothing, &[]),
            pipelines: pipelines(gpu, [scene, &clouds, &nothing, stored]),
            clouds,
            nothing,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout, stored: &Layout) {
        self.pipelines = pipelines(gpu, [scene, &self.clouds, &self.nothing, stored]);
    }

    /// Images for a picture of `size` with that depth.
    pub fn resize(&self, gpu: &Gpu, size: [u32; 2], depth: &TextureView) -> Clouds {
        let half = size.map(|s| s.div_ceil(2));
        Clouds {
            light: target(gpu, "cloud light", HDR, half),
            place: target(gpu, "cloud place", HDR, half),
            group: gpu.bind(
                &self.clouds,
                &[("depth", BindingResource::TextureView(depth))],
            ),
        }
    }

    pub fn draw_clouds(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        [scene, stored]: [&BindGroup; 2],
        clouds: &Clouds,
    ) {
        let clear = Operations {
            load: LoadOp::Clear(Color::BLACK),
            store: StoreOp::Store,
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("clouds"),
            color_attachments: &[
                attachment(&clouds.light, clear),
                attachment(&clouds.place, clear),
            ],
            timestamp_writes: timer.raster("clouds"),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.clouds);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, &clouds.group, &[]);
        pass.set_bind_group(2, stored, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn draw_mirror(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        [scene, stored]: [&BindGroup; 2],
    ) {
        screen(
            encoder,
            timer,
            "mirror",
            &self.pipelines.mirror,
            &[scene, &self.empty, stored],
            &self.mirror,
        );
    }
}

fn pipelines(gpu: &Gpu, [scene, clouds, nothing, stored]: [&Layout; 4]) -> Pipelines {
    Pipelines {
        clouds: gpu.raster(
            &gpu.module("clouds"),
            &[scene, clouds, stored],
            Raster {
                targets: &[HDR, HDR],
                ..Default::default()
            },
        ),
        mirror: gpu.raster(
            &gpu.module("mirror"),
            &[scene, nothing, stored],
            Raster {
                targets: &[HDR],
                ..Default::default()
            },
        ),
    }
}
