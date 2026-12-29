//! From light to the screen: exposure, the blend with the frames before, and the display
//! transform.

use wgpu::*;

use super::{
    common::{HDR, screen, target},
    timer::Timer,
};
use crate::gpu::{Gpu, Layout, Raster, Slot};

struct Layouts {
    expose: Layout,
    taa: Layout,
    post: Layout,
}

struct Pipelines {
    expose: ComputePipeline,
    taa: RenderPipeline,
    post: RenderPipeline,
}

/// The images of earlier frames, and the groups that read them.
pub struct History {
    history: [TextureView; 2],
    expose: BindGroup,
    /// Indexed by the history image being written.
    taa: [BindGroup; 2],
    post: [BindGroup; 2],
}

pub struct Post {
    layouts: Layouts,
    pipelines: Pipelines,
    output: TextureFormat,
    exposure: Buffer,
}

impl Post {
    pub fn new(gpu: &Gpu, scene: &Layout, output: TextureFormat) -> Self {
        let layouts = Layouts {
            expose: gpu.layout(&[("hdr", Slot::Float), ("exposure", Slot::Write)]),
            taa: gpu.layout(&[
                ("current", Slot::Float),
                ("history", Slot::Float),
                ("exposure", Slot::Read),
            ]),
            post: gpu.layout(&[("hdr", Slot::Float), ("exposure", Slot::Read)]),
        };
        Self {
            pipelines: pipelines(gpu, scene, &layouts, output),
            layouts,
            output,
            exposure: gpu.buffer(
                "exposure",
                16,
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            ),
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout) {
        self.pipelines = pipelines(gpu, scene, &self.layouts, self.output);
    }

    /// Images for a screen of `output` pixels, lit in `hdr`.
    pub fn resize(&self, gpu: &Gpu, output: [u32; 2], hdr: &TextureView) -> History {
        let history = [
            target(gpu, "history a", HDR, output),
            target(gpu, "history b", HDR, output),
        ];
        let view = BindingResource::TextureView;
        let exposure = || ("exposure", self.exposure.as_entire_binding());
        History {
            expose: gpu.bind(&self.layouts.expose, &[("hdr", view(hdr)), exposure()]),
            taa: [1, 0].map(|old: usize| {
                gpu.bind(
                    &self.layouts.taa,
                    &[
                        ("current", view(hdr)),
                        ("history", view(&history[old])),
                        exposure(),
                    ],
                )
            }),
            post: [0, 1].map(|new: usize| {
                gpu.bind(
                    &self.layouts.post,
                    &[("hdr", view(&history[new])), exposure()],
                )
            }),
            history,
        }
    }

    /// Onto `screen_view`. `frame` alternates which history image is written. Readback is measured
    /// against `measured`, the scene of the land; the rest sees `scene`.
    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        [scene, measured]: [&BindGroup; 2],
        images: &History,
        frame: u32,
        screen_view: &TextureView,
    ) {
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("expose"),
                timestamp_writes: timer.compute("expose"),
            });
            pass.set_pipeline(&self.pipelines.expose);
            pass.set_bind_group(0, measured, &[]);
            pass.set_bind_group(1, &images.expose, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        let new = frame as usize % 2;
        screen(
            encoder,
            timer,
            "taa",
            &self.pipelines.taa,
            &[scene, &images.taa[new]],
            &images.history[new],
        );
        screen(
            encoder,
            timer,
            "post",
            &self.pipelines.post,
            &[scene, &images.post[new]],
            screen_view,
        );
    }
}

fn pipelines(gpu: &Gpu, scene: &Layout, layouts: &Layouts, output: TextureFormat) -> Pipelines {
    let raster = |name: &str, layout: &Layout, format| {
        gpu.raster(
            &gpu.module(name),
            &[scene, layout],
            Raster {
                targets: &[format],
                ..Default::default()
            },
        )
    };
    Pipelines {
        expose: gpu.compute(&gpu.module("expose"), "measure", &[scene, &layouts.expose]),
        taa: raster("taa", &layouts.taa, HDR),
        post: raster("post", &layouts.post, output),
    }
}
