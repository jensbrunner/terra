//! Lighting: the G-buffer, and the pass that turns it into light.

use wgpu::*;

use super::{
    common::{ALBEDO, DEPTH, HDR, screen, target},
    sky::Clouds,
    timer::Timer,
};
use crate::{
    gpu::{Gpu, Layout, Raster, Slot},
    ocean::Ocean,
};

/// What the ground is drawn into.
pub struct GBuffer {
    pub albedo: TextureView,
    pub normal: TextureView,
    pub depth: TextureView,
}

impl GBuffer {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Self {
        Self {
            albedo: target(gpu, "albedo", ALBEDO, size),
            normal: target(gpu, "normal", HDR, size),
            depth: target(gpu, "depth", DEPTH, size),
        }
    }
}

/// The lit picture, and what it is made from.
pub struct Lit {
    pub hdr: TextureView,
    group: BindGroup,
}

pub struct Light {
    layout: Layout,
    pipeline: RenderPipeline,
}

impl Light {
    pub fn new(gpu: &Gpu, scene: &Layout, stored: &Layout) -> Self {
        let layout = gpu.layout(&[
            ("shadow_map", Slot::DepthArray),
            ("gbuffer_albedo", Slot::Float),
            ("gbuffer_normal", Slot::Float),
            ("depth", Slot::Depth),
            ("cloud_light", Slot::Float),
            ("cloud_place", Slot::Float),
            Ocean::SLOTS[0],
            Ocean::SLOTS[1],
            Ocean::SLOTS[2],
            Ocean::SLOTS[3],
            ("mirror", Slot::Float),
        ]);
        Self {
            pipeline: pipeline(gpu, [scene, &layout, stored]),
            layout,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout, stored: &Layout) {
        self.pipeline = pipeline(gpu, [scene, &self.layout, stored]);
    }

    pub fn resize(
        &self,
        gpu: &Gpu,
        size: [u32; 2],
        gbuffer: &GBuffer,
        clouds: &Clouds,
        [shadows, mirror]: [&TextureView; 2],
        ocean: &Ocean,
    ) -> Lit {
        let view = BindingResource::TextureView;
        let [sea, waves, lace, charts] = ocean.resources();
        Lit {
            hdr: target(gpu, "hdr", HDR, size),
            group: gpu.bind(
                &self.layout,
                &[
                    ("shadow_map", view(shadows)),
                    ("gbuffer_albedo", view(&gbuffer.albedo)),
                    ("gbuffer_normal", view(&gbuffer.normal)),
                    ("depth", view(&gbuffer.depth)),
                    ("cloud_light", view(&clouds.light)),
                    ("cloud_place", view(&clouds.place)),
                    sea,
                    waves,
                    lace,
                    charts,
                    ("mirror", view(mirror)),
                ],
            ),
        }
    }

    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        [scene, stored]: [&BindGroup; 2],
        lit: &Lit,
    ) {
        screen(
            encoder,
            timer,
            "light",
            &self.pipeline,
            &[scene, &lit.group, stored],
            &lit.hdr,
        );
    }
}

fn pipeline(gpu: &Gpu, layouts: [&Layout; 3]) -> RenderPipeline {
    gpu.raster(
        &gpu.module("light"),
        &layouts,
        Raster {
            targets: &[HDR],
            ..Default::default()
        },
    )
}
