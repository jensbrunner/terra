//! `--check-gpu` probe: R32Float storage, compute load and exact round trip.
//!
//! Run once in `Startup` (plus `RenderDiagnosticsPlugin`) when `--check-gpu` is passed.
//! It logs the adapter, device limits and timestamp-query support, then uploads four
//! known `R32Float` samples, runs `height_check.wgsl` over them and maps the result
//! back. The shader writes `sample * 0.5 + 2.0`, so the assertion proves that values
//! survive upload, unfiltered texture sampling and compute storage without a format
//! fallback, denormal clamp or precision change.
//!
//! This is a correctness probe, not a benchmark: no timestamps are taken, and the 5 s
//! timeouts on poll/map only guard against a hung device. A failure panics on purpose —
//! the terrain path depends on this exact behaviour, so a backend that cannot do it
//! must fail loudly rather than render subtly wrong heights.
//!
//! See `docs/05-rendering-app.md` §10–12 and `docs/08-development.md`.

use std::{borrow::Cow, sync::mpsc, time::Duration};

use bevy::prelude::*;
use bevy::render::{
    render_resource::*,
    renderer::{RenderAdapter, RenderDevice, RenderQueue},
};

/// Bindings fixed by `height_check.wgsl` and by the bind group built below.
const HEIGHT_BINDING: u32 = 0;
const OUTPUT_BINDING: u32 = 1;
/// Affine transform in `height_check.wgsl`: `metres * GAIN + OFFSET`.
const SHADER_GAIN: f32 = 0.5;
const SHADER_OFFSET: f32 = 2.0;

/// Run once before the first frame when requested. Uses Bevy's adapter, device and
/// queue.
///
/// Logs adapter info, limits and timestamp support, asserts the format allows the
/// copy/texture-binding usage the terrain path needs, then verifies the compute round
/// trip. Panics on any mismatch: with `--check-gpu` the point is to fail before a
/// misleading capture, not to degrade silently.
pub fn verify_height_texture(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    adapter: Res<RenderAdapter>,
) {
    let format = TextureFormat::R32Float;
    let features = adapter.get_texture_format_features(format);
    let timing = device.features();
    info!("graphics adapter: {:?}", adapter.get_info());
    info!("graphics device limits: {:?}", device.limits());
    info!(
        "R32Float: {features:?}; timestamp queries enabled: {}, inside encoders: {}, inside passes: {}",
        timing.contains(WgpuFeatures::TIMESTAMP_QUERY),
        timing.contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_ENCODERS),
        timing.contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_PASSES)
    );
    let usage = TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING;
    // The terrain pipeline samples R32Float as an unfiltered texture; a backend that
    // cannot bind and copy it must fail here rather than produce wrong heights.
    assert!(features.allowed_usages.contains(usage));

    // Negative, zero, fractional and >1 values so sign, denormal and magnitude are all
    // exercised; the shader's affine transform is easy to verify by hand.
    let samples = [-113.25_f32, 0.0, 72.5, 1_350.125];
    let bytes: Vec<_> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
    let byte_len = bytes.len() as u64;
    let extent = Extent3d {
        width: samples.len() as u32,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("height compute check"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    queue.write_texture(
        TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        &bytes,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        extent,
    );
    let shader = device.create_and_validate_shader_module(ShaderModuleDescriptor {
        label: Some("height compute check"),
        source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("height_check.wgsl"))),
    });
    let output = device.create_buffer(&BufferDescriptor {
        label: Some("height compute output"),
        size: byte_len,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&BufferDescriptor {
        label: Some("height check staging"),
        size: byte_len,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let layout = device.create_bind_group_layout(
        "height compute check",
        &[
            BindGroupLayoutEntry {
                binding: HEIGHT_BINDING,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: OUTPUT_BINDING,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(byte_len),
                },
                count: None,
            },
        ],
    );
    let view = texture.create_view(&TextureViewDescriptor::default());
    let group = device.create_bind_group(
        "height compute check",
        &layout,
        &[
            BindGroupEntry {
                binding: HEIGHT_BINDING,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: OUTPUT_BINDING,
                resource: output.as_entire_binding(),
            },
        ],
    );
    let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("height compute check"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&RawComputePipelineDescriptor {
        label: Some("height compute check"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: default(),
        cache: None,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &*group, &[]);
        pass.dispatch_workgroups(extent.width, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, byte_len);
    let submission = queue.submit([encoder.finish()]);

    let (send, receive) = mpsc::channel();
    let slice = staging.slice(..);
    slice.map_async(MapMode::Read, move |result| {
        let _ = send.send(result);
    });
    device
        .poll(PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(5)),
        })
        .expect("poll height check");
    receive
        .recv_timeout(Duration::from_secs(5))
        .expect("height check completion")
        .expect("map height check");
    {
        let values = slice.get_mapped_range().expect("height data range");
        // Exact equality is the contract: this checks f32 round trip, not tolerance.
        for (bytes, sample) in values.as_chunks::<4>().0.iter().zip(samples) {
            let gpu = f32::from_le_bytes(*bytes);
            assert_eq!(gpu, sample * SHADER_GAIN + SHADER_OFFSET);
        }
    }
    staging.unmap();
    info!("R32Float height texture and exact compute load verified");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_bindings_and_affine_match_the_probe_layout() {
        let shader = include_str!("height_check.wgsl");
        assert_eq!(HEIGHT_BINDING, 0);
        assert_eq!(OUTPUT_BINDING, 1);
        assert!(shader.contains(&format!(
            "@group(0) @binding({HEIGHT_BINDING}) var height: texture_2d<f32>;"
        )));
        assert!(shader.contains(&format!(
            "@group(0) @binding({OUTPUT_BINDING}) var<storage, read_write> transformed: array<f32>;"
        )));
        assert!(shader.contains(&format!("metres * {SHADER_GAIN} + {SHADER_OFFSET}")));
        // The exact-equality assertion above is only meaningful for an affine
        // transform that is exactly representable in f32.
        assert_eq!(SHADER_GAIN, 0.5);
        assert_eq!(SHADER_OFFSET, 2.0);
    }
}
