//! The ground near the eye: the tile tree, the pass chain that makes its tiles, their drawing,
//! and asking how high the ground is.

use std::{cell::RefCell, sync::mpsc};

use glam::{DVec2, DVec3, Vec3};
use terra_world::{PLANET_RADIUS_M, cube};
use wgpu::*;

use super::{
    common::{ALBEDO, HDR},
    read_buffer,
    scene::Uploaded,
};

use crate::{
    gpu::{Gpu, Layout, Raster, Slot, array_view, dispatch, on_read},
    massif,
    probe::{Ground, Sounding},
    tree::{Leaf, Patch, TileKey, TileTree},
    wear::Wear,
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
    walls: ComputePipeline,
    probe: ComputePipeline,
    depth: RenderPipeline,
    draw: RenderPipeline,
}

impl Pipelines {
    fn new(gpu: &Gpu, scene: &Layout, groups: &[Layout; 3]) -> Self {
        let tile = gpu.module("tile");
        let generate = [&groups[0], &groups[1]];
        let ground = gpu.module("ground");
        Self {
            heights: gpu.compute(&tile, "heights", &generate),
            normals: gpu.compute(&tile, "normals", &generate),
            reduce: gpu.compute(&tile, "reduce", &generate),
            walls: gpu.compute(&tile, "walls", &generate),
            probe: gpu.compute(&gpu.module("probe"), "probe", &[&groups[0], &groups[2]]),
            depth: gpu.raster(
                &ground,
                &[scene],
                Raster {
                    vertex: "depth_only",
                    fragment: None,
                    depth: Some(CompareFunction::Greater),
                    cull: Some(Face::Back),
                    ..Default::default()
                },
            ),
            draw: gpu.raster(
                &ground,
                &[scene],
                Raster {
                    targets: &[ALBEDO, HDR],
                    // Only what `draw_depth` left in front.
                    depth: Some(CompareFunction::GreaterEqual),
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
    /// Land worn down by water, which most tiles stand on.
    worn: RefCell<Wear>,
    indices: Buffer,
    /// Where the grids with every vertex, every second and every fourth begin, and the last ends.
    grids: [u32; 4],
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
                ("massif", Slot::FloatArray),
                ("worn_cells", Slot::WholeArray),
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
        let mut grid = Vec::new();
        let mut grids = [0; 4];
        for (step, end) in [1, 2, 4].into_iter().zip(&mut grids[1..]) {
            grid.extend(grid_indices(step));
            *end = grid.len() as u32;
        }
        let indices = gpu.filled("grid", bytemuck::cast_slice(&grid), BufferUsages::INDEX);
        // Grown one after another, for each keeps all threads busy.
        let kinds: Vec<_> = (0..massif::KINDS.len())
            .flat_map(|kind| massif::mips(massif::load(kind)))
            .collect();
        let massif = gpu
            .painted(
                "massif",
                [
                    massif::SIZE as u32,
                    massif::SIZE as u32,
                    massif::KINDS.len() as u32,
                ],
                massif::SIZE.ilog2() + 1,
                TextureFormat::Rg32Float,
                bytemuck::cast_slice(&kinds),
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
        let worn = Wear::new(gpu, &groups[0]);
        let patch_group = patch_group(gpu, &groups[0], &world, &patches, &massif, &worn.cells);
        Self {
            tree: TileTree::new(world.maps, TILE_LAYERS),
            blank: world.textures,
            instances,
            heights,
            normals,
            groups,
            pipelines,
            massif,
            worn: RefCell::new(worn),
            indices,
            grids,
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
        self.worn.get_mut().reload(gpu, &self.groups[0]);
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
        self.patch_group = patch_group(
            gpu,
            &self.groups[0],
            world,
            &self.patches,
            &self.massif,
            &self.worn.get_mut().cells,
        );
    }

    /// Start over on other land.
    pub fn settle_on(&mut self, gpu: &Gpu, world: Uploaded) {
        // While a worn tile is written none can be read as ground.
        let blank = gpu.texture(
            "no worn tile",
            [1; 3],
            TextureFormat::Rg32Uint,
            TextureUsages::TEXTURE_BINDING,
        );
        let worn = self.worn.get_mut();
        let blank = array_view(&blank);
        let land = patch_group(
            gpu,
            &self.groups[0],
            &world,
            &worn.patches,
            &self.massif,
            &blank,
        );
        worn.settle_on(land, world.maps.size);
        let maps = world.maps;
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
        // A still picture waits for all at once. On the move one worn tile a frame has to do.
        let still = budget > 4 * crate::TILES_PER_FRAME;
        let worn = self.worn.get_mut();
        let before = worn.made;
        let busy = worn.go_on(gpu);
        let mut more = if still { budget } else { usize::from(!busy) };
        let (jobs, waiting) = self
            .tree
            .generate(budget, |key| worn.under(gpu, key, key.center(), &mut more));
        let made = worn.made - before;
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
                let bound = [&self.patch_group, &self.out_group];
                dispatch(&mut encoder, pipeline, 0, &bound, size);
            }
            let read = gpu.copy_out(&mut encoder, &self.bounds);
            gpu.queue.submit([encoder.finish()]);
            let send = self.finished.0.clone();
            on_read(read, move |ranges: Vec<[f32; 2]>| {
                let ranges = ranges.iter().map(|r| r.map(f64::from));
                // The receiver only disappears when the renderer shuts down.
                let _ = send.send(keys.into_iter().zip(ranges).collect());
            });
        }
        (jobs.len() + made, self.in_flight + waiting)
    }

    /// Draw runs of leaves into a pass that has its pipeline and groups set.
    /// `coarse` is for distant shadows.
    pub fn draw_runs(&self, pass: &mut RenderPass, runs: &Runs, coarse: bool) {
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint16);
        for (runs, grid) in [(&runs.fine, 0), (&runs.plain, 1)] {
            let grid = if coarse { 2 } else { grid };
            for run in runs {
                pass.draw_indexed(self.grids[grid]..self.grids[grid + 1], 0, run.clone());
            }
        }
    }

    /// Draw only the depth of the ground.
    pub fn draw_depth(&self, pass: &mut RenderPass, runs: &Runs) {
        pass.set_pipeline(&self.pipelines.depth);
        self.draw_runs(pass, runs, false);
    }

    /// Draw the ground into the G-buffer, over its own depth.
    pub fn draw(&self, pass: &mut RenderPass, runs: &Runs) {
        pass.set_pipeline(&self.pipelines.draw);
        self.draw_runs(pass, runs, false);
    }

    /// The worst sudden step in the tile of a level around each direction, metres, and where it is. Works the ground out anew without touching the tiles on screen; for checks only.
    pub fn walls(&self, gpu: &Gpu, places: &[DVec3], level: u8) -> Vec<(f32, DVec3)> {
        let maps = self.tree.maps.size;
        // The heights pass also stores a tile; the last layer is the last to be handed out.
        let layer = TILE_LAYERS - 1;
        let mut found = Vec::new();
        for batch in places.chunks(BATCH) {
            let located: Vec<_> = batch.iter().map(|d| TileKey::of(*d, level)).collect();
            let patches: Vec<_> = located
                .iter()
                .map(|key| {
                    let worn = self.worn.borrow_mut().under(
                        gpu,
                        *key,
                        key.center(),
                        &mut usize::MAX.clone(),
                    );
                    key.patch(layer, maps)
                        .wandered(&self.tree.drift)
                        .on(worn.expect("no limit"))
                })
                .collect();
            gpu.queue
                .write_buffer(&self.patches, 0, bytemuck::cast_slice(&patches));
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let groups = TILE_SAMPLES.div_ceil(8);
            let count = batch.len() as u32;
            let bound = [&self.patch_group, &self.out_group];
            for (pipeline, size) in [
                (&self.pipelines.heights, [groups, groups, count]),
                (&self.pipelines.walls, [count, 1, 1]),
            ] {
                dispatch(&mut encoder, pipeline, 0, &bound, size);
            }
            let read = gpu.copy_out(&mut encoder, &self.bounds);
            gpu.queue.submit([encoder.finish()]);
            let worst = read_buffer(gpu, &read);
            for (k, key) in located.into_iter().enumerate() {
                let at = worst[k * 2 + 1] as u32;
                let cell = DVec2::new(
                    f64::from(at % TILE_SAMPLES) - 1.0,
                    f64::from(at / TILE_SAMPLES) - 1.0,
                );
                let uv = key.center() + (cell / 256.0 * 2.0 - 1.0) * key.half();
                found.push((worst[k * 2], cube::direction(key.face as usize, uv)));
            }
        }
        found
    }

    /// The worn land itself; for checks.
    pub fn wear(&mut self) -> &mut Wear {
        self.worn.get_mut()
    }

    /// The finest worn ground at a place, with cells no smaller than `least` metres. Up to `budget` tiles are
    /// made for it.
    pub fn stand(&self, gpu: &Gpu, place: DVec3, least: f64, mut budget: usize) -> [[f32; 4]; 2] {
        self.worn
            .borrow_mut()
            .finest(gpu, place, least, &mut budget)
    }

    fn submit_probe(&self, gpu: &Gpu, directions: &[DVec3], budget: usize) -> Buffer {
        let patches: Vec<_> = directions
            .iter()
            .map(|d| Patch::at(*d, self.tree.maps.size).on(self.stand(gpu, *d, 0.0, budget)))
            .collect();
        gpu.queue
            .write_buffer(&self.patches, 0, bytemuck::cast_slice(&patches));
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        dispatch(
            &mut encoder,
            &self.pipelines.probe,
            0,
            &[&self.patch_group, &self.probe_group],
            [patches.len() as u32, 1, 1],
        );
        let read = gpu.copy_out(&mut encoder, &self.probe_out);
        gpu.queue.submit([encoder.finish()]);
        read
    }

    /// Exact ground heights in metres above sea level. Blocks on the GPU.
    pub fn probe(&self, gpu: &Gpu, directions: &[DVec3]) -> Vec<f64> {
        let found = self.survey(gpu, directions);
        found.iter().map(|v| f64::from(v[0])).collect()
    }

    /// The ground below a place as far as it is known, without making any for it. Blocks on the GPU.
    pub fn known(&self, gpu: &Gpu, place: DVec3) -> f64 {
        f64::from(read_buffer(gpu, &self.submit_probe(gpu, &[place], 0))[0])
    }

    /// Height, depth of fresh water (negative on land) and crease, over 1.5 on ice. Any number of places.
    pub fn survey(&self, gpu: &Gpu, directions: &[DVec3]) -> Vec<[f32; 4]> {
        let some = |some: &[DVec3]| {
            let read = read_buffer(gpu, &self.submit_probe(gpu, some, usize::MAX));
            read.as_chunks::<4>().0[..some.len()].to_vec()
        };
        directions.chunks(PROBES).flat_map(some).collect()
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
            0,
        );
        let send = self.probed.0.clone();
        on_read(read, move |v: Vec<[f32; 4]>| {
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
    worn: &TextureView,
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
            ("worn_cells", view(worn)),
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

/// Runs of consecutive leaves: those drawn with every vertex and those with every second.
#[derive(Default)]
pub struct Runs {
    fine: Vec<std::ops::Range<u32>>,
    plain: Vec<std::ops::Range<u32>>,
}

impl Runs {
    /// How many leaves there are in all.
    pub fn count(&self) -> usize {
        self.fine.iter().chain(&self.plain).map(|r| r.len()).sum()
    }
}

/// The leaves that pass a bounding-sphere test.
pub fn runs(leaves: &[Leaf], visible: impl Fn(Vec3, f32) -> bool) -> Runs {
    let mut found = Runs::default();
    for (i, leaf) in leaves.iter().enumerate() {
        if visible(leaf.center.as_vec3(), leaf.radius as f32) {
            let i = i as u32;
            let runs = if leaf.key.plain() {
                &mut found.plain
            } else {
                &mut found.fine
            };
            match runs.last_mut() {
                Some(run) if run.end == i => run.end += 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    found
}

pub fn drawable(tree: &TileTree) -> &[Leaf] {
    &tree.leaves[..tree.leaves.len().min(MAX_TILES as usize)]
}
