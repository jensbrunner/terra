//! The planet as the globe paints it, and the plates drawn over it.

use wgpu::*;

use super::{
    common::{ALBEDO, HDR, attachment},
    timer::Timer,
};
use crate::gpu::{Gpu, Layout, Raster, Slot};

struct Pipelines {
    globe: RenderPipeline,
    plates: RenderPipeline,
}

pub struct Globe {
    /// The scene as bound to the globe's maps.
    pub scene: BindGroup,
    strata: Layout,
    strata_group: BindGroup,
    output: TextureFormat,
    pipelines: Pipelines,
}

impl Globe {
    pub fn new(
        gpu: &Gpu,
        scene_layout: &Layout,
        scene: BindGroup,
        strata_map: &TextureView,
        output: TextureFormat,
    ) -> Self {
        let strata = gpu.layout(&[("strata", Slot::FloatArray)]);
        Self {
            scene,
            strata_group: gpu.bind(
                &strata,
                &[("strata", BindingResource::TextureView(strata_map))],
            ),
            pipelines: pipelines(gpu, scene_layout, &strata, output),
            strata,
            output,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout) {
        self.pipelines = pipelines(gpu, scene, &self.strata, self.output);
    }

    /// Draw the whole planet into a G-buffer pass.
    pub fn draw(&self, pass: &mut RenderPass) {
        pass.set_pipeline(&self.pipelines.globe);
        pass.draw(0..3, 0..1);
    }

    pub fn draw_plates(&self, encoder: &mut CommandEncoder, timer: &Timer, target: &TextureView) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("plates"),
            color_attachments: &[attachment(
                target,
                Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            )],
            timestamp_writes: timer.raster("plates"),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.plates);
        pass.set_bind_group(0, &self.scene, &[]);
        pass.set_bind_group(1, &self.strata_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn pipelines(gpu: &Gpu, scene: &Layout, strata: &Layout, output: TextureFormat) -> Pipelines {
    Pipelines {
        globe: gpu.raster(
            &gpu.module("globe"),
            &[scene],
            Raster {
                targets: &[ALBEDO, HDR],
                depth: Some(CompareFunction::Greater),
                ..Default::default()
            },
        ),
        plates: gpu.raster(
            &gpu.module("plates"),
            &[scene, strata],
            Raster {
                targets: &[output],
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                ..Default::default()
            },
        ),
    }
}
