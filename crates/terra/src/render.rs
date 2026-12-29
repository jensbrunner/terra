//! The frame: tile generation, G-buffer, lighting, exposure and display transform.

use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3};
use half::f16;
use terra_core::{PLANET_RADIUS_M, cube, sphere::Padded};
use wgpu::{util::DeviceExt, *};

use crate::{
    bake::Bake,
    camera::Camera,
    clouds,
    ear::Sounding,
    film::Film,
    flora::Flora,
    gpu::{Gpu, Layout, Raster, Slot},
    massif, materials,
    ocean::Ocean,
    pilot::{Ground, Solid},
    planet::{Leaf, Patch, Planet, TileKey, frustum},
};

const HDR: TextureFormat = TextureFormat::Rgba16Float;
const DEPTH: TextureFormat = TextureFormat::Depth32Float;
const ALBEDO: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const TILE_SAMPLES: u32 = 259;
const TILE_LAYERS: u32 = 1600;
const MAX_TILES: u64 = 2048;
/// Tiles generated per dispatch.
const BATCH: usize = 16;
const PROBES: usize = 8;
/// Places sounded beside the ground under the camera.
pub const SPOTS: usize = 3;
type Answer = (Ground, [Sounding; SPOTS]);
const CASCADES: usize = 4;
const SHADOW_SIZE: u32 = 2048;

/// Mirror of `Frame` in `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameData {
    clip_from_view: Mat4,
    view_from_clip: Mat4,
    previous_clip: Mat4,
    shadow_clip: [Mat4; 4],
    shadow_range: [f32; 4],
    shadow_texel: [f32; 4],
    up: Vec3,
    altitude: f32,
    sun: Vec3,
    time: f32,
    size: [f32; 2],
    jitter: [f32; 2],
    origin: Vec3,
    frame: u32,
    exposure: f32,
    focal: f32,
    delta: f32,
    flags: u32,
    wind: Vec3,
    clearance: f32,
    drift: [f32; 4],
    show: [f32; 4],
    year: [f32; 4],
}

/// Height ranges of one generated batch.
type Finished = Vec<(TileKey, [f64; 2])>;

pub struct View {
    pub camera: Camera,
    pub sun: DVec3,
    pub time: f64,
    pub delta: f32,
    /// Seconds the wind has blown, which moves the clouds.
    pub wind: f64,
    /// Height of the eye above the solid ground, metres.
    pub clearance: f64,
    /// Skip exposure adaptation.
    pub snap: bool,
    /// Discard temporal history, after a jump.
    pub cut: bool,
    /// Rendered pixels per output pixel along each axis.
    pub scale: f32,
    pub show: Show,
}

/// Which picture of the planet is drawn, and what lies over it.
#[derive(Clone, Copy, Debug)]
pub struct Show {
    /// Show the film instead of the ground one can land on.
    pub film: bool,
    /// Amount of cloud; 1 is an ordinary day.
    pub cloud: f32,
    /// How clearly plates and their edges show, 0..1.
    pub plates: f32,
    /// How far the whole sky has turned about the poles, radians.
    pub swirl: f32,
    /// Northern summer and northern autumn, both -1..1, and the cold of an ice age in degrees.
    /// All zero is the mean of a mild year.
    pub year: [f32; 3],
}

impl Show {
    /// The world one can land on.
    pub const LAND: Self = Self {
        film: false,
        cloud: 1.0,
        plates: 0.0,
        swirl: 0.0,
        year: [0.0; 3],
    };
    /// Time rushing by. Weather is a blur then, so the sky mostly clears.
    pub const FILM: Self = Self {
        film: true,
        cloud: 0.30,
        plates: 0.0,
        swirl: 0.0,
        year: [0.0; 3],
    };
}

/// Everything the renderer needs of one baked world. Made on any thread.
pub struct Prepared {
    bake: Bake,
    maps: [TextureView; 3],
    rivers: [Buffer; 3],
}

impl Prepared {
    pub fn new(gpu: &Gpu, bake: Bake) -> Self {
        let store = |label, bytes: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                // A world without rivers still needs something to bind.
                contents: if bytes.is_empty() { &[0; 64] } else { bytes },
                usage: BufferUsages::STORAGE,
            })
        };
        Self {
            maps: upload_maps(gpu, &bake),
            rivers: [
                store("reaches", bytemuck::cast_slice(&bake.rivers.reaches)),
                store("river bins", bytemuck::cast_slice(&bake.rivers.bins)),
                store("river lists", bytemuck::cast_slice(&bake.rivers.lists)),
            ],
            bake,
        }
    }
}

/// Size-dependent images.
struct Targets {
    size: [u32; 2],
    output: [u32; 2],
    albedo: TextureView,
    normal: TextureView,
    depth: TextureView,
    hdr: TextureView,
    history: [TextureView; 2],
    light: BindGroup,
    clouds: BindGroup,
    cloud_light: TextureView,
    cloud_place: TextureView,
    expose: BindGroup,
    /// Indexed by the history image being written.
    taa: [BindGroup; 2],
    post: [BindGroup; 2],
}

struct Layouts {
    scene: Layout,
    light: Layout,
    clouds: Layout,
    expose: Layout,
    taa: Layout,
    post: Layout,
    cascade: Layout,
    nothing: Layout,
    strata: Layout,
}

/// What every world shares of the scene's bindings.
struct Shared {
    heights: TextureView,
    normals: TextureView,
    luts: [TextureView; 3],
    linear: Sampler,
    repeat: Sampler,
    compare: Sampler,
    materials: TextureView,
    shape: TextureView,
    massif: TextureView,
}

struct Pipelines {
    heights: ComputePipeline,
    normals: ComputePipeline,
    reduce: ComputePipeline,
    probe: ComputePipeline,
    ground: RenderPipeline,
    globe: RenderPipeline,
    plates: RenderPipeline,
    shadow: RenderPipeline,
    light: RenderPipeline,
    mirror: RenderPipeline,
    clouds: RenderPipeline,
    taa: RenderPipeline,
    expose: ComputePipeline,
    post: RenderPipeline,
}

pub struct Renderer {
    pub planet: Planet,
    pub stats: Stats,
    pub output: TextureFormat,
    pub film: Film,
    film_scene: BindGroup,
    strata: BindGroup,
    shared: Shared,
    layouts: Layouts,
    tile_groups: [Layout; 3],
    pipelines: Pipelines,
    frame: Buffer,
    tiles: Buffer,
    indices: Buffer,
    /// Full grid first, then one with every fourth vertex for distant shadows.
    index_count: u32,
    coarse_count: u32,
    patches: Buffer,
    exposure: Buffer,
    bounds: Buffer,
    finished: (mpsc::Sender<Finished>, mpsc::Receiver<Finished>),
    in_flight: usize,
    probed: (mpsc::Sender<Answer>, mpsc::Receiver<Answer>),
    probe_out: Buffer,
    scene: BindGroup,
    flora: Flora,
    ocean: Ocean,
    mirror: TextureView,
    nothing: BindGroup,
    shadow_map: TextureView,
    cascades: Vec<(TextureView, BindGroup)>,
    patch_group: BindGroup,
    tile_out: BindGroup,
    probe_group: BindGroup,
    targets: Option<Targets>,
    previous: Option<(Mat4, DVec3)>,
    count: u32,
    timer: Timer,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub drawn: usize,
    pub leaves: usize,
    pub generated: usize,
    pub passes: Vec<(&'static str, f32)>,
}

fn upload_maps(gpu: &Gpu, bake: &Bake) -> [TextureView; 3] {
    let stride = Padded(bake.size).stride() as u32;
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
            "bake height",
            TextureFormat::R32Float,
            bytemuck::cast_slice(&bake.height),
        ),
        make(
            "bake climate",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&bake.climate))),
        ),
        make(
            "bake ground",
            TextureFormat::Rgba16Float,
            bytemuck::cast_slice(&halves(bytemuck::cast_slice(&bake.ground))),
        ),
    ]
}

/// A 129² grid with a clamped outer ring that the vertex shader drops as a skirt.
fn grid_indices(step: u16) -> Vec<u16> {
    let mut lines: Vec<u16> = (0..=128).step_by(step as usize).map(|i| i + 1).collect();
    lines.insert(0, 0);
    lines.push(130);
    let mut indices = Vec::new();
    for y in lines.windows(2) {
        for x in lines.windows(2) {
            let at = |i: usize, j: usize| y[j] * 131 + x[i];
            indices.extend([at(0, 0), at(1, 0), at(0, 1), at(1, 0), at(1, 1), at(0, 1)]);
        }
    }
    indices
}
impl Shared {
    fn scene(
        &self,
        gpu: &Gpu,
        layout: &Layout,
        [frame, tiles]: [&Buffer; 2],
        maps: &[TextureView; 3],
        weather: &TextureView,
    ) -> BindGroup {
        let view = BindingResource::TextureView;
        gpu.bind(
            layout,
            &[
                ("frame", frame.as_entire_binding()),
                ("tiles", tiles.as_entire_binding()),
                ("heights", view(&self.heights)),
                ("normals", view(&self.normals)),
                ("bake_height", view(&maps[0])),
                ("bake_climate", view(&maps[1])),
                ("bake_ground", view(&maps[2])),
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

    fn patches(&self, gpu: &Gpu, layout: &Layout, world: &Prepared, patches: &Buffer) -> BindGroup {
        let view = BindingResource::TextureView;
        gpu.bind(
            layout,
            &[
                ("bake_height", view(&world.maps[0])),
                ("bake_climate", view(&world.maps[1])),
                ("bake_ground", view(&world.maps[2])),
                ("patches", patches.as_entire_binding()),
                ("reaches", world.rivers[0].as_entire_binding()),
                ("river_bins", world.rivers[1].as_entire_binding()),
                ("river_lists", world.rivers[2].as_entire_binding()),
                ("massif", view(&self.massif)),
            ],
        )
    }
}

impl Renderer {
    /// Starts with nothing but sea; see [`Self::settle_on`].
    pub fn new(gpu: &Gpu, output: TextureFormat) -> Self {
        let world = Prepared::new(gpu, Bake::blank());
        let store = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
        let tile_map = |label, format| {
            gpu.texture(
                label,
                [TILE_SAMPLES, TILE_SAMPLES, TILE_LAYERS],
                format,
                store,
            )
            .create_view(&Default::default())
        };
        let heights = tile_map("tile heights", TextureFormat::Rg32Float);
        let normals = tile_map("tile normals", HDR);
        let lut = |label, w, h| {
            gpu.texture(label, [w, h, 1], HDR, store)
                .create_view(&Default::default())
        };
        let luts = [
            lut("transmittance", 256, 64),
            lut("multiple scattering", 32, 32),
            lut("irradiance", 64, 32),
        ];
        let sampler = |address, compare: Option<CompareFunction>| {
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
        };
        let materials = materials::paint(gpu);
        let linear = sampler(AddressMode::ClampToEdge, None);
        let repeat = sampler(AddressMode::Repeat, None);
        let compare = sampler(
            AddressMode::ClampToEdge,
            Some(CompareFunction::GreaterEqual),
        );
        build_luts(gpu, &luts, &linear);
        let film = Film::new(gpu, &linear);

        let layouts = Layouts {
            scene: gpu.layout(&[
                ("frame", Slot::Uniform),
                ("tiles", Slot::Read),
                ("heights", Slot::DataArray),
                ("normals", Slot::FloatArray),
                ("bake_height", Slot::FloatArray),
                ("bake_climate", Slot::FloatArray),
                ("bake_ground", Slot::FloatArray),
                ("transmittance", Slot::Float),
                ("multi", Slot::Float),
                ("irradiance", Slot::Float),
                ("linear", Slot::Sampler),
                ("repeat", Slot::Sampler),
                ("compare", Slot::Compare),
                ("materials", Slot::FloatArray),
                ("weather_map", Slot::FloatArray),
                ("cloud_shape", Slot::Volume),
            ]),
            light: gpu.layout(&[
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
            ]),
            clouds: gpu.layout(&[("depth", Slot::Depth)]),
            expose: gpu.layout(&[("hdr", Slot::Float), ("exposure", Slot::Write)]),
            taa: gpu.layout(&[
                ("current", Slot::Float),
                ("history", Slot::Float),
                ("exposure", Slot::Read),
            ]),
            post: gpu.layout(&[("hdr", Slot::Float), ("exposure", Slot::Read)]),
            cascade: gpu.layout(&[("cascade", Slot::Uniform)]),
            nothing: gpu.layout(&[]),
            strata: gpu.layout(&[("strata", Slot::FloatArray)]),
        };
        let tile_groups = [
            gpu.layout(&[
                ("bake_height", Slot::DataArray),
                ("bake_climate", Slot::DataArray),
                ("bake_ground", Slot::DataArray),
                ("patches", Slot::Read),
                ("reaches", Slot::Read),
                ("river_bins", Slot::Read),
                ("river_lists", Slot::Read),
                ("massif", Slot::Float),
            ]),
            gpu.layout(&[
                ("heights_out", Slot::StoreArray(TextureFormat::Rg32Float)),
                ("scratch", Slot::Write),
                ("normals_out", Slot::StoreArray(HDR)),
                ("bounds", Slot::Write),
            ]),
            gpu.layout(&[("result", Slot::Write)]),
        ];
        let pipelines = Pipelines::new(gpu, &layouts, &tile_groups, output);

        let frame = gpu.buffer(
            "frame",
            size_of::<FrameData>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let storage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let tiles = gpu.buffer(
            "tiles",
            MAX_TILES * size_of::<crate::planet::Tile>() as u64,
            storage,
        );
        let patches = gpu.buffer("patches", (BATCH * size_of::<Patch>()) as u64, storage);
        let scratch = gpu.buffer(
            "tile scratch",
            BATCH as u64 * u64::from(TILE_SAMPLES * TILE_SAMPLES) * 16,
            BufferUsages::STORAGE,
        );
        let bounds = gpu.buffer(
            "tile bounds",
            (BATCH * 8) as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let exposure = gpu.buffer("exposure", 16, storage);
        let probe_out = gpu.buffer(
            "probe",
            (PROBES * 16) as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let mut grid = grid_indices(1);
        let index_count = grid.len() as u32;
        grid.extend(grid_indices(4));
        let indices = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("grid"),
            contents: bytemuck::cast_slice(&grid),
            usage: BufferUsages::INDEX,
        });
        let view = BindingResource::TextureView;
        let massif = gpu
            .device
            .create_texture_with_data(
                &gpu.queue,
                &TextureDescriptor {
                    label: Some("massif"),
                    size: Extent3d {
                        width: massif::SIZE as u32,
                        height: massif::SIZE as u32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: massif::SIZE.ilog2() + 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::Rg32Float,
                    usage: TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                util::TextureDataOrder::LayerMajor,
                bytemuck::cast_slice(&massif::mips(massif::load())),
            )
            .create_view(&Default::default());
        let shared = Shared {
            heights,
            normals,
            luts,
            linear,
            repeat,
            compare,
            materials,
            shape: clouds::shape(gpu),
            massif,
        };
        let bind = |maps: &[TextureView; 3], weather: &TextureView| {
            shared.scene(gpu, &layouts.scene, [&frame, &tiles], maps, weather)
        };
        let weather = clouds::weather(gpu, &world.maps[1], &shared.linear);
        let scene = bind(&world.maps, &weather);
        // Weather painted for one instant would flicker as time runs: the film keeps this one.
        let film_scene = bind(&film.maps, &weather);
        let strata = gpu.bind(&layouts.strata, &[("strata", view(&film.strata))]);
        let flora = Flora::new(gpu, &layouts.scene, &scene, &[ALBEDO, HDR]);
        let ocean = Ocean::new(gpu, &tile_groups[0]);
        let mirror = gpu
            .texture(
                "sky mirror",
                [256, 96, 1],
                HDR,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default());
        let nothing = gpu.bind(&layouts.nothing, &[]);
        let shadows = gpu.texture(
            "shadow map",
            [SHADOW_SIZE, SHADOW_SIZE, CASCADES as u32],
            DEPTH,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        let shadow_map = shadows.create_view(&Default::default());
        let cascades = (0..CASCADES as u32)
            .map(|c| {
                let layer = shadows.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2),
                    base_array_layer: c,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                let index = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("cascade"),
                    contents: bytemuck::bytes_of(&[c, 0, 0, 0]),
                    usage: BufferUsages::UNIFORM,
                });
                (
                    layer,
                    gpu.bind(&layouts.cascade, &[("cascade", index.as_entire_binding())]),
                )
            })
            .collect();
        let patch_group = shared.patches(gpu, &tile_groups[0], &world, &patches);
        let tile_out = gpu.bind(
            &tile_groups[1],
            &[
                ("heights_out", view(&shared.heights)),
                ("scratch", scratch.as_entire_binding()),
                ("normals_out", view(&shared.normals)),
                ("bounds", bounds.as_entire_binding()),
            ],
        );
        let probe_group = gpu.bind(
            &tile_groups[2],
            &[("result", probe_out.as_entire_binding())],
        );
        Self {
            planet: Planet::new(world.bake, TILE_LAYERS),
            stats: Stats::default(),
            output,
            film,
            film_scene,
            strata,
            shared,
            layouts,
            tile_groups,
            pipelines,
            frame,
            tiles,
            indices,
            index_count,
            coarse_count: grid.len() as u32 - index_count,
            patches,
            exposure,
            bounds,
            finished: mpsc::channel(),
            in_flight: 0,
            probed: mpsc::channel(),
            probe_out,
            scene,
            flora,
            ocean,
            mirror,
            nothing,
            shadow_map,
            cascades,
            patch_group,
            tile_out,
            probe_group,
            targets: None,
            previous: None,
            count: 0,
            timer: Timer::new(gpu),
        }
    }

    pub fn reload_shaders(&mut self, gpu: &Gpu) {
        self.pipelines = Pipelines::new(gpu, &self.layouts, &self.tile_groups, self.output);
        self.flora.reload(gpu, &self.layouts.scene, &[ALBEDO, HDR]);
        self.film.reload(gpu);
    }

    /// Replace the ground one can land on. Its tiles come in with the next calls to `stream`.
    /// Another land.
    pub fn settle_on(&mut self, gpu: &Gpu, world: Prepared) {
        self.bind_world(gpu, &world);
        self.planet = Planet::new(world.bake, TILE_LAYERS);
        self.flora.uproot();
        // Tiles of the old world still on their way must not land in the new one.
        self.finished = mpsc::channel();
        self.probed = mpsc::channel();
        self.in_flight = 0;
    }

    /// The same land, some time later.
    pub fn renew(&mut self, gpu: &Gpu, world: Prepared) {
        self.bind_world(gpu, &world);
        self.planet.renew(world.bake);
    }

    fn bind_world(&mut self, gpu: &Gpu, world: &Prepared) {
        let weather = clouds::weather(gpu, &world.maps[1], &self.shared.linear);
        self.scene = self.shared.scene(
            gpu,
            &self.layouts.scene,
            [&self.frame, &self.tiles],
            &world.maps,
            &weather,
        );
        self.patch_group = self
            .shared
            .patches(gpu, &self.tile_groups[0], world, &self.patches);
    }

    fn resize(&mut self, gpu: &Gpu, size: [u32; 2], output: [u32; 2]) {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.size == size && t.output == output)
        {
            return;
        }
        let make = |label, format, size: [u32; 2]| {
            gpu.texture(
                label,
                [size[0], size[1], 1],
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        };
        let albedo = make("albedo", ALBEDO, size);
        let normal = make("normal", HDR, size);
        let depth = make("depth", DEPTH, size);
        let hdr = make("hdr", HDR, size);
        let half = size.map(|s| s.div_ceil(2));
        let cloud_light = make("cloud light", HDR, half);
        let cloud_place = make("cloud place", TextureFormat::Rg16Float, half);
        let history = [
            make("history a", HDR, output),
            make("history b", HDR, output),
        ];
        let view = BindingResource::TextureView;
        let [sea, waves, lace, charts] = self.ocean.resources();
        let exposure = || ("exposure", self.exposure.as_entire_binding());
        self.targets = Some(Targets {
            size,
            output,
            light: gpu.bind(
                &self.layouts.light,
                &[
                    ("shadow_map", view(&self.shadow_map)),
                    ("gbuffer_albedo", view(&albedo)),
                    ("gbuffer_normal", view(&normal)),
                    ("depth", view(&depth)),
                    ("cloud_light", view(&cloud_light)),
                    ("cloud_place", view(&cloud_place)),
                    sea,
                    waves,
                    lace,
                    charts,
                    ("mirror", view(&self.mirror)),
                ],
            ),
            clouds: gpu.bind(&self.layouts.clouds, &[("depth", view(&depth))]),
            expose: gpu.bind(&self.layouts.expose, &[("hdr", view(&hdr)), exposure()]),
            taa: [1, 0].map(|old: usize| {
                gpu.bind(
                    &self.layouts.taa,
                    &[
                        ("current", view(&hdr)),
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
            albedo,
            normal,
            depth,
            hdr,
            cloud_light,
            cloud_place,
            history,
        });
        self.previous = None;
    }

    fn submit_probe(&self, gpu: &Gpu, directions: &[DVec3]) -> Buffer {
        let patches: Vec<_> = directions
            .iter()
            .map(|d| Patch::at(*d, self.planet.bake.size))
            .collect();
        gpu.queue
            .write_buffer(&self.patches, 0, bytemuck::cast_slice(&patches));
        let read = gpu.buffer(
            "probe read",
            (PROBES * 16) as u64,
            BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        );
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipelines.probe);
            pass.set_bind_group(0, &self.patch_group, &[]);
            pass.set_bind_group(1, &self.probe_group, &[]);
            pass.dispatch_workgroups(patches.len() as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.probe_out, 0, &read, 0, (PROBES * 16) as u64);
        gpu.queue.submit([encoder.finish()]);
        read
    }

    /// Exact ground heights in metres above sea level. Blocks on the GPU.
    pub fn probe(&self, gpu: &Gpu, directions: &[DVec3]) -> Vec<f64> {
        read_buffer(gpu, &self.submit_probe(gpu, directions))
            .as_chunks::<4>()
            .0
            .iter()
            .take(directions.len())
            .map(|v| f64::from(v[0]))
            .collect()
    }

    /// Ask for the ground below `direction` and at some other spots, and return what earlier
    /// questions found, a frame or two old, the newest last.
    pub fn ground(&self, gpu: &Gpu, direction: DVec3, spots: [DVec3; SPOTS]) -> Vec<Answer> {
        const REACH_M: f64 = 1.0;
        let (east, north) = cube::tangent(direction);
        let step = REACH_M / PLANET_RADIUS_M;
        let read = self.submit_probe(
            gpu,
            &[
                direction,
                direction + east * step,
                direction - east * step,
                direction + north * step,
                direction - north * step,
                spots[0],
                spots[1],
                spots[2],
            ],
        );
        let send = self.probed.0.clone();
        let mapped = read.clone();
        read.map_async(MapMode::Read, .., move |result| {
            result.expect("map ground probe");
            let view = mapped.get_mapped_range(..).expect("mapped range");
            let v: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&view);
            let h = |i: usize| f64::from(v[i][0]);
            // The receiver only disappears when the renderer shuts down.
            let ground = Ground {
                at: direction,
                height: h(0),
                slope: (east * (h(1) - h(2)) + north * (h(3) - h(4))) / (2.0 * REACH_M),
            };
            let soundings = std::array::from_fn(|k| Sounding {
                at: spots[k],
                height: h(5 + k),
                water: f64::from(v[5 + k][1]),
            });
            let _ = send.send((ground, soundings));
        });
        self.probed.1.try_iter().collect()
    }
    /// Trunks and boulders within some 24 m of the camera, a few frames old.
    pub fn solids(&mut self, gpu: &Gpu, camera: DVec3) -> Option<Vec<Solid>> {
        self.flora.solids(gpu, &self.scene, &self.planet, camera)
    }

    /// Generate up to `budget` missing tiles for a camera. Returns how many are outstanding.
    pub fn stream(&mut self, gpu: &Gpu, camera: &Camera, clearance: f64, budget: usize) -> usize {
        let _ = gpu.device.poll(PollType::Poll);
        while let Ok(batch) = self.finished.1.try_recv() {
            self.in_flight -= batch.len();
            for (key, range) in batch {
                if self.planet.finish(key, range) {
                    self.flora.replant(key);
                }
            }
        }
        self.planet.select(camera.position, clearance);
        // Trees before grass, near before far, so a fast flight still has its forests.
        self.planet.stands.sort_by(|a, b| {
            (a.kind, a.gap)
                .partial_cmp(&(b.kind, b.gap))
                .expect("finite distances")
        });
        let jobs = self.planet.generate(budget);
        self.stats.generated = jobs.len();
        self.in_flight += jobs.len();
        for batch in jobs.chunks(BATCH) {
            let (keys, patches): (Vec<_>, Vec<_>) = batch.iter().copied().unzip();
            gpu.queue
                .write_buffer(&self.patches, 0, bytemuck::cast_slice(&patches));
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let groups = TILE_SAMPLES.div_ceil(8);
            let count = batch.len() as u32;
            for (pipeline, size) in [
                (&self.pipelines.heights, [groups, groups, count]),
                (&self.pipelines.normals, [groups, groups, count]),
                (&self.pipelines.reduce, [count, 1, 1]),
            ] {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.patch_group, &[]);
                pass.set_bind_group(1, &self.tile_out, &[]);
                pass.dispatch_workgroups(size[0], size[1], size[2]);
            }
            let read = gpu.buffer(
                "bounds read",
                (BATCH * 8) as u64,
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            );
            encoder.copy_buffer_to_buffer(&self.bounds, 0, &read, 0, (BATCH * 8) as u64);
            gpu.queue.submit([encoder.finish()]);
            let send = self.finished.0.clone();
            let mapped = read.clone();
            read.map_async(MapMode::Read, .., move |result| {
                result.expect("map tile bounds");
                let view = mapped.get_mapped_range(..).expect("mapped range");
                let ranges: Vec<[f32; 2]> = bytemuck::pod_collect_to_vec(&view);
                let ranges = ranges.iter().map(|r| r.map(f64::from));
                // The receiver only disappears when the renderer shuts down.
                let _ = send.send(keys.into_iter().zip(ranges).collect());
            });
        }
        let waiting = self
            .flora
            .grow(gpu, &self.scene, &self.planet, camera.position, budget * 3);
        self.in_flight + waiting
    }

    /// Generate everything a still camera needs.
    pub fn settle(&mut self, gpu: &Gpu, camera: &Camera, clearance: f64) {
        while self.stream(gpu, camera, clearance, 64) > 0 {
            gpu.device
                .poll(PollType::wait_indefinitely())
                .expect("wait for tiles");
        }
    }

    /// Camera-relative light matrices, half extents in metres, and whether shadows apply.
    fn fit_cascades(view: &View) -> ([Mat4; CASCADES], [f64; CASCADES], bool) {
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
            let texel = 2.0 * extent / f64::from(SHADOW_SIZE);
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
        (clips, extents, view.clearance < 300_000.0)
    }

    pub fn render(&mut self, gpu: &Gpu, target: &TextureView, output: [u32; 2], view: &View) {
        let size = output.map(|s| ((s as f32 * view.scale).round() as u32).max(16));
        self.resize(gpu, size, output);
        let camera = &view.camera;
        let aspect = output[0] as f32 / output[1] as f32;
        let clip = camera.clip_from_view(aspect);
        // Halton (2, 3), long enough to cover every output pixel when upscaling.
        let jitter = [2, 3].map(|base| {
            let (mut i, mut f, mut r) = (self.count % 32 + 1, 1.0, 0.0);
            while i > 0 {
                f /= base as f32;
                r += f * (i % base) as f32;
                i /= base;
            }
            r - 0.5
        });
        let offset = Vec3::new(
            2.0 * jitter[0] / size[0] as f32,
            -2.0 * jitter[1] / size[1] as f32,
            0.0,
        );
        let fresh = self.previous.is_none() || view.cut;
        let (old_clip, old_position) = self
            .previous
            .filter(|_| !view.cut)
            .unwrap_or((clip, camera.position));
        let shift = (camera.position - old_position).as_vec3();
        let up = camera.position.normalize();
        let (shadow_clip, extents, shadowed) = Self::fit_cascades(view);
        let show = view.show;
        let shadowed = shadowed && view.sun.dot(up) > -0.1 && !show.film;
        let data = FrameData {
            clip_from_view: Mat4::from_translation(offset) * clip,
            view_from_clip: clip.inverse(),
            previous_clip: old_clip * Mat4::from_translation(shift),
            shadow_clip: if shadowed {
                shadow_clip
            } else {
                // Every point lands far outside the map. Zeros would put them all on one stale texel.
                [Mat4::from_cols(
                    glam::Vec4::ZERO,
                    glam::Vec4::ZERO,
                    glam::Vec4::ZERO,
                    glam::vec4(1e6, 1e6, 2.0, 1.0),
                ); 4]
            },
            shadow_range: extents.map(|e| e as f32),
            shadow_texel: extents.map(|e| (2.0 * e / f64::from(SHADOW_SIZE)) as f32),
            up: up.as_vec3(),
            altitude: camera.altitude() as f32,
            sun: view.sun.as_vec3(),
            time: view.time as f32,
            size: size.map(|s| s as f32),
            jitter,
            origin: camera.position.rem_euclid(DVec3::splat(1024.0)).as_vec3(),
            frame: self.count,
            exposure: 1.0,
            focal: size[1] as f32 * 0.5 / (camera.fov_y * 0.5).tan(),
            delta: view.delta,
            flags: u32::from(view.snap) | u32::from(fresh) << 1 | u32::from(show.film) << 2,
            wind: cube::tangent(up).0.as_vec3(),
            clearance: view.clearance as f32,
            drift: (camera.position + DVec3::new(7.0, -5.0, 1.0) * view.wind)
                .rem_euclid(DVec3::splat(clouds::PERIOD_M))
                .as_vec3()
                .extend(0.0)
                .to_array(),
            show: [show.cloud, show.plates, show.swirl.sin(), show.swirl.cos()],
            year: [show.year[0], show.year[1], show.year[2], 0.0],
        };
        self.ocean.update(
            gpu,
            &self.patches,
            &self.patch_group,
            self.planet.bake.size,
            camera.position,
            view.clearance,
            view.time,
        );
        gpu.queue
            .write_buffer(&self.frame, 0, bytemuck::bytes_of(&data));
        self.previous = Some((clip, camera.position));
        self.count += 1;

        // Every leaf is uploaded; each pass draws the runs it can see.
        let leaves = &self.planet.leaves[..self.planet.leaves.len().min(MAX_TILES as usize)];
        let tiles: Vec<_> = leaves
            .iter()
            .map(|leaf| self.planet.tile(leaf.key, leaf.layer, camera.position))
            .collect();
        gpu.queue
            .write_buffer(&self.tiles, 0, bytemuck::cast_slice(&tiles));
        let planes = frustum(clip);
        let seen = runs(leaves, |center, radius| {
            planes.iter().all(|p| p.dot(center.extend(1.0)) > -radius)
        });
        self.stats.leaves = leaves.len();
        self.stats.drawn = seen.iter().map(|r| r.len()).sum();

        let targets = self.targets.as_ref().expect("targets exist after resize");
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.timer.begin();
        let scene = if show.film {
            &self.film_scene
        } else {
            &self.scene
        };
        if !show.film {
            self.flora.cull(
                gpu,
                &self.scene,
                &self.planet,
                camera.position,
                &mut encoder,
                self.timer.compute("cull"),
            );
        }
        if shadowed {
            for (c, (layer, group)) in self.cascades.iter().enumerate() {
                let casters = runs(leaves, |center, radius| {
                    let p = shadow_clip[c] * center.extend(1.0);
                    let r = 1.0 + radius / extents[c] as f32;
                    p.x.abs() < r && p.y.abs() < r
                });
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("shadow"),
                    depth_stencil_attachment: Some(depth_attachment(layer)),
                    timestamp_writes: self.timer.raster("shadow"),
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipelines.shadow);
                pass.set_bind_group(0, &self.scene, &[]);
                pass.set_bind_group(1, group, &[]);
                self.draw_tiles(&mut pass, &casters, c > 0);
                self.flora.draw_shadow(&mut pass, c as u32);
            }
        }
        {
            let clear = Operations {
                load: LoadOp::Clear(Color::TRANSPARENT),
                store: StoreOp::Store,
            };
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("ground"),
                color_attachments: &[
                    attachment(&targets.albedo, clear),
                    attachment(&targets.normal, clear),
                ],
                depth_stencil_attachment: Some(depth_attachment(&targets.depth)),
                timestamp_writes: self.timer.raster("ground"),
                ..Default::default()
            });
            pass.set_bind_group(0, scene, &[]);
            if show.film {
                pass.set_pipeline(&self.pipelines.globe);
                pass.draw(0..3, 0..1);
            } else {
                pass.set_pipeline(&self.pipelines.ground);
                self.draw_tiles(&mut pass, &seen, false);
                self.flora.draw(&mut pass);
            }
        }
        {
            let clear = Operations {
                load: LoadOp::Clear(Color::BLACK),
                store: StoreOp::Store,
            };
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("clouds"),
                color_attachments: &[
                    attachment(&targets.cloud_light, clear),
                    attachment(&targets.cloud_place, clear),
                ],
                timestamp_writes: self.timer.raster("clouds"),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.clouds);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, &targets.clouds, &[]);
            pass.draw(0..3, 0..1);
        }
        self.ocean.draw(&mut encoder, self.timer.compute("waves"));
        self.screen(
            &mut encoder,
            scene,
            "mirror",
            &self.pipelines.mirror,
            &self.nothing,
            &self.mirror,
        );
        self.screen(
            &mut encoder,
            scene,
            "light",
            &self.pipelines.light,
            &targets.light,
            &targets.hdr,
        );
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("expose"),
                timestamp_writes: self.timer.compute("expose"),
            });
            pass.set_pipeline(&self.pipelines.expose);
            pass.set_bind_group(0, &self.scene, &[]);
            pass.set_bind_group(1, &targets.expose, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        let new = self.count as usize % 2;
        self.screen(
            &mut encoder,
            scene,
            "taa",
            &self.pipelines.taa,
            &targets.taa[new],
            &targets.history[new],
        );
        self.screen(
            &mut encoder,
            scene,
            "post",
            &self.pipelines.post,
            &targets.post[new],
            target,
        );
        if show.plates > 0.0 {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("plates"),
                color_attachments: &[attachment(
                    target,
                    Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                )],
                timestamp_writes: self.timer.raster("plates"),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.plates);
            pass.set_bind_group(0, &self.film_scene, &[]);
            pass.set_bind_group(1, &self.strata, &[]);
            pass.draw(0..3, 0..1);
        }
        self.timer.resolve(&mut encoder);
        gpu.queue.submit([encoder.finish()]);
    }

    fn draw_tiles(&self, pass: &mut RenderPass, runs: &[std::ops::Range<u32>], coarse: bool) {
        let indices = if coarse {
            self.index_count..self.index_count + self.coarse_count
        } else {
            0..self.index_count
        };
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint16);
        for run in runs {
            pass.draw_indexed(indices.clone(), 0, run.clone());
        }
    }

    fn screen(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        label: &'static str,
        pipeline: &RenderPipeline,
        group: &BindGroup,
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
            timestamp_writes: self.timer.raster(label),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// GPU milliseconds per pass of the last frame. Blocks; for benchmarks only.
    pub fn read_timings(&mut self, gpu: &Gpu) {
        self.stats.passes = self.timer.read(gpu);
    }
}

fn attachment(view: &TextureView, ops: Operations<Color>) -> Option<RenderPassColorAttachment<'_>> {
    Some(RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops,
    })
}

impl Pipelines {
    fn new(gpu: &Gpu, layouts: &Layouts, tiles: &[Layout; 3], output: TextureFormat) -> Self {
        let tile = gpu.module("tile");
        let generate = [&tiles[0], &tiles[1]];
        let screen = |name: &str, layout: &Layout, format| {
            gpu.raster(
                &gpu.module(name),
                &[&layouts.scene, layout],
                Raster {
                    targets: &[format],
                    ..Default::default()
                },
            )
        };
        Self {
            heights: gpu.compute(&tile, "heights", &generate),
            normals: gpu.compute(&tile, "normals", &generate),
            reduce: gpu.compute(&tile, "reduce", &generate),
            probe: gpu.compute(&gpu.module("probe"), "probe", &[&tiles[0], &tiles[2]]),
            ground: gpu.raster(
                &gpu.module("ground"),
                &[&layouts.scene],
                Raster {
                    targets: &[ALBEDO, HDR],
                    depth: Some(CompareFunction::Greater),
                    cull: Some(Face::Back),
                    ..Default::default()
                },
            ),
            globe: gpu.raster(
                &gpu.module("globe"),
                &[&layouts.scene],
                Raster {
                    targets: &[ALBEDO, HDR],
                    depth: Some(CompareFunction::Greater),
                    ..Default::default()
                },
            ),
            plates: gpu.raster(
                &gpu.module("plates"),
                &[&layouts.scene, &layouts.strata],
                Raster {
                    targets: &[output],
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    ..Default::default()
                },
            ),
            shadow: gpu.raster(
                &gpu.module("shadow"),
                &[&layouts.scene, &layouts.cascade],
                Raster {
                    fragment: None,
                    depth: Some(CompareFunction::Greater),
                    ..Default::default()
                },
            ),
            clouds: gpu.raster(
                &gpu.module("clouds"),
                &[&layouts.scene, &layouts.clouds],
                Raster {
                    targets: &[HDR, TextureFormat::Rg16Float],
                    ..Default::default()
                },
            ),
            mirror: screen("mirror", &layouts.nothing, HDR),
            light: screen("light", &layouts.light, HDR),
            taa: screen("taa", &layouts.taa, HDR),
            expose: gpu.compute(
                &gpu.module("expose"),
                "measure",
                &[&layouts.scene, &layouts.expose],
            ),
            post: screen("post", &layouts.post, output),
        }
    }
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
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &outputs, &[]);
            pass.set_bind_group(1, &inputs, &[]);
            pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
        gpu.queue.submit([encoder.finish()]);
    }
}

pub fn read_buffer(gpu: &Gpu, buffer: &Buffer) -> Vec<f32> {
    buffer.map_async(MapMode::Read, .., |result| result.expect("map readback"));
    gpu.device
        .poll(PollType::wait_indefinitely())
        .expect("wait for the GPU");
    let data = bytemuck::pod_collect_to_vec(&buffer.get_mapped_range(..).expect("mapped range"));
    buffer.unmap();
    data
}

/// GPU timestamps around each pass.
struct Timer {
    set: QuerySet,
    resolve: Buffer,
    read: Buffer,
    names: std::cell::RefCell<Vec<&'static str>>,
}

const MAX_PASSES: u32 = 32;

impl Timer {
    fn new(gpu: &Gpu) -> Self {
        let size = u64::from(MAX_PASSES) * 16;
        Self {
            set: gpu.device.create_query_set(&QuerySetDescriptor {
                label: Some("passes"),
                ty: QueryType::Timestamp,
                count: MAX_PASSES * 2,
            }),
            resolve: gpu.buffer(
                "timestamps",
                size,
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            read: gpu.buffer(
                "timestamp read",
                size,
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            ),
            names: Default::default(),
        }
    }

    fn begin(&self) {
        self.names.borrow_mut().clear();
    }

    fn next(&self, name: &'static str) -> u32 {
        let mut names = self.names.borrow_mut();
        names.push(name);
        names.len() as u32 * 2 - 2
    }

    fn raster(&self, name: &'static str) -> Option<RenderPassTimestampWrites<'_>> {
        let i = self.next(name);
        Some(RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i),
            end_of_pass_write_index: Some(i + 1),
        })
    }

    fn compute(&self, name: &'static str) -> Option<ComputePassTimestampWrites<'_>> {
        let i = self.next(name);
        Some(ComputePassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i),
            end_of_pass_write_index: Some(i + 1),
        })
    }

    fn resolve(&self, encoder: &mut CommandEncoder) {
        let count = self.names.borrow().len() as u32 * 2;
        encoder.resolve_query_set(&self.set, 0..count, &self.resolve, 0);
    }

    fn read(&self, gpu: &Gpu) -> Vec<(&'static str, f32)> {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, u64::from(MAX_PASSES) * 16);
        gpu.queue.submit([encoder.finish()]);
        let raw = read_buffer(gpu, &self.read);
        let ticks: &[u64] = bytemuck::cast_slice(&raw);
        let period = gpu.queue.get_timestamp_period() / 1e6;
        let mut passes: Vec<(&'static str, f32)> = Vec::new();
        for (i, name) in self.names.borrow().iter().enumerate() {
            let span = ticks[i * 2 + 1].saturating_sub(ticks[i * 2]) as f32 * period;
            match passes.last_mut() {
                Some(last) if last.0 == *name => last.1 += span,
                _ => passes.push((name, span)),
            }
        }
        passes
    }
}

/// Consecutive leaves that pass a bounding-sphere test.
fn runs(leaves: &[Leaf], visible: impl Fn(Vec3, f32) -> bool) -> Vec<std::ops::Range<u32>> {
    let mut runs: Vec<std::ops::Range<u32>> = Vec::new();
    for (i, leaf) in leaves.iter().enumerate() {
        if visible(leaf.center.as_vec3(), leaf.radius as f32) {
            let i = i as u32;
            match runs.last_mut() {
                Some(run) if run.end == i => run.end += 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    runs
}

fn depth_attachment(view: &TextureView) -> RenderPassDepthStencilAttachment<'_> {
    RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(Operations {
            load: LoadOp::Clear(0.0),
            store: StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn shaders_read_the_frame_as_written() {
        crate::shader_check::layout(
            "light",
            "Frame",
            size_of::<FrameData>(),
            &[
                ("up", offset_of!(FrameData, up)),
                ("origin", offset_of!(FrameData, origin)),
                ("wind", offset_of!(FrameData, wind)),
                ("year", offset_of!(FrameData, year)),
            ],
        );
    }
}
