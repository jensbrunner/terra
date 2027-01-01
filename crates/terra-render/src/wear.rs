//! Land worn down by running water, tile by tile as it is needed.
//!
//! A tile is 512 cells along an edge and lies on the same quadtree as the tiles that are drawn, whose samples
//! fall on its cells one level further down. It is made from the one above it, which is twice as coarse; the
//! topmost ones are made from the planet's maps. The planet's
//! rivers are lines and the same for all tiles; the land wears down towards them, and the water that falls
//! between them finds its own valleys, large ones first.
//!
//! Two neighbours never see each other. They fit because each works out a margin as well, and everything
//! that happens in `STEPS` rounds reaches no further than `STEPS` cells: see `wear.wgsl`.

use std::collections::HashMap;

use glam::{DVec2, DVec3};
use terra_world::cube;
use wgpu::*;

use crate::{
    gpu::{Gpu, Layout, Slot, array_view, dispatch},
    tree::{Patch, TileKey},
};

/// Cells along the edge of a tile.
pub const CORE: usize = 512;
/// Rounds of wear.
pub const STEPS: usize = 24;
/// Cells kept beyond each edge: what a finer tile may look at.
pub const PAD: usize = 60;
/// Cells worked out beyond each edge. The outermost are wrong, and that spreads by a cell a round.
pub const MARGIN: usize = STEPS + PAD;
/// Cells along the edge of all that is worked out.
pub const SIDE: usize = CORE + 1 + 2 * MARGIN;
/// Cells along the edge of what is kept.
pub const KEPT: usize = CORE + 1 + 2 * PAD;
/// The level on the quadtree of the topmost tiles, with cells of 4.9 km, and of the finest, 2.4 m.
pub const FIRST: u8 = 2;
pub const LAST: u8 = 13;
/// Workgroups for every cell.
const ALL: [u32; 3] = [(SIDE as u32).div_ceil(8), (SIDE as u32).div_ceil(8), 1];
/// Tiles kept, 3.2 MB each.
const LAYERS: u32 = 500;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Job {
    origin: [i32; 2],
    face: i32,
    level: i32,
    above: [i32; 2],
    first: u32,
    cell: f32,
    layers: [i32; 2],
}

impl TileKey {
    /// The tile a drawn one takes its ground from, and the one its parent does.
    fn under(tile: TileKey) -> Option<(Self, Option<Self>)> {
        let level = tile.level.checked_sub(1)?.min(LAST);
        if level < FIRST {
            return None;
        }
        let up = tile.level - level;
        let key = Self {
            level,
            x: tile.x >> up,
            y: tile.y >> up,
            ..tile
        };
        let above = match tile.level {
            l if l > LAST + 1 => Some(key),
            _ => (level > FIRST).then(|| key.parent()),
        };
        Some((key, above))
    }

    /// Edge of a cell, metres, in the middle of a face.
    pub fn cell_m(self) -> f64 {
        let edge = std::f64::consts::FRAC_PI_2 * terra_world::PLANET_RADIUS_M;
        edge / f64::from(1_u32 << self.level) / CORE as f64
    }

    fn origin(self, margin: usize) -> [i32; 2] {
        [self.x, self.y].map(|v| v as i32 * CORE as i32 - margin as i32)
    }

    /// Where a place on its face lies among the cells kept, the layer, and cells per radian:
    /// `Patch::worn` in `terrain.wgsl`.
    fn seat(self, layer: u32, uv: DVec2) -> [f32; 4] {
        let n = f64::from(1_u32 << self.level) * CORE as f64;
        let tile = DVec2::new(f64::from(self.x), f64::from(self.y)) * CORE as f64;
        let at = (uv * 0.5 + 0.5) * n - tile + PAD as f64;
        let scale = n / std::f64::consts::FRAC_PI_2;
        [at.x as f32, at.y as f32, layer as f32, scale as f32]
    }
}

/// Blocks of cells along an edge that a tile lies in: see `river_by` in `wear.wgsl`.
const BLOCK: i32 = 256;
pub const BLOCKS: usize = 4;

/// No worn ground at all.
pub const NONE: [[f32; 4]; 2] = [[0.0, 0.0, -1.0, 0.0]; 2];

struct Pipelines {
    seed: ComputePipeline,
    wear: ComputePipeline,
    keep: ComputePipeline,
}

impl Pipelines {
    fn new(gpu: &Gpu, land: &Layout, [job, ways, round, out]: &[Layout; 4]) -> Self {
        let module = gpu.module("wear");
        Self {
            seed: gpu.compute(&module, "seed", &[land, job, ways]),
            wear: gpu.compute(&module, "wear", &[land, job, ways, round]),
            keep: gpu.compute(&module, "keep", &[land, job, ways, out]),
        }
    }
}

struct Kept {
    layer: u32,
    used: u64,
}

pub struct Wear {
    layouts: [Layout; 4],
    pipelines: Pipelines,
    /// The land as it was on arrival. None before there is any.
    land: Option<BindGroup>,
    /// How many cells along a face the maps have.
    maps: usize,
    /// The blocks of the tile being made, in `land`.
    pub patches: Buffer,
    job: Buffer,
    rocks: Buffer,
    ground: Buffer,
    /// What each round reads and writes, in turns.
    ways: [BindGroup; 2],
    /// The number of each round.
    rounds: Vec<BindGroup>,
    /// Every tile kept, for the ground and to make finer ones from.
    pub cells: TextureView,
    texture: Texture,
    views: Vec<TextureView>,
    kept: HashMap<TileKey, Kept>,
    free: Vec<u32>,
    clock: u64,
    /// A tile whose ground is ready to be worn: see `go_on`.
    begun: Option<(TileKey, u32, BindGroup)>,
    /// Tiles made so far.
    pub made: usize,
}

impl Wear {
    pub fn new(gpu: &Gpu, terrain: &Layout) -> Self {
        let layouts = [
            gpu.layout(&[
                ("job", Slot::Uniform),
                ("above", Slot::WholeArray),
                ("rocks", Slot::Read),
                ("ground", Slot::Write),
            ]),
            gpu.layout(&[("now", Slot::Read), ("next", Slot::Write)]),
            gpu.layout(&[("turn", Slot::Uniform)]),
            gpu.layout(&[
                ("turn", Slot::Uniform),
                ("kept", Slot::StoreArray(TextureFormat::Rg32Uint)),
            ]),
        ];
        let rounds = (0..STEPS as u32)
            .map(|k| {
                let bytes = [k, 0, 0, 0];
                let buffer =
                    gpu.filled("turn", bytemuck::cast_slice(&bytes), BufferUsages::UNIFORM);
                gpu.bind(&layouts[2], &[("turn", buffer.as_entire_binding())])
            })
            .collect();
        let cells = |label| {
            let size = (SIDE * SIDE * 16) as u64;
            gpu.buffer(label, size, BufferUsages::STORAGE)
        };
        let (one, other) = (cells("wear, even rounds"), cells("wear, odd rounds"));
        let way = |now: &Buffer, next: &Buffer| {
            gpu.bind(
                &layouts[1],
                &[
                    ("now", now.as_entire_binding()),
                    ("next", next.as_entire_binding()),
                ],
            )
        };
        let texture = gpu.texture(
            "worn tiles",
            [KEPT as u32, KEPT as u32, LAYERS],
            TextureFormat::Rg32Uint,
            TextureUsages::STORAGE_BINDING
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        );
        // One layer at a time, for a tile is read while another is written.
        let views = (0..LAYERS)
            .map(|k| {
                texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    base_array_layer: k,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Self {
            pipelines: Pipelines::new(gpu, terrain, &layouts),
            land: None,
            maps: 0,
            patches: gpu.buffer(
                "blocks to wear",
                (BLOCKS * BLOCKS * size_of::<Patch>()) as u64,
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            ),
            job: gpu.buffer(
                "job",
                size_of::<Job>() as u64,
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            ),
            rocks: gpu.filled(
                "rocks",
                bytemuck::cast_slice(&layers()),
                BufferUsages::STORAGE,
            ),
            ground: cells("ground to wear"),
            ways: [way(&one, &other), way(&other, &one)],
            rounds,
            layouts,
            cells: array_view(&texture),
            texture,
            views,
            kept: HashMap::new(),
            free: (0..LAYERS).rev().collect(),
            clock: 0,
            begun: None,
            made: 0,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, terrain: &Layout) {
        self.pipelines = Pipelines::new(gpu, terrain, &self.layouts);
        self.forget();
    }

    fn forget(&mut self) {
        self.kept.clear();
        self.begun = None;
        self.free = (0..LAYERS).rev().collect();
    }

    /// Start over on other land, as `land` binds it with `patches`. It stays as it is then: were it to change,
    /// tiles made sooner and later would not fit.
    pub fn settle_on(&mut self, land: BindGroup, maps: usize) {
        self.land = Some(land);
        self.maps = maps;
        self.forget();
    }

    /// What a drawn tile stands on, for its `Patch`. Nothing if that is still to be made and `budget`, which
    /// counts the tiles that may be, is used up.
    pub fn under(
        &mut self,
        gpu: &Gpu,
        tile: TileKey,
        uv: DVec2,
        budget: &mut usize,
    ) -> Option<[[f32; 4]; 2]> {
        let Some((key, above)) = TileKey::under(tile).filter(|_| self.land.is_some()) else {
            return Some(NONE);
        };
        let layer = self.reach(gpu, key, budget)?;
        let above = match above {
            Some(above) => above.seat(self.reach(gpu, above, budget)?, uv),
            None => NONE[1],
        };
        Some([key.seat(layer, uv), above])
    }

    /// The finest there is of a place, with cells no smaller than `least`. With a budget it is made first.
    pub fn finest(
        &mut self,
        gpu: &Gpu,
        direction: DVec3,
        least: f64,
        budget: &mut usize,
    ) -> [[f32; 4]; 2] {
        if self.land.is_none() {
            return NONE;
        }
        let (_, uv) = cube::locate(direction);
        for level in (FIRST..=LAST).rev() {
            let key = TileKey::of(direction, level);
            if key.cell_m() < least {
                continue;
            }
            if let Some(layer) = self.reach(gpu, key, budget) {
                return [key.seat(layer, uv); 2];
            }
        }
        NONE
    }

    /// The layer of a tile, made now if need be and allowed, after those above it.
    fn reach(&mut self, gpu: &Gpu, key: TileKey, budget: &mut usize) -> Option<u32> {
        if *budget > 0 {
            self.go_on(gpu);
        }
        self.clock += 1;
        let clock = self.clock;
        if let Some(kept) = self.kept.get_mut(&key) {
            kept.used = clock;
            return Some(kept.layer);
        }
        let above = match key.level {
            FIRST => None,
            _ => Some(self.reach(gpu, key.parent(), budget)?),
        };
        *budget = budget.checked_sub(1)?;
        let layer = self.free.pop().unwrap_or_else(|| {
            let oldest = self.kept.iter().min_by_key(|(_, k)| k.used);
            let key = *oldest.expect("all layers are in use").0;
            self.kept.remove(&key).expect("just found").layer
        });
        let group = self.begin(gpu, key, above, layer);
        // Large tiles hold whole ranges, which take as long to raise as to wear down.
        if *budget == 0 && key.level < 11 {
            self.begun = Some((key, layer, group));
            return None;
        }
        self.finish(gpu, key, layer, &group);
        Some(layer)
    }

    /// Wear down the tile begun in the last frame. Tells whether there was one: then that is enough for now.
    pub fn go_on(&mut self, gpu: &Gpu) -> bool {
        let Some((key, layer, group)) = self.begun.take() else {
            return false;
        };
        self.finish(gpu, key, layer, &group);
        true
    }

    /// Lay out the ground of a tile as its rivers and mountains have it.
    fn begin(&self, gpu: &Gpu, key: TileKey, above: Option<u32>, layer: u32) -> BindGroup {
        let land = self.land.as_ref().expect("there is land");
        let job = Job {
            origin: key.origin(MARGIN),
            face: i32::from(key.face),
            level: i32::from(key.level),
            above: above.map_or([0; 2], |_| key.parent().origin(PAD)),
            first: u32::from(above.is_none()),
            cell: key.cell_m() as f32,
            layers: [0; 2],
        };
        gpu.queue
            .write_buffer(&self.job, 0, bytemuck::bytes_of(&job));
        let cells = f64::from(1_u32 << key.level) * CORE as f64;
        let first = key.origin(MARGIN).map(|v| v.div_euclid(BLOCK));
        let blocks: Vec<_> = (0..(BLOCKS * BLOCKS) as i32)
            .map(|k| {
                let at = [first[0] + k % BLOCKS as i32, first[1] + k / BLOCKS as i32];
                let middle =
                    at.map(|v| (f64::from(v) + 0.5) * f64::from(BLOCK) / cells * 2.0 - 1.0);
                Patch::new(
                    key.face as usize,
                    DVec2::from(middle),
                    f64::from(BLOCK) / cells,
                    key.cell_m(),
                    0,
                    self.maps,
                )
            })
            .collect();
        gpu.queue
            .write_buffer(&self.patches, 0, bytemuck::cast_slice(&blocks));
        let view = BindingResource::TextureView;
        // The topmost look at nothing above them, so any layer but their own will do.
        let above = above.unwrap_or((layer + 1) % LAYERS);
        let group = gpu.bind(
            &self.layouts[0],
            &[
                ("job", self.job.as_entire_binding()),
                ("above", view(&self.views[above as usize])),
                ("rocks", self.rocks.as_entire_binding()),
                ("ground", self.ground.as_entire_binding()),
            ],
        );
        gpu.submit(|encoder| {
            let bound = [land, &group, &self.ways[1]];
            dispatch(encoder, &self.pipelines.seed, 0, &bound, ALL);
        });
        group
    }

    /// Wear it down and keep it.
    fn finish(&mut self, gpu: &Gpu, key: TileKey, layer: u32, group: &BindGroup) {
        let land = self.land.as_ref().expect("there is land");
        let view = BindingResource::TextureView;
        let out = gpu.bind(
            &self.layouts[3],
            &[
                ("turn", self.job.as_entire_binding()),
                ("kept", view(&self.views[layer as usize])),
            ],
        );
        gpu.submit(|encoder| {
            let Pipelines { wear, keep, .. } = &self.pipelines;
            for (k, round) in self.rounds.iter().enumerate() {
                dispatch(
                    encoder,
                    wear,
                    0,
                    &[land, group, &self.ways[k % 2], round],
                    ALL,
                );
            }
            // An even number of rounds ends where the first one began.
            const { assert!(STEPS.is_multiple_of(2)) };
            let n = (KEPT as u32).div_ceil(8);
            let bound = [land, group, &self.ways[0], &out];
            dispatch(encoder, keep, 0, &bound, [n, n, 1]);
        });
        self.made += 1;
        let used = self.clock;
        self.kept.insert(key, Kept { layer, used });
    }

    /// Make a tile and all above it, and copy its cells out; for checks only.
    pub fn show(&mut self, gpu: &Gpu, key: TileKey) -> Buffer {
        let layer = self
            .reach(gpu, key, &mut usize::MAX.clone())
            .expect("no limit");
        let row = (KEPT as u32 * 8).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let out = gpu.buffer(
            "cells of a tile",
            u64::from(row) * KEPT as u64,
            BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        );
        gpu.submit(|encoder| {
            encoder.copy_texture_to_buffer(
                TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: Origin3d {
                        z: layer,
                        ..Default::default()
                    },
                    aspect: TextureAspect::All,
                },
                TexelCopyBufferInfo {
                    buffer: &out,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                Extent3d {
                    width: KEPT as u32,
                    height: KEPT as u32,
                    depth_or_array_layers: 1,
                },
            );
        });
        out
    }

    /// Have every tile made anew; for checks only.
    pub fn start_over(&mut self) {
        self.forget();
    }
}

/// The layers of rock, one metre an entry: how hard each is, 0..1. `hard_at` in `wear.wgsl` repeats them.
const ROCKS: usize = 4096;

/// Hard and soft layers of uneven thickness.
fn layers() -> Vec<f32> {
    let hash = |k: usize, salt: u32| {
        let h = (k as u32 ^ salt.wrapping_mul(0x2c1b_3c6d)).wrapping_mul(0x9e37_79b9);
        ((h ^ (h >> 15)).wrapping_mul(0x297a_2d39) >> 12) as f32 / (1 << 20) as f32
    };
    let mut rocks = Vec::with_capacity(ROCKS);
    let mut k = 0;
    while rocks.len() < ROCKS {
        let thick = (12.0 + 78.0 * hash(k, 1) * hash(k, 2)) as usize;
        let hard = if k.is_multiple_of(2) {
            0.55 + 0.45 * hash(k, 3)
        } else {
            0.25 * hash(k, 3)
        };
        rocks.extend(std::iter::repeat_n(hard, thick));
        k += 1;
    }
    rocks.truncate(ROCKS);
    // No bed ends like a cut cake.
    (0..ROCKS)
        .map(|i| (0..5).map(|d| rocks[(i + d) % ROCKS]).sum::<f32>() / 5.0)
        .collect()
}
