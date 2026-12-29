//! The ground near the eye: the tile tree, the pass chain that makes its tiles, their drawing,
//! and asking how high the ground is.

use std::sync::mpsc;

use glam::{DVec3, Vec3};
use terra_world::{PLANET_RADIUS_M, cube};
use wgpu::{util::DeviceExt, *};

use super::{
    common::{ALBEDO, HDR},
    read_buffer,
    scene::Uploaded,
};
use terra_world::carve::Maps;

use crate::{
    gpu::{Gpu, Layout, Raster, Slot},
    massif,
    probe::{Ground, Sounding},
    tree::{Leaf, Patch, TileKey, TileTree},
};

const TILE_SAMPLES: u32 = 259;
const TILE_LAYERS: u32 = 1600;
pub(super) const MAX_TILES: u64 = 2048;
/// Tiles generated per dispatch.
const BATCH: usize = 16;
const PROBES: usize = 8;
/// Places sounded beside the ground under the camera.
pub const SPOTS: usize = 3;
type Answer = (Ground, [Sounding; SPOTS]);

/// Height ranges of one generated batch.
type Finished = Vec<(TileKey, [f64; 2])>;

struct Pipelines {
    heights: ComputePipeline,
    normals: ComputePipeline,
    reduce: ComputePipeline,
    probe: ComputePipeline,
    draw: RenderPipeline,
}

impl Pipelines {
    fn new(gpu: &Gpu, scene: &Layout, groups: &[Layout; 3]) -> Self {
        let tile = gpu.module("tile");
        let generate = [&groups[0], &groups[1]];
        Self {
            heights: gpu.compute(&tile, "heights", &generate),
            normals: gpu.compute(&tile, "normals", &generate),
            reduce: gpu.compute(&tile, "reduce", &generate),
            probe: gpu.compute(&gpu.module("probe"), "probe", &[&groups[0], &groups[2]]),
            draw: gpu.raster(
                &gpu.module("ground"),
                &[scene],
                Raster {
                    targets: &[ALBEDO, HDR],
                    depth: Some(CompareFunction::Greater),
                    cull: Some(Face::Back),
                    ..Default::default()
                },
            ),
        }
    }
}

pub struct Tiles {
    pub tree: TileTree,
    /// One tile of each leaf in view, as the vertex shader reads it.
    pub(super) instances: Buffer,
    pub(super) heights: TextureView,
    pub(super) normals: TextureView,
    /// The maps of the land it started on.
    pub(super) blank: [TextureView; 3],
    groups: [Layout; 3],
    pipelines: Pipelines,
    massif: TextureView,
    indices: Buffer,
    /// Full grid first, then one with every fourth vertex for distant shadows.
    index_count: u32,
    coarse_count: u32,
    patches: Buffer,
    bounds: Buffer,
    finished: (mpsc::Sender<Finished>, mpsc::Receiver<Finished>),
    in_flight: usize,
    probed: (mpsc::Sender<Answer>, mpsc::Receiver<Answer>),
    probe_out: Buffer,
    patch_group: BindGroup,
    out_group: BindGroup,
    probe_group: BindGroup,
}

impl Tiles {
    pub fn new(gpu: &Gpu, scene: &Layout, world: Uploaded) -> Self {
        let store = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
        let map = |label, format| {
            gpu.texture(
                label,
                [TILE_SAMPLES, TILE_SAMPLES, TILE_LAYERS],
                format,
                store,
            )
            .create_view(&Default::default())
        };
        let heights = map("tile heights", TextureFormat::Rg32Float);
        let normals = map("tile normals", HDR);
        let groups = [
            gpu.layout(&[
                ("land_height", Slot::DataArray),
                ("land_climate", Slot::DataArray),
                ("land_ground", Slot::DataArray),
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
        let pipelines = Pipelines::new(gpu, scene, &groups);
        let storage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let instances = gpu.buffer(
            "tiles",
            MAX_TILES * size_of::<crate::tree::Tile>() as u64,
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
        let view = BindingResource::TextureView;
        let out_group = gpu.bind(
            &groups[1],
            &[
                ("heights_out", view(&heights)),
                ("scratch", scratch.as_entire_binding()),
                ("normals_out", view(&normals)),
                ("bounds", bounds.as_entire_binding()),
            ],
        );
        let probe_group = gpu.bind(&groups[2], &[("result", probe_out.as_entire_binding())]);
        let patch_group = patch_group(gpu, &groups[0], &world, &patches, &massif);
        Self {
            tree: TileTree::new(world.maps, TILE_LAYERS),
            blank: world.textures,
            instances,
            heights,
            normals,
            groups,
            pipelines,
            massif,
            indices,
            index_count,
            coarse_count: grid.len() as u32 - index_count,
            patches,
            bounds,
            finished: mpsc::channel(),
            in_flight: 0,
            probed: mpsc::channel(),
            probe_out,
            patch_group,
            out_group,
            probe_group,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout) {
        self.pipelines = Pipelines::new(gpu, scene, &self.groups);
    }

    /// How the ground is bound to whatever else works it out: see `terrain.wgsl`.
    pub fn terrain(&self) -> &Layout {
        &self.groups[0]
    }

    /// The buffer of patches to work out, and the group that reads it and the land.
    pub fn patches(&self) -> (&Buffer, &BindGroup) {
        (&self.patches, &self.patch_group)
    }

    /// Bind another state of the land.
    pub fn bind_land(&mut self, gpu: &Gpu, world: &Uploaded) {
        self.patch_group = patch_group(gpu, &self.groups[0], world, &self.patches, &self.massif);
    }

    /// Start over on other land.
    pub fn settle_on(&mut self, maps: Maps) {
        self.tree = TileTree::new(maps, TILE_LAYERS);
        // Tiles of the old world still on their way must not land in the new one.
        self.finished = mpsc::channel();
        self.probed = mpsc::channel();
        self.in_flight = 0;
    }

    /// Take in the tiles the GPU has finished, telling `arrived` of each.
    pub fn collect(&mut self, mut arrived: impl FnMut(TileKey)) {
        while let Ok(batch) = self.finished.1.try_recv() {
            self.in_flight -= batch.len();
            for (key, range) in batch {
                if self.tree.finish(key, range) {
                    arrived(key);
                }
            }
        }
    }

    /// Ask for up to `budget` missing tiles. Returns how many were asked for and how many are
    /// still on their way.
    pub fn generate(&mut self, gpu: &Gpu, budget: usize) -> (usize, usize) {
        let jobs = self.tree.generate(budget);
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
                pass.set_bind_group(1, &self.out_group, &[]);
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
        (jobs.len(), self.in_flight)
    }

    /// Draw runs of leaves into a pass that has its pipeline and groups set.
    pub fn draw_runs(&self, pass: &mut RenderPass, runs: &[std::ops::Range<u32>], coarse: bool) {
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

    /// Draw the ground into the G-buffer.
    pub fn draw(&self, pass: &mut RenderPass, runs: &[std::ops::Range<u32>]) {
        pass.set_pipeline(&self.pipelines.draw);
        self.draw_runs(pass, runs, false);
    }

    fn submit_probe(&self, gpu: &Gpu, directions: &[DVec3]) -> Buffer {
        let patches: Vec<_> = directions
            .iter()
            .map(|d| Patch::at(*d, self.tree.maps.size))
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
}

fn patch_group(
    gpu: &Gpu,
    layout: &Layout,
    world: &Uploaded,
    patches: &Buffer,
    massif: &TextureView,
) -> BindGroup {
    let view = BindingResource::TextureView;
    gpu.bind(
        layout,
        &[
            ("land_height", view(&world.textures[0])),
            ("land_climate", view(&world.textures[1])),
            ("land_ground", view(&world.textures[2])),
            ("patches", patches.as_entire_binding()),
            ("reaches", world.rivers[0].as_entire_binding()),
            ("river_bins", world.rivers[1].as_entire_binding()),
            ("river_lists", world.rivers[2].as_entire_binding()),
            ("massif", view(massif)),
        ],
    )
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

/// Consecutive leaves that pass a bounding-sphere test.
pub fn runs(leaves: &[Leaf], visible: impl Fn(Vec3, f32) -> bool) -> Vec<std::ops::Range<u32>> {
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
pub fn drawable(tree: &TileTree) -> &[Leaf] {
    &tree.leaves[..tree.leaves.len().min(MAX_TILES as usize)]
}
