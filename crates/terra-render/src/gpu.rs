//! Thin wgpu layer: device setup, shader includes, and bindings by the names the shaders give them.

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use wgpu::{naga, util::DeviceExt, *};

use crate::constants;

#[derive(Clone)]
pub struct Gpu {
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
    pub shaders: Shaders,
    /// Held while something is worked out in the background.
    background: Arc<Mutex<()>>,
}

/// Bytes handed to the card at once by the `trickled` ones; a multiple of what buffers are copied in.
const SLICE: usize = 2 << 20;

impl Gpu {
    pub fn new(instance: &Instance, surface: Option<&Surface>) -> Self {
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            compatible_surface: surface,
            ..Default::default()
        }))
        .expect("no compatible GPU");
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            label: Some("terra"),
            // The last lets shaders write textures of two bytes a voxel.
            required_features: Features::FLOAT32_FILTERABLE
                | Features::TIMESTAMP_QUERY
                | Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
            required_limits: Limits {
                max_texture_array_layers: limits.max_texture_array_layers.min(2048),
                max_buffer_size: limits.max_buffer_size.min(2 << 30),
                max_storage_buffer_binding_size:
                    limits.max_storage_buffer_binding_size.min(1 << 30),
                max_sampled_textures_per_shader_stage: 32,
                max_storage_buffers_per_shader_stage:
                    limits.max_storage_buffers_per_shader_stage.min(16),
                ..Limits::default()
            },
            ..Default::default()
        }))
        .expect("create GPU device");
        Self {
            adapter,
            device,
            queue,
            shaders: Shaders::default(),
            background: Arc::default(),
        }
    }

    pub fn module(&self, name: &str) -> Module {
        let source = self.shaders.source(name);
        // A shader that does not parse gets its message from the device, below.
        let globals = naga::front::wgsl::parse_str(&source).map_or_else(
            |_| Vec::new(),
            |module| {
                module
                    .global_variables
                    .iter()
                    .filter_map(|(_, v)| {
                        let at = v.binding?;
                        Some((at.group, at.binding, v.name.clone()?))
                    })
                    .collect()
            },
        );
        Module {
            raw: self.device.create_shader_module(ShaderModuleDescriptor {
                label: Some(name),
                source: ShaderSource::Wgsl(source.into()),
            }),
            name: name.to_owned(),
            globals,
        }
    }

    pub fn texture(
        &self,
        label: &str,
        size: [u32; 3],
        format: TextureFormat,
        usage: TextureUsages,
    ) -> Texture {
        self.device
            .create_texture(&descriptor(label, size, 1, format, usage))
    }

    /// A texture with smaller copies of itself; in three dimensions if asked.
    pub fn mipped(
        &self,
        label: &str,
        size: [u32; 3],
        levels: u32,
        dimension: TextureDimension,
        format: TextureFormat,
        usage: TextureUsages,
    ) -> Texture {
        self.device.create_texture(&TextureDescriptor {
            dimension,
            ..descriptor(label, size, levels, format, usage)
        })
    }

    /// A texture to sample, holding these texels: layer by layer, each with all its levels.
    pub fn painted(
        &self,
        label: &str,
        size: [u32; 3],
        levels: u32,
        format: TextureFormat,
        texels: &[u8],
    ) -> Texture {
        self.device.create_texture_with_data(
            &self.queue,
            &descriptor(label, size, levels, format, TextureUsages::TEXTURE_BINDING),
            util::TextureDataOrder::LayerMajor,
            texels,
        )
    }

    /// Like [`Self::painted`] with one level, but handed over in slices with pauses between, from a
    /// thread in the background: all at once a large one holds up the picture.
    pub fn trickled(
        &self,
        label: &str,
        size: [u32; 3],
        format: TextureFormat,
        texels: &[u8],
    ) -> Texture {
        let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        let texture = self.texture(label, size, format, usage);
        let [width, height, layers] = size;
        let row = texels.len() / (height * layers) as usize;
        let rows = (SLICE / row).clamp(1, height as usize);
        for (layer, image) in (0..).zip(texels.chunks(row * height as usize)) {
            for (k, slice) in (0..).zip(image.chunks(row * rows)) {
                self.queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: Origin3d {
                            x: 0,
                            y: k * rows as u32,
                            z: layer,
                        },
                        aspect: TextureAspect::All,
                    },
                    slice,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row as u32),
                        rows_per_image: None,
                    },
                    Extent3d {
                        width,
                        height: (slice.len() / row) as u32,
                        depth_or_array_layers: 1,
                    },
                );
                self.pause();
            }
        }
        texture
    }

    /// A storage buffer filled the same way.
    pub fn trickled_buffer(&self, label: &str, bytes: &[u8]) -> Buffer {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let buffer = self.buffer(label, bytes.len() as u64, usage);
        for (k, slice) in (0..).zip(bytes.chunks(SLICE)) {
            self.queue.write_buffer(&buffer, k * SLICE as u64, slice);
            self.pause();
        }
        buffer
    }

    fn pause(&self) {
        self.queue.submit([]);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    /// A buffer that starts with these bytes.
    pub fn filled(&self, label: &str, bytes: &[u8], usage: BufferUsages) -> Buffer {
        self.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage,
        })
    }

    /// Record some work and hand it to the GPU.
    /// Hold this over every portion of work in the background.
    pub(crate) fn busy(&self) -> MutexGuard<'_, ()> {
        self.background.lock().expect("the background thread")
    }

    /// Fit the window's images to it. That needs an idle GPU, so background work pauses.
    pub fn configure(&self, surface: &Surface, config: &SurfaceConfiguration) {
        let _held = self.busy();
        surface.configure(&self.device, config);
    }

    pub fn submit(&self, record: impl FnOnce(&mut CommandEncoder)) {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        record(&mut encoder);
        self.queue.submit([encoder.finish()]);
    }

    /// Have `source` copied, at this point of the work, to a new buffer that can be read.
    pub fn copy_out(&self, encoder: &mut CommandEncoder, source: &Buffer) -> Buffer {
        let read = self.buffer(
            "read back",
            source.size(),
            BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        );
        encoder.copy_buffer_to_buffer(source, 0, &read, 0, source.size());
        read
    }

    pub fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Buffer {
        self.device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    pub fn layout(&self, slots: &[(&'static str, Slot)]) -> Layout {
        let entries: Vec<_> = slots
            .iter()
            .enumerate()
            .map(|(i, (_, slot))| slot.entry(i as u32))
            .collect();
        Layout {
            raw: self
                .device
                .create_bind_group_layout(&BindGroupLayoutDescriptor {
                    label: None,
                    entries: &entries,
                }),
            names: slots.iter().map(|s| s.0).collect(),
        }
    }

    /// Bind each resource to the slot of its name, in whatever order they come.
    pub fn bind(&self, layout: &Layout, resources: &[(&str, BindingResource)]) -> BindGroup {
        assert_eq!(resources.len(), layout.names.len(), "{:?}", layout.names);
        let entries: Vec<_> = layout
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| BindGroupEntry {
                binding: i as u32,
                resource: resources
                    .iter()
                    .find(|(n, _)| n == name)
                    .unwrap_or_else(|| panic!("nothing to bind to {name}"))
                    .1
                    .clone(),
            })
            .collect();
        self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout.raw,
            entries: &entries,
        })
    }

    /// The layout of a pipeline, after making sure the shader means by each binding what the
    /// layout calls it.
    fn pipeline_layout(&self, module: &Module, groups: &[&Layout]) -> PipelineLayout {
        for (group, binding, name) in &module.globals {
            let there = groups
                .get(*group as usize)
                .and_then(|g| g.names.get(*binding as usize));
            if let Some(there) = there {
                assert_eq!(
                    there, name,
                    "{}.wgsl, group {group}, binding {binding}",
                    module.name
                );
            }
        }
        let groups: Vec<_> = groups.iter().map(|g| Some(&g.raw)).collect();
        self.device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
    }

    pub fn compute(&self, module: &Module, entry: &str, groups: &[&Layout]) -> ComputePipeline {
        self.device
            .create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&self.pipeline_layout(module, groups)),
                module: &module.raw,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
    }

    pub fn raster(&self, module: &Module, groups: &[&Layout], options: Raster) -> RenderPipeline {
        let targets: Vec<_> = options
            .targets
            .iter()
            .map(|format| {
                Some(ColorTargetState {
                    format: *format,
                    blend: options.blend,
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        self.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(options.vertex),
                layout: Some(&self.pipeline_layout(module, groups)),
                vertex: VertexState {
                    module: &module.raw,
                    entry_point: Some(options.vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState {
                    cull_mode: options.cull,
                    unclipped_depth: false,
                    ..Default::default()
                },
                depth_stencil: options.depth.map(|compare| DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: options.bias,
                }),
                multisample: Default::default(),
                fragment: options.fragment.map(|entry| FragmentState {
                    module: &module.raw,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

fn descriptor(
    label: &str,
    size: [u32; 3],
    levels: u32,
    format: TextureFormat,
    usage: TextureUsages,
) -> TextureDescriptor<'_> {
    TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: size[2],
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    }
}

/// The whole of a texture as an array, even one of a single layer.
pub fn array_view(texture: &Texture) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// One level of a flat array or of a volume.
pub fn mip_view(texture: &Texture, level: u32) -> TextureView {
    let flat = texture.dimension() == TextureDimension::D2;
    texture.create_view(&TextureViewDescriptor {
        dimension: flat.then_some(TextureViewDimension::D2Array),
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

/// The largest level of one layer, to draw into.
pub fn layer_view(texture: &Texture, layer: u32) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        mip_level_count: Some(1),
        ..Default::default()
    })
}

/// One compute pass: `groups` are bound from index `first` on.
pub fn dispatch(
    encoder: &mut CommandEncoder,
    pipeline: &ComputePipeline,
    first: u32,
    groups: &[&BindGroup],
    [x, y, z]: [u32; 3],
) {
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    for (index, group) in (first..).zip(groups) {
        pass.set_bind_group(index, *group, &[]);
    }
    pass.dispatch_workgroups(x, y, z);
}

/// Hand what a buffer of [`Gpu::copy_out`] holds to `then`, once the GPU has got there.
pub fn on_read<T: bytemuck::Pod>(read: Buffer, then: impl FnOnce(Vec<T>) + Send + 'static) {
    let mapped = read.clone();
    read.map_async(MapMode::Read, .., move |result| {
        result.expect("map readback");
        let view = mapped.get_mapped_range(..).expect("mapped range");
        then(bytemuck::pod_collect_to_vec(&view));
    });
}

pub struct Module {
    raw: ShaderModule,
    name: String,
    /// Group, binding and name of everything it declares to be bound.
    globals: Vec<(u32, u32, String)>,
}

/// A bind group layout that knows what each of its slots is called.
pub struct Layout {
    raw: BindGroupLayout,
    names: Vec<&'static str>,
}

pub struct Raster<'a> {
    pub vertex: &'a str,
    pub fragment: Option<&'a str>,
    pub targets: &'a [TextureFormat],
    pub depth: Option<CompareFunction>,
    pub cull: Option<Face>,
    pub blend: Option<BlendState>,
    pub bias: DepthBiasState,
}

impl Default for Raster<'_> {
    fn default() -> Self {
        Self {
            vertex: "vertex",
            fragment: Some("fragment"),
            targets: &[],
            depth: None,
            cull: None,
            blend: None,
            bias: DepthBiasState::default(),
        }
    }
}

/// One binding of a layout; its index is its position in the list.
#[derive(Clone, Copy)]
pub enum Slot {
    Uniform,
    Read,
    Write,
    Float,
    FloatArray,
    DataArray,
    WholeArray,
    Depth,
    DepthArray,
    Store(TextureFormat),
    StoreArray(TextureFormat),
    StoreVolume(TextureFormat),
    Volume,
    Sampler,
    Compare,
}

impl Slot {
    fn entry(self, binding: u32) -> BindGroupLayoutEntry {
        let buffer = |ty| BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let texture = |sample_type, view_dimension| BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        };
        let store = |format, view_dimension| BindingType::StorageTexture {
            access: StorageTextureAccess::WriteOnly,
            format,
            view_dimension,
        };
        let float = TextureSampleType::Float { filterable: true };
        let data = TextureSampleType::Float { filterable: false };
        let all = ShaderStages::VERTEX_FRAGMENT | ShaderStages::COMPUTE;
        let (visibility, ty) = match self {
            Slot::Uniform => (all, buffer(BufferBindingType::Uniform)),
            Slot::Read => (all, buffer(BufferBindingType::Storage { read_only: true })),
            Slot::Write => (
                ShaderStages::COMPUTE,
                buffer(BufferBindingType::Storage { read_only: false }),
            ),
            Slot::Float => (all, texture(float, TextureViewDimension::D2)),
            Slot::FloatArray => (all, texture(float, TextureViewDimension::D2Array)),
            Slot::DataArray => (all, texture(data, TextureViewDimension::D2Array)),
            Slot::WholeArray => (
                all,
                texture(TextureSampleType::Uint, TextureViewDimension::D2Array),
            ),
            Slot::Depth => (
                all,
                texture(TextureSampleType::Depth, TextureViewDimension::D2),
            ),
            Slot::DepthArray => (
                all,
                texture(TextureSampleType::Depth, TextureViewDimension::D2Array),
            ),
            Slot::Store(f) => (ShaderStages::COMPUTE, store(f, TextureViewDimension::D2)),
            Slot::StoreArray(f) => (
                ShaderStages::COMPUTE,
                store(f, TextureViewDimension::D2Array),
            ),
            Slot::StoreVolume(f) => (ShaderStages::COMPUTE, store(f, TextureViewDimension::D3)),
            Slot::Volume => (all, texture(float, TextureViewDimension::D3)),
            Slot::Sampler => (all, BindingType::Sampler(SamplerBindingType::Filtering)),
            Slot::Compare => (all, BindingType::Sampler(SamplerBindingType::Comparison)),
        };
        BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        }
    }
}

macro_rules! embed {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../shaders/", $name, ".wgsl")))),*]
    };
}

const EMBEDDED: &[(&str, &str)] = embed![
    "air",
    "aloft",
    "atmosphere",
    "billows",
    "capture",
    "cards",
    "chart",
    "cloud",
    "clouds",
    "cover",
    "crowns",
    "cull",
    "dome",
    "epoch",
    "expose",
    "fill",
    "flora",
    "foliage",
    "geometry",
    "globe",
    "glow",
    "ground",
    "grow",
    "home",
    "light",
    "living",
    "luts",
    "maps",
    "march",
    "materials",
    "mirror",
    "moist",
    "mould",
    "near",
    "noise",
    "plant",
    "planting",
    "plates",
    "post",
    "probe",
    "scene",
    "sea",
    "season",
    "shadow",
    "shore",
    "skin",
    "stored",
    "sphere",
    "sunlight",
    "taa",
    "terrain",
    "tile",
    "volume",
    "waves",
    "wear",
    "weather",
];

/// Shader sources, read from the working tree when it is there so edits need no rebuild.
#[derive(Clone)]
pub struct Shaders {
    directory: Option<PathBuf>,
}

impl Default for Shaders {
    fn default() -> Self {
        let directory = PathBuf::from("crates/terra-render/shaders");
        Self {
            directory: directory.is_dir().then_some(directory),
        }
    }
}

impl Shaders {
    /// `name` with every `//!include other` expanded once.
    pub fn source(&self, name: &str) -> String {
        let mut done = Vec::new();
        let mut out = String::new();
        self.expand(name, &mut done, &mut out);
        out
    }

    fn expand(&self, name: &str, done: &mut Vec<String>, out: &mut String) {
        if done.iter().any(|d| d == name) {
            return;
        }
        done.push(name.to_owned());
        // The one include that is not a file: the numbers Rust goes by as well.
        if name == "constants" {
            out.push_str(&constants::wgsl());
            return;
        }
        let text = self
            .directory
            .as_ref()
            .and_then(|d| fs::read_to_string(d.join(format!("{name}.wgsl"))).ok())
            .or_else(|| {
                EMBEDDED
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, text)| (*text).to_owned())
            })
            .unwrap_or_else(|| panic!("unknown shader {name}"));
        for line in text.lines() {
            match line.strip_prefix("//!include ") {
                Some(other) => self.expand(other.trim(), done, out),
                None => {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
}

pub fn instance() -> Instance {
    Instance::new(InstanceDescriptor {
        backends: Backends::VULKAN | Backends::METAL | Backends::DX12,
        ..InstanceDescriptor::new_without_display_handle()
    })
}

/// Shaders that compile on their own; the rest are includes.
#[cfg(test)]
pub const MODULES: &[&str] = &[
    "air",
    "capture",
    "chart",
    "cards",
    "cull",
    "foliage",
    "plant",
    "plates",
    "clouds",
    "epoch",
    "expose",
    "fill",
    "globe",
    "glow",
    "ground",
    "grow",
    "home",
    "light",
    "living",
    "luts",
    "materials",
    "mirror",
    "moist",
    "mould",
    "near",
    "post",
    "probe",
    "shadow",
    "shore",
    "taa",
    "tile",
    "waves",
    "wear",
    "weather",
];

#[cfg(test)]
impl Shaders {
    pub fn embedded() -> Self {
        Self { directory: None }
    }
}
