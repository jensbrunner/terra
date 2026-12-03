use std::{borrow::Cow, sync::mpsc, time::Duration};

use bevy::prelude::*;
use bevy::render::{
    render_resource::*,
    renderer::{RenderAdapter, RenderDevice, RenderQueue},
};

/// Run once before the first frame when requested. Uses Bevy's adapter, device and queue.
pub fn verify_height_texture(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    adapter: Res<RenderAdapter>,
) {
    let format = TextureFormat::R32Float;
    let features = adapter.get_texture_format_features(format);
    info!("graphics adapter: {:?}", adapter.get_info());
    info!("graphics device limits: {:?}", device.limits());
    info!(
        "R32Float: {features:?}; timestamp queries enabled: {}",
        device.features().contains(WgpuFeatures::TIMESTAMP_QUERY)
    );
    let usage = TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING;
    assert!(features.allowed_usages.contains(usage));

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
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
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
                binding: 0,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 1,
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
        for (bytes, sample) in values.chunks_exact(4).zip(samples) {
            let gpu = f32::from_le_bytes(bytes.try_into().unwrap());
            assert_eq!(gpu, sample * 0.5 + 2.0);
        }
    }
    staging.unmap();
    info!("R32Float height texture and exact compute load verified");
}
