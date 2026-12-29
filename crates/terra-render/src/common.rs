//! Formats and attachments the passes share.

use wgpu::*;

use super::timer::Timer;

pub const HDR: TextureFormat = TextureFormat::Rgba16Float;
pub const DEPTH: TextureFormat = TextureFormat::Depth32Float;
pub const ALBEDO: TextureFormat = TextureFormat::Rgba8UnormSrgb;

pub fn attachment(
    view: &TextureView,
    ops: Operations<Color>,
) -> Option<RenderPassColorAttachment<'_>> {
    Some(RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops,
    })
}

pub fn depth_attachment(view: &TextureView, fresh: bool) -> RenderPassDepthStencilAttachment<'_> {
    RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(Operations {
            load: if fresh {
                LoadOp::Clear(0.0)
            } else {
                LoadOp::Load
            },
            store: StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

/// One full-screen pass into `target`, timed under its name.
pub fn screen(
    encoder: &mut CommandEncoder,
    timer: &Timer,
    label: &'static str,
    pipeline: &RenderPipeline,
    groups: &[&BindGroup],
    target: &TextureView,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[attachment(
            target,
            Operations {
                load: LoadOp::Clear(Color::BLACK),
                store: StoreOp::Store,
            },
        )],
        timestamp_writes: timer.raster(label),
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    for (k, &group) in (0..).zip(groups) {
        pass.set_bind_group(k, group, &[]);
    }
    pass.draw(0..3, 0..1);
}

/// An image a pass draws into and a later one reads.
pub fn target(
    gpu: &crate::gpu::Gpu,
    label: &str,
    format: TextureFormat,
    size: [u32; 2],
) -> TextureView {
    gpu.texture(
        label,
        [size[0], size[1], 1],
        format,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&Default::default())
}
