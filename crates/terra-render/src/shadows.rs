//! The cascaded shadow map: what stands between the ground and the sun.

use glam::{DVec3, Mat4};
use wgpu::*;

use super::{
    View,
    common::{DEPTH, depth_attachment},
    tiles::{Tiles, runs},
    timer::Timer,
};
use crate::{
    flora::Flora,
    gpu::{Gpu, Layout, Raster, Slot, layer_view},
    tree::Leaf,
};

pub const CASCADES: usize = 6;
pub const SIZE: u32 = 2048;
/// Share of a cascade its shadows are surely read from, less what `sunlight.wgsl` hands over.
const SURE: f32 = 0.87;

/// Where the cascades of one frame lie.
pub struct Fit {
    /// Camera-relative light matrices.
    pub clips: [Mat4; CASCADES],
    /// Half extents in metres.
    pub extents: [f64; CASCADES],
    /// Whether shadows apply at all.
    pub applies: bool,
}

impl Fit {
    pub fn new(view: &View) -> Self {
        let camera = &view.camera;
        let first = (view.clearance * 1.3).clamp(35.0, 60_000.0);
        let last = (first * 150.0).clamp(45_000.0, 300_000.0);
        let sun = view.sun;
        let right = sun.any_orthonormal_vector();
        let up = sun.cross(right);
        let mut extents = [0.0; CASCADES];
        let clips = std::array::from_fn(|c| {
            let extent = first * (last / first).powf(c as f64 / (CASCADES - 1) as f64);
            extents[c] = extent;
            let texel = 2.0 * extent / f64::from(SIZE);
            // Look ahead, and move in whole texels of a planet-fixed grid so edges hold still.
            let center = camera.position + camera.forward * extent * 0.7;
            let snap = |axis: DVec3| {
                let at = center.dot(axis);
                (at / texel).round() * texel - camera.position.dot(axis)
            };
            let depth = extent + 15_000.0;
            let row = |axis: DVec3, scale: f64, offset: f64| {
                (axis * scale).as_vec3().extend((offset * scale) as f32)
            };
            let toward = (center - camera.position).dot(sun);
            let z = row(sun, 0.5 / depth, -toward) + glam::Vec4::W * 0.5;
            Mat4::from_cols(
                row(right, 1.0 / extent, -snap(right)),
                row(up, 1.0 / extent, -snap(up)),
                z,
                glam::Vec4::W,
            )
            .transpose()
        });
        Self {
            clips,
            extents,
            applies: view.clearance < 300_000.0,
        }
    }

    /// Width of a texel in metres.
    pub fn texels(&self) -> [f32; CASCADES] {
        self.extents.map(|e| (2.0 * e / f64::from(SIZE)) as f32)
    }
}

pub struct Shadows {
    pub map: TextureView,
    cascade: Layout,
    cascades: Vec<(TextureView, BindGroup)>,
    pipeline: RenderPipeline,
}

impl Shadows {
    pub fn new(gpu: &Gpu, scene: &Layout) -> Self {
        let cascade = gpu.layout(&[("cascade", Slot::Uniform)]);
        let shadows = gpu.texture(
            "shadow map",
            [SIZE, SIZE, CASCADES as u32],
            DEPTH,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        let cascades = (0..CASCADES as u32)
            .map(|c| {
                let index = gpu.filled(
                    "cascade",
                    bytemuck::bytes_of(&[c, 0, 0, 0]),
                    BufferUsages::UNIFORM,
                );
                (
                    layer_view(&shadows, c),
                    gpu.bind(&cascade, &[("cascade", index.as_entire_binding())]),
                )
            })
            .collect();
        Self {
            map: shadows.create_view(&Default::default()),
            pipeline: pipeline(gpu, scene, &cascade),
            cascade,
            cascades,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout) {
        self.pipeline = pipeline(gpu, scene, &self.cascade);
    }

    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        scene: &BindGroup,
        fit: &Fit,
        leaves: &[Leaf],
        (tiles, flora): (&Tiles, &Flora),
    ) {
        for (c, (layer, group)) in self.cascades.iter().enumerate() {
            let casters = runs(leaves, |center, radius| {
                let p = fit.clips[c] * center.extend(1.0);
                let r = 1.0 + radius / fit.extents[c] as f32;
                // What lies wholly inside the next finer cascade throws its shadow there.
                let covered = c > 0 && {
                    let p = fit.clips[c - 1] * center.extend(1.0);
                    let r = SURE - radius / fit.extents[c - 1] as f32;
                    p.x.abs() < r && p.y.abs() < r
                };
                p.x.abs() < r && p.y.abs() < r && !covered
            });
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("shadow"),
                depth_stencil_attachment: Some(depth_attachment(layer, true)),
                timestamp_writes: timer.raster("shadow"),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, group, &[]);
            tiles.draw_runs(&mut pass, &casters, c > 1);
            flora.draw_shadow(&mut pass, c as u32);
        }
    }
}

fn pipeline(gpu: &Gpu, scene: &Layout, cascade: &Layout) -> RenderPipeline {
    gpu.raster(
        &gpu.module("shadow"),
        &[scene, cascade],
        Raster {
            fragment: None,
            depth: Some(CompareFunction::Greater),
            ..Default::default()
        },
    )
}
