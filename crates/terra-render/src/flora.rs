//! Everything that stands on the ground, planted and culled by the GPU.
//!
//! Terrain tiles of three fixed levels each own a grove: 4096 candidate spots that
//! `plant.wgsl` fills once. Every frame `cull.wgsl` sorts the groves near the camera
//! into indirect draws: meshes up close, captured views further out, and shadows.

use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
};

use bytemuck::{Pod, Zeroable};
use glam::DVec3;
use wgpu::*;

use crate::{
    gpu::{Gpu, Layout, Raster, Slot, array_view, dispatch, layer_view, mip_view, on_read},
    plants,
    probe::Solid,
    tree::{Tile, TileKey, TileTree},
};

/// Tile level and reach in metres of trees, of bushes and stones, and of grass.
pub const LAYERS: [(u8, f64); 3] = [(14, 3300.0), (16, 900.0), (18, 115.0)];
/// Most groves asked for solids, and most solids answered.
const NEAR_GROVES: usize = 16;
const NEAR_SOLIDS: usize = 96;
pub const PER_GROVE: u64 = 4096;
const SLOTS: usize = 1024;
const MAX_GROVES: usize = 768;
pub const LIST: u64 = 196_608;
pub const MESHES: u32 = 13;
pub const CARDS: u32 = 7;
/// Kinds that throw a shadow: all but the last two, hay and grass.
const SHADED: u32 = MESHES - 2;
/// Shadow cascades plants are drawn into.
const SHADOWS: u32 = 4;
/// Fine meshes, plain meshes and cards for the eye, then for each shadow cascade the kinds that
/// throw one as meshes, and as cards.
const PER_CASCADE: u32 = SHADED + CARDS;
const LISTS: u32 = 2 * MESHES + CARDS + SHADOWS * PER_CASCADE;
const ATLAS: u32 = 2048;
const ATLAS_LEVELS: u32 = 6;
const CARD: TextureFormat = TextureFormat::Rgba8Unorm;
/// Metres up to which fine meshes and plain ones are drawn, and beyond which nothing is.
pub const REACH: [[f32; 3]; MESHES as usize] = [
    [42.0, 170.0, 3170.0],
    [42.0, 170.0, 3170.0],
    [42.0, 170.0, 3170.0],
    [42.0, 170.0, 3170.0],
    [42.0, 170.0, 3170.0],
    [42.0, 170.0, 3170.0],
    [18.0, 75.0, 865.0],
    [14.0, 110.0, 110.0],
    [18.0, 420.0, 420.0],
    [18.0, 865.0, 865.0],
    [18.0, 865.0, 865.0],
    [16.0, 112.0, 112.0],
    [13.0, 110.0, 110.0],
];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Grove {
    center: [f32; 3],
    slot: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Job {
    tile: Tile,
    slot: u32,
    layer: u32,
    x: u32,
    y: u32,
}

struct Pipelines {
    plant: ComputePipeline,
    cull: ComputePipeline,
    near: ComputePipeline,
    mesh: RenderPipeline,
    card: RenderPipeline,
    mesh_shadow: RenderPipeline,
    card_shadow: RenderPipeline,
}

struct Layouts {
    plant: Layout,
    cull: Layout,
    near: Layout,
    draw: Layout,
    list: Layout,
}

pub struct Flora {
    layouts: Layouts,
    pipelines: Pipelines,
    jobs: Buffer,
    groves: Buffer,
    draws: Buffer,
    indices: Buffer,
    plant_group: BindGroup,
    cull_group: BindGroup,
    draw_group: BindGroup,
    lists: Vec<BindGroup>,
    /// Zeroed indirect arguments, uploaded before every cull.
    blank: Vec<[u32; 5]>,
    slots: HashMap<(TileKey, u32), (usize, u64)>,
    free: Vec<usize>,
    /// Tiles whose ground is no longer the one their plants stand on.
    changed: HashSet<TileKey>,
    clock: u64,
    count: u32,
    near: Near,
}

/// Trunks and boulders around the camera, asked for now and answered a few frames later.
struct Near {
    groves: Buffer,
    found: Buffer,
    group: BindGroup,
    answers: (mpsc::Sender<Vec<Solid>>, mpsc::Receiver<Vec<Solid>>),
    asked: bool,
}

impl Flora {
    pub fn new(
        gpu: &Gpu,
        scene_layout: &Layout,
        scene: &BindGroup,
        targets: &[TextureFormat; 2],
    ) -> Self {
        let layouts = Layouts {
            plant: gpu.layout(&[("jobs", Slot::Read), ("pool", Slot::Write)]),
            cull: gpu.layout(&[
                ("groves", Slot::Read),
                ("pool", Slot::Read),
                ("kinds", Slot::Read),
                ("visible", Slot::Write),
                ("draws", Slot::Write),
            ]),
            near: gpu.layout(&[
                ("groves", Slot::Read),
                ("pool", Slot::Read),
                ("found", Slot::Write),
            ]),
            draw: gpu.layout(&[
                ("groves", Slot::Read),
                ("pool", Slot::Read),
                ("kinds", Slot::Read),
                ("visible", Slot::Read),
                ("vertices", Slot::Read),
                ("leaf", Slot::FloatArray),
                ("card_color", Slot::FloatArray),
                ("card_normal", Slot::FloatArray),
            ]),
            list: gpu.layout(&[("draw", Slot::Uniform)]),
        };
        let pipelines = Pipelines::new(gpu, scene_layout, &layouts, targets);

        let models = plants::models();
        let mut corners = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut spans = Vec::new();
        let mut kinds = Vec::new();
        for (both, reach) in models.iter().zip(REACH) {
            spans.push(both.each_ref().map(|model| {
                let span = [indices.len() as u32, model.indices.len() as u32];
                let first = corners.len() as u32;
                corners.extend_from_slice(&model.corners);
                indices.extend(model.indices.iter().map(|i| i + first));
                span
            }));
            let ball = both[0].reach.max(both[1].reach);
            kinds.push([both[0].height, ball, reach[0], reach[1], reach[2]]);
        }
        let corners = gpu.filled(
            "plant corners",
            bytemuck::cast_slice(&corners),
            BufferUsages::STORAGE,
        );
        let indices = gpu.filled(
            "plant indices",
            bytemuck::cast_slice(&indices),
            BufferUsages::INDEX,
        );
        let kinds = gpu.filled(
            "plant kinds",
            bytemuck::cast_slice(&kinds),
            BufferUsages::STORAGE,
        );

        let list = |list: u32, kind: u32, cascade: u32| {
            let data = gpu.filled(
                "plant list",
                bytemuck::bytes_of(&[list, kind, cascade, 0]),
                BufferUsages::UNIFORM,
            );
            gpu.bind(&layouts.list, &[("draw", data.as_entire_binding())])
        };
        let mut lists = Vec::new();
        let mut blank = Vec::new();
        let quad = [6, 0, 0, 0, 0];
        for detail in [0, 1] {
            for (k, both) in (0..MESHES).zip(&spans) {
                lists.push(list(blank.len() as u32, k, 0));
                let [first, count] = both[detail];
                blank.push([count, 0, first, 0, 0]);
            }
        }
        for k in 0..CARDS {
            lists.push(list(blank.len() as u32, k, 0));
            blank.push(quad);
        }
        for cascade in 0..SHADOWS {
            for k in 0..SHADED {
                lists.push(list(blank.len() as u32, k, cascade));
                let [first, count] = spans[k as usize][usize::from(cascade > 0)];
                blank.push([count, 0, first, 0, 0]);
            }
            for k in 0..CARDS {
                lists.push(list(blank.len() as u32, k, cascade));
                blank.push(quad);
            }
        }

        let storage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let jobs = gpu.buffer(
            "plant jobs",
            (MAX_GROVES * size_of::<Job>()) as u64,
            storage,
        );
        let pool = gpu.buffer("plants", SLOTS as u64 * PER_GROVE * 16, storage);
        let groves = gpu.buffer("groves", (MAX_GROVES * size_of::<Grove>()) as u64, storage);
        let visible = gpu.buffer("visible plants", u64::from(LISTS) * LIST * 4, storage);
        let draws = gpu.buffer(
            "plant draws",
            u64::from(LISTS) * 20,
            storage | BufferUsages::INDIRECT,
        );

        let near_groves = gpu.buffer(
            "near groves",
            (NEAR_GROVES * size_of::<Grove>()) as u64,
            storage,
        );
        let found = gpu.buffer(
            "near solids",
            16 + 16 * NEAR_SOLIDS as u64 + 16,
            storage | BufferUsages::COPY_SRC,
        );
        let near = Near {
            group: gpu.bind(
                &layouts.near,
                &[
                    ("groves", near_groves.as_entire_binding()),
                    ("pool", pool.as_entire_binding()),
                    ("found", found.as_entire_binding()),
                ],
            ),
            groves: near_groves,
            found,
            answers: mpsc::channel(),
            asked: false,
        };
        let leaf = leaf_texture(gpu);
        let [color, normal] = capture(
            gpu,
            scene_layout,
            scene,
            &layouts.list,
            &kinds,
            &corners,
            &indices,
            &spans,
            &leaf,
        );
        let view = BindingResource::TextureView;
        Self {
            plant_group: gpu.bind(
                &layouts.plant,
                &[
                    ("jobs", jobs.as_entire_binding()),
                    ("pool", pool.as_entire_binding()),
                ],
            ),
            cull_group: gpu.bind(
                &layouts.cull,
                &[
                    ("groves", groves.as_entire_binding()),
                    ("pool", pool.as_entire_binding()),
                    ("kinds", kinds.as_entire_binding()),
                    ("visible", visible.as_entire_binding()),
                    ("draws", draws.as_entire_binding()),
                ],
            ),
            draw_group: gpu.bind(
                &layouts.draw,
                &[
                    ("groves", groves.as_entire_binding()),
                    ("pool", pool.as_entire_binding()),
                    ("kinds", kinds.as_entire_binding()),
                    ("visible", visible.as_entire_binding()),
                    ("vertices", corners.as_entire_binding()),
                    ("leaf", view(&leaf)),
                    ("card_color", view(&color)),
                    ("card_normal", view(&normal)),
                ],
            ),
            layouts,
            pipelines,
            jobs,
            groves,
            draws,
            indices,
            lists,
            blank,
            slots: HashMap::new(),
            free: (0..SLOTS).rev().collect(),
            changed: HashSet::new(),
            clock: 0,
            count: 0,
            near,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene_layout: &Layout, targets: &[TextureFormat; 2]) {
        self.pipelines = Pipelines::new(gpu, scene_layout, &self.layouts, targets);
        self.uproot();
    }

    /// Forget every plant, for new ground.
    pub fn uproot(&mut self) {
        self.slots.clear();
        self.changed.clear();
        self.free = (0..SLOTS).rev().collect();
        self.count = 0;
        self.near.answers = mpsc::channel();
        self.near.asked = false;
    }

    /// The ground of a tile has changed: plant it again, in place.
    pub fn replant(&mut self, key: TileKey) {
        self.changed.insert(key);
    }

    /// Ask what stands around the camera; returns the newest answer, if one has come.
    pub fn solids(
        &mut self,
        gpu: &Gpu,
        scene: &BindGroup,
        tree: &TileTree,
        camera: DVec3,
    ) -> Option<Vec<Solid>> {
        let answer = self.near.answers.1.try_iter().last();
        if answer.is_some() {
            self.near.asked = false;
        }
        if self.near.asked {
            return answer;
        }
        let groves: Vec<Grove> = tree
            .stands
            .iter()
            .filter(|stand| stand.kind < 2 && stand.gap < 30.0)
            .filter_map(|stand| {
                let slot = self.slots.get(&(stand.key, stand.part))?.0 as u32;
                Some(Grove {
                    center: (stand.key.point() - camera).as_vec3().to_array(),
                    slot,
                })
            })
            .take(NEAR_GROVES)
            .collect();
        if groves.is_empty() {
            return answer.or(Some(Vec::new()));
        }
        self.near.asked = true;
        gpu.queue
            .write_buffer(&self.near.groves, 0, bytemuck::cast_slice(&groves));
        gpu.queue.write_buffer(&self.near.found, 0, &[0; 16]);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        dispatch(
            &mut encoder,
            &self.pipelines.near,
            0,
            &[scene, &self.near.group],
            [PER_GROVE as u32 / 64, groves.len() as u32, 1],
        );
        let read = gpu.copy_out(&mut encoder, &self.near.found);
        gpu.queue.submit([encoder.finish()]);
        let send = self.near.answers.0.clone();
        on_read(read, move |words: Vec<[u32; 4]>| {
            // The spare words of the header round it up to two rows.
            let count = (words[0][0] as usize).min(NEAR_SOLIDS);
            let solids = words[2..2 + count]
                .iter()
                .flat_map(|w| {
                    let kind = w[3] & 15;
                    let size = f64::from(w[3] >> 4 & 63) / 63.0 * 2.0;
                    let at = |k: usize| f64::from(f32::from_bits(w[k]));
                    let foot = camera + DVec3::new(at(0), at(1), at(2));
                    // What lies is a row of short posts.
                    let (posts, along) = if kind == plants::LOG {
                        let turn = f64::from(w[3] >> 10 & 63) / 64.0 * std::f64::consts::TAU;
                        (
                            -4..=4,
                            lying(foot.normalize(), turn) * plants::LOG_HALF_M / 4.0,
                        )
                    } else {
                        (0..=0, DVec3::ZERO)
                    };
                    let solid = plants::SOLID[kind as usize];
                    posts.filter_map(move |k| {
                        let [radius, height] = solid?;
                        Some(Solid {
                            foot: foot + along * f64::from(k) * size,
                            radius: radius * size,
                            height: height * size,
                        })
                    })
                })
                .collect();
            // The receiver is gone once the ground has changed.
            let _ = send.send(solids);
        });
        answer
    }

    /// Plant up to `budget` new groves near the camera; returns how many still wait.
    pub fn grow(
        &mut self,
        gpu: &Gpu,
        scene: &BindGroup,
        tree: &TileTree,
        camera: DVec3,
        budget: usize,
    ) -> usize {
        self.clock += 1;
        let mut jobs = Vec::new();
        let mut waiting = 0;
        let mut later = HashSet::new();
        for stand in tree.stands.iter().take(MAX_GROVES) {
            if let Some(slot) = self.slots.get_mut(&(stand.key, stand.part)) {
                slot.1 = self.clock;
                if self.changed.contains(&stand.key) {
                    if jobs.len() >= budget.min(MAX_GROVES) {
                        later.insert(stand.key);
                        waiting += 1;
                        continue;
                    }
                    jobs.push(Job {
                        tile: tree.tile(stand.key, stand.layer, camera),
                        slot: slot.0 as u32,
                        layer: stand.kind | stand.part << 4,
                        x: stand.key.x,
                        y: stand.key.y,
                    });
                }
                continue;
            }
            if jobs.len() == budget.min(MAX_GROVES) {
                waiting += 1;
                continue;
            }
            let Some(slot) = self.free.pop().or_else(|| self.evict()) else {
                break;
            };
            self.slots
                .insert((stand.key, stand.part), (slot, self.clock));
            jobs.push(Job {
                tile: tree.tile(stand.key, stand.layer, camera),
                slot: slot as u32,
                layer: stand.kind | stand.part << 4,
                x: stand.key.x,
                y: stand.key.y,
            });
        }
        // What is out of sight by now will be planted anew when it comes back.
        let gone = std::mem::replace(&mut self.changed, later);
        self.slots.retain(|(key, _), slot| {
            let keep = slot.1 == self.clock || !gone.contains(key);
            if !keep {
                self.free.push(slot.0);
            }
            keep
        });
        if !jobs.is_empty() {
            gpu.queue
                .write_buffer(&self.jobs, 0, bytemuck::cast_slice(&jobs));
            gpu.submit(|encoder| {
                dispatch(
                    encoder,
                    &self.pipelines.plant,
                    0,
                    &[scene, &self.plant_group],
                    [PER_GROVE as u32 / 64, jobs.len() as u32, 1],
                );
            });
        }
        waiting
    }

    fn evict(&mut self) -> Option<usize> {
        let (&key, _) = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.1 + 1 < self.clock)
            .min_by_key(|(_, slot)| slot.1)?;
        self.slots.remove(&key).map(|slot| slot.0)
    }

    /// Fill this frame's draw lists.
    pub fn cull(
        &mut self,
        gpu: &Gpu,
        scene: &BindGroup,
        tree: &TileTree,
        camera: DVec3,
        encoder: &mut CommandEncoder,
        timing: Option<ComputePassTimestampWrites>,
    ) {
        let groves: Vec<Grove> = tree
            .stands
            .iter()
            .filter_map(|stand| {
                let slot = self.slots.get(&(stand.key, stand.part))?.0 as u32;
                Some(Grove {
                    center: (stand.key.point() - camera).as_vec3().to_array(),
                    slot,
                })
            })
            .take(MAX_GROVES)
            .collect();
        self.count = groves.len() as u32;
        gpu.queue
            .write_buffer(&self.groves, 0, bytemuck::cast_slice(&groves));
        gpu.queue
            .write_buffer(&self.draws, 0, bytemuck::cast_slice(&self.blank));
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("cull"),
            timestamp_writes: timing,
        });
        if self.count > 0 {
            pass.set_pipeline(&self.pipelines.cull);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, &self.cull_group, &[]);
            pass.dispatch_workgroups(PER_GROVE as u32 / 64, self.count, 1 + SHADOWS);
        }
    }

    fn run(&self, pass: &mut RenderPass, first: u32, kinds: std::ops::Range<u32>, cards: bool) {
        for k in kinds {
            let list = first + k;
            pass.set_bind_group(2, &self.lists[list as usize], &[]);
            let at = u64::from(list) * 20;
            if cards {
                pass.draw_indirect(&self.draws, at);
            } else {
                pass.draw_indexed_indirect(&self.draws, at);
            }
        }
    }

    /// Into the G-buffer. Expects group 0 to be the scene.
    pub fn draw(&self, pass: &mut RenderPass) {
        if self.count == 0 {
            return;
        }
        pass.set_bind_group(1, &self.draw_group, &[]);
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
        pass.set_pipeline(&self.pipelines.mesh);
        self.run(pass, 0, 0..2 * MESHES, false);
        pass.set_pipeline(&self.pipelines.card);
        self.run(pass, 2 * MESHES, 0..CARDS, true);
    }

    /// Into one shadow cascade. Expects group 0 to be the scene.
    pub fn draw_shadow(&self, pass: &mut RenderPass, cascade: u32) {
        if self.count == 0 || cascade >= SHADOWS {
            return;
        }
        let first = 2 * MESHES + CARDS + cascade * PER_CASCADE;
        pass.set_bind_group(1, &self.draw_group, &[]);
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
        pass.set_pipeline(&self.pipelines.card_shadow);
        self.run(pass, first + SHADED, 0..CARDS, true);
        pass.set_pipeline(&self.pipelines.mesh_shadow);
        self.run(pass, first, 0..SHADED, false);
    }
}

impl Pipelines {
    fn new(gpu: &Gpu, scene: &Layout, layouts: &Layouts, targets: &[TextureFormat; 2]) -> Self {
        let foliage = gpu.module("foliage");
        let groups = [scene, &layouts.draw, &layouts.list];
        let raster = |vertex, fragment, targets| {
            gpu.raster(
                &foliage,
                &groups,
                Raster {
                    vertex,
                    fragment,
                    targets,
                    depth: Some(CompareFunction::Greater),
                    ..Default::default()
                },
            )
        };
        Self {
            plant: gpu.compute(&gpu.module("plant"), "plant", &[scene, &layouts.plant]),
            cull: gpu.compute(&gpu.module("cull"), "cull", &[scene, &layouts.cull]),
            near: gpu.compute(&gpu.module("near"), "near", &[scene, &layouts.near]),
            mesh: raster("mesh", Some("mesh_color"), targets),
            card: raster("card", Some("card_paint"), targets),
            mesh_shadow: raster("mesh_shadow", Some("mesh_cut"), &[]),
            card_shadow: raster("card_shadow", Some("card_cut"), &[]),
        }
    }
}

/// The way a model's x axis points once it is planted; mirrors `stand` in flora.wgsl.
fn lying(up: DVec3, turn: f64) -> DVec3 {
    let pole = if up.z.abs() < 0.8 { DVec3::Z } else { DVec3::X };
    let x = up.cross(pole).normalize();
    x * turn.cos() + x.cross(up) * turn.sin()
}

fn leaf_texture(gpu: &Gpu) -> TextureView {
    let (texels, levels) = plants::leaves();
    let size = plants::LEAF_SIZE as u32;
    array_view(&gpu.painted(
        "leaves",
        [size, size, plants::LEAF_LAYERS as u32],
        levels,
        CARD,
        bytemuck::cast_slice(&texels),
    ))
}

/// Photograph the first kinds from a hemisphere of directions.
#[allow(clippy::too_many_arguments)]
fn capture(
    gpu: &Gpu,
    scene_layout: &Layout,
    scene: &BindGroup,
    list_layout: &Layout,
    kinds: &Buffer,
    corners: &Buffer,
    indices: &Buffer,
    spans: &[[[u32; 2]; 2]],
    leaf: &TextureView,
) -> [TextureView; 2] {
    const DEPTH: TextureFormat = TextureFormat::Depth32Float;
    let atlas = ["card colour", "card normal"].map(|label| {
        gpu.mipped(
            label,
            [ATLAS, ATLAS, CARDS],
            ATLAS_LEVELS,
            TextureDimension::D2,
            CARD,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::STORAGE_BINDING
                | TextureUsages::TEXTURE_BINDING,
        )
    });
    let depth = gpu
        .texture(
            "card depth",
            [ATLAS, ATLAS, 1],
            DEPTH,
            TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
    let layout = gpu.layout(&[
        ("kinds", Slot::Read),
        ("vertices", Slot::Read),
        ("leaf", Slot::FloatArray),
    ]);
    let group = gpu.bind(
        &layout,
        &[
            ("kinds", kinds.as_entire_binding()),
            ("vertices", corners.as_entire_binding()),
            ("leaf", BindingResource::TextureView(leaf)),
        ],
    );
    let pipeline = gpu.raster(
        &gpu.module("capture"),
        &[scene_layout, &layout, list_layout],
        Raster {
            targets: &[CARD, CARD],
            depth: Some(CompareFunction::Greater),
            ..Default::default()
        },
    );
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    for kind in 0..CARDS {
        let data = gpu.filled(
            "card kind",
            bytemuck::bytes_of(&[0, kind, 0, 0]),
            BufferUsages::UNIFORM,
        );
        let list = gpu.bind(list_layout, &[("draw", data.as_entire_binding())]);
        let layers = [0, 1].map(|i: usize| layer_view(&atlas[i], kind));
        let color = |i: usize| {
            Some(RenderPassColorAttachment {
                view: &layers[i],
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("capture"),
            color_attachments: &[color(0), color(1)],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.0),
                    store: StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.set_bind_group(2, &list, &[]);
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        let [first, count] = spans[kind as usize][0];
        pass.draw_indexed(first..first + count, 0, 0..64);
    }
    let halve_layout = gpu.layout(&[
        ("from_color", Slot::FloatArray),
        ("from_normal", Slot::FloatArray),
        ("to_color", Slot::StoreArray(CARD)),
        ("to_normal", Slot::StoreArray(CARD)),
    ]);
    let halve = gpu.compute(&gpu.module("cards"), "halve", &[&halve_layout]);
    for level in 1..ATLAS_LEVELS {
        let views = [
            mip_view(&atlas[0], level - 1),
            mip_view(&atlas[1], level - 1),
            mip_view(&atlas[0], level),
            mip_view(&atlas[1], level),
        ];
        let group = gpu.bind(
            &halve_layout,
            &[
                ("from_color", BindingResource::TextureView(&views[0])),
                ("from_normal", BindingResource::TextureView(&views[1])),
                ("to_color", BindingResource::TextureView(&views[2])),
                ("to_normal", BindingResource::TextureView(&views[3])),
            ],
        );
        let groups = (ATLAS >> level).div_ceil(8);
        dispatch(&mut encoder, &halve, 0, &[&group], [groups, groups, CARDS]);
    }
    gpu.queue.submit([encoder.finish()]);
    atlas.map(|a| array_view(&a))
}
