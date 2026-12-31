//! Shows any instant of a planet's life: turns two recorded moments into planet-wide maps on the
//! GPU, every frame while time moves. See `epoch.wgsl` for how, `life.rs` for the moments.

use std::{collections::HashMap, sync::Arc};

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Quat, Vec3};
use terra_world::{
    record::{Cell, Moment, Shell},
    sphere::{GUTTER, Padded},
};
use wgpu::*;

use terra_world::carve::Fields;

use terra_world::life::{EVERY, Life};

use crate::{
    gpu::{Gpu, Layout, Slot, array_view, dispatch},
    living::{From, Job, Living},
};

/// Texels along a cube face edge, the same as the carved world that follows.
pub use terra_world::carve::SIZE;
/// Texels along a face of the noise fixed to the rock.
const HOME: u32 = 2048;
const SLOTS: usize = 256;
const MAX_TURNS: usize = 2 * SLOTS;
const HALF: TextureFormat = TextureFormat::Rgba16Float;
const STRIDE: u32 = (SIZE + 2 * GUTTER) as u32;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq)]
struct Uniform {
    mix: f32,
    n: i32,
    size: i32,
    aim: i32,
    /// Direction of the eye, and the cosine beyond which it sees nothing.
    eye: [f32; 4],
    /// Where in the buffer the cells of both moments lie.
    held: [i32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Turn {
    home: Quat,
    a: Quat,
    b: Quat,
    color: [f32; 4],
}

/// One terrane across both moments.
struct Drift {
    turns: [Quat; 2],
    color: [f32; 4],
}

/// Facts about the instant on screen.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub mean_c: f32,
    pub white: f32,
    pub land: f32,
    /// Share of the continents joined in one piece.
    pub gathered: f32,
    pub shells: Vec<Shell>,
}

/// Moments on the card at a time: two to look at, and the one being worked on.
const HELD: usize = 3;

fn place(index: i64) -> usize {
    index as usize % HELD
}

struct Loaded {
    index: i64,
    moment: Arc<Moment>,
    /// Share of the globe.
    land: f32,
    /// Whether rivers have shaped it.
    worn: bool,
}

/// Two moments, and how each terrane gets from one to the other.
struct Pair {
    uniform: Buffer,
    turns: Buffer,
    names: Buffer,
    outputs: [TextureView; 3],
    moments: [i64; 2],
    group: Option<BindGroup>,
    drifts: Vec<Drift>,
}

impl Pair {
    fn new(gpu: &Gpu, outputs: [TextureView; 3]) -> Self {
        let storage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        Self {
            uniform: gpu.buffer(
                "epoch",
                size_of::<Uniform>() as u64,
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            ),
            turns: gpu.buffer("turns", (MAX_TURNS * size_of::<Turn>()) as u64, storage),
            names: gpu.buffer("terrane names", (2 * SLOTS * 4) as u64, storage),
            outputs,
            moments: [-1; 2],
            group: None,
            drifts: Vec::new(),
        }
    }
}

const SHOWN: usize = 0;
const WORKED: usize = 1;

pub struct Painter {
    paint: ComputePipeline,
    layout: Layout,
    /// The two moments on screen, and the two between which the land is being worked out.
    pairs: [Pair; 2],
    cells: Option<Buffer>,
    home: [TextureView; 2],
    linear: Sampler,
    images: [Texture; 3],
    /// The land the crust would make at the moment being worked on.
    aims: [TextureView; 3],
    /// Height, climate and ground, laid out like the maps of a [`terra_world::carve::Maps`].
    pub textures: [TextureView; 3],
    /// Plates and their edges, ready to lay over a picture.
    pub strata: TextureView,
    living: Living,
    job: Option<(i64, Job)>,
    /// What rivers have taken from the land by each moment held.
    worn: [Texture; HELD],
    /// The moments held; number `k` lies at `k % HELD`.
    loaded: [Option<Loaded>; HELD],
    /// The instant painted last, if that covered the whole globe.
    whole: Option<f64>,
}

/// Maps on their way back from the GPU.
pub struct Readback {
    buffers: [Buffer; 3],
}

fn color_of(id: u32) -> [f32; 4] {
    // Golden-angle hues, so plates that touch rarely look alike.
    let h = (id as f32 * 0.618_034).fract() * 6.0;
    let s = 0.55 + 0.25 * ((id * 7 % 5) as f32 / 4.0);
    let channel = |k: f32| {
        let t = (h + k) % 6.0;
        let v = (t - 3.0).abs() - 1.0;
        1.0 - s + s * v.clamp(0.0, 1.0)
    };
    [channel(0.0), channel(4.0), channel(2.0), id as f32]
}

impl Painter {
    pub fn new(gpu: &Gpu, linear: &Sampler) -> Self {
        let layout = gpu.layout(&[
            ("epoch", Slot::Uniform),
            ("cells", Slot::Read),
            ("turns", Slot::Read),
            ("names", Slot::Read),
            ("home_shape", Slot::FloatArray),
            ("home_ground", Slot::FloatArray),
            ("linear", Slot::Sampler),
            ("height_out", Slot::StoreArray(TextureFormat::R32Float)),
            ("climate_out", Slot::StoreArray(HALF)),
            ("ground_out", Slot::StoreArray(HALF)),
            ("strata_out", Slot::StoreArray(TextureFormat::Rgba8Unorm)),
            ("worn_a", Slot::FloatArray),
            ("worn_b", Slot::FloatArray),
            ("carried", Slot::Write),
        ]);
        let map = |label, size, format| {
            gpu.texture(
                label,
                [size, size, 6],
                format,
                TextureUsages::STORAGE_BINDING
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
            )
        };
        let images = [
            map("globe height", STRIDE, TextureFormat::R32Float),
            map("globe climate", STRIDE, HALF),
            map("globe ground", STRIDE, HALF),
        ];
        let aims = [
            map("crust height", STRIDE, TextureFormat::R32Float),
            map("crust climate", STRIDE, HALF),
            map("crust ground", STRIDE, HALF),
        ]
        .map(|t| array_view(&t));
        let textures = images.each_ref().map(array_view);
        let strata = map("globe strata", STRIDE, TextureFormat::Rgba8Unorm);
        let worn = [(); HELD].map(|()| map("worn land", STRIDE, TextureFormat::Rg32Float));
        let home = [
            map("rock shape", HOME + 4, HALF),
            map("rock ground", HOME + 4, HALF),
        ];
        let home = home.map(|t| array_view(&t));
        paint_home(gpu, &home);
        Self {
            pairs: [textures.clone(), aims.clone()].map(|t| Pair::new(gpu, t)),
            aims,
            job: None,
            paint: gpu.compute(&gpu.module("epoch"), "paint", &[&layout]),
            layout,
            cells: None,
            home,
            linear: linear.clone(),
            textures,
            living: Living::new(gpu, SIZE),
            worn,
            images,
            strata: array_view(&strata),
            loaded: [const { None }; HELD],
            whole: None,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu) {
        self.paint = gpu.compute(&gpu.module("epoch"), "paint", &[&self.layout]);
        self.living.reload(gpu);
        self.whole = None;
    }

    /// Forget the planet shown so far.
    pub fn rewind(&mut self) {
        self.loaded = [const { None }; HELD];
        self.job = None;
        self.whole = None;
    }

    /// Paint the maps for `now`. With an eye, only what it can see from `altitude` metres.
    pub fn show(
        &mut self,
        gpu: &Gpu,
        life: &Life,
        now: f64,
        eye: Option<(DVec3, f64)>,
    ) -> Option<Facts> {
        life.begun()?;
        let last = (life.latest() / EVERY) as i64;
        let at = (now / EVERY).clamp(0.0, last as f64);
        let first = (at as i64).min((last - 1).max(0));
        let blend = (at - first as f64) as f32;
        // With a single moment on record both ends show it.
        let moments = [first, (first + 1).min(last)];
        let mut changed = self.pairs[SHOWN].moments != moments;
        for index in moments {
            changed |= self.have(gpu, life, index)?;
        }
        if changed {
            self.follow(gpu, SHOWN, moments);
        }
        // The land of the moment after these is worked out a little in every frame, ahead of the clock.
        self.prepare(gpu, life, moments[1] + 1, blend);
        if self.whole != Some(now) || changed {
            self.paint(gpu, SHOWN, blend, eye, 0);
            self.whole = eye.is_none().then_some(now);
        }
        let [(ma, la), (mb, lb)] = moments.map(|k| {
            let loaded = self.loaded[place(k)].as_ref().expect("loaded above");
            (&loaded.moment, &loaded.land)
        });
        let mixed = |x: f32, y: f32| x + (y - x) * blend;
        Some(Facts {
            mean_c: mixed(ma.mean_c, mb.mean_c),
            white: mixed(ma.white, mb.white),
            land: mixed(*la, *lb),
            gathered: mixed(ma.gathered, mb.gathered),
            shells: if blend < 0.5 { ma } else { mb }.shells.clone(),
        })
    }

    /// Make sure that a moment is on the card with its rivers, at once. Whether anything was done for
    /// it; nothing if the planet has not lived it, or has forgotten it.
    fn have(&mut self, gpu: &Gpu, life: &Life, index: i64) -> Option<bool> {
        let slot = place(index);
        if !self.loaded[slot].as_ref().is_some_and(|l| l.index == index) {
            self.load(gpu, index, life.moment(index)?);
        }
        if self.loaded[slot].as_ref().is_some_and(|l| l.worn) {
            return Some(false);
        }
        if self.job.as_ref().is_none_or(|j| j.0 != index) {
            self.wear(gpu, index);
        }
        self.work(gpu, usize::MAX);
        Some(true)
    }

    /// Work on the land of a moment that is not yet seen, so that it is done when the clock, `share` of
    /// the way to the one before it, gets there.
    fn prepare(&mut self, gpu: &Gpu, life: &Life, index: i64, share: f32) {
        let held = self.loaded[place(index)].as_ref();
        if held.is_some_and(|l| l.index == index && l.worn) {
            return;
        }
        if self.job.as_ref().is_none_or(|j| j.0 != index) {
            let Some(moment) = life.moment(index) else {
                return;
            };
            self.load(gpu, index, moment);
            self.wear(gpu, index);
            return;
        }
        let [done, all] = self.job.as_ref().expect("under way").1.progress();
        let due = ((share * 1.15 + 0.05).min(1.0) * all as f32) as usize;
        self.work(gpu, due.saturating_sub(done).max(1));
    }

    fn work(&mut self, gpu: &Gpu, slices: usize) {
        let Some((index, job)) = &mut self.job else {
            return;
        };
        self.living.work(gpu, job, slices);
        let [done, all] = job.progress();
        if done == all {
            if let Some(loaded) = &mut self.loaded[place(*index)] {
                loaded.worn = true;
            }
            self.job = None;
        }
    }

    /// Put one moment's cells into its place of the buffer, with two rings from the next faces.
    fn load(&mut self, gpu: &Gpu, index: i64, moment: Arc<Moment>) {
        let padded = Padded(moment.n);
        let bytes = (padded.count() * size_of::<Cell>()) as u64;
        let cells = self.cells.get_or_insert_with(|| {
            gpu.buffer(
                "recorded cells",
                HELD as u64 * bytes,
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            )
        });
        gpu.queue.write_buffer(
            cells,
            place(index) as u64 * bytes,
            bytemuck::cast_slice(&padded.gather(&moment.cells)),
        );
        let land = moment.cells.iter().filter(|c| c.height > 32_768).count() as f32
            / moment.cells.len() as f32;
        self.loaded[place(index)] = Some(Loaded {
            index,
            moment,
            land,
            worn: false,
        });
        // Whatever was under way is no longer wanted.
        self.job = None;
    }

    /// Bind a pair to the places its moments lie in.
    fn bind(&mut self, gpu: &Gpu, which: usize, moments: [i64; 2]) {
        let view = BindingResource::TextureView;
        let worn = moments.map(|k| array_view(&self.worn[place(k)]));
        let pair = &self.pairs[which];
        let cells = self.cells.as_ref().expect("a moment was loaded");
        let group = gpu.bind(
            &self.layout,
            &[
                ("epoch", pair.uniform.as_entire_binding()),
                ("cells", cells.as_entire_binding()),
                ("turns", pair.turns.as_entire_binding()),
                ("names", pair.names.as_entire_binding()),
                ("home_shape", view(&self.home[0])),
                ("home_ground", view(&self.home[1])),
                ("linear", BindingResource::Sampler(&self.linear)),
                ("height_out", view(&pair.outputs[0])),
                ("climate_out", view(&pair.outputs[1])),
                ("ground_out", view(&pair.outputs[2])),
                ("strata_out", view(&self.strata)),
                ("worn_a", view(&worn[0])),
                ("worn_b", view(&worn[1])),
                ("carried", self.living.carried.as_entire_binding()),
            ],
        );
        self.pairs[which].group = Some(group);
        self.pairs[which].moments = moments;
    }

    /// Match the terranes of both moments and find where each one was at either.
    fn follow(&mut self, gpu: &Gpu, which: usize, pair: [i64; 2]) {
        self.bind(gpu, which, pair);
        let moments = pair.map(|k| {
            let loaded = self.loaded[place(k)].as_ref();
            loaded.filter(|l| l.index == k).map(|l| &*l.moment)
        });
        let mut drifts: Vec<Drift> = Vec::new();
        let mut index: HashMap<u32, usize> = HashMap::new();
        let mut names = vec![0_u32; 2 * SLOTS];
        for (half, moment) in moments.iter().enumerate() {
            let Some(moment) = moment else { continue };
            // Any cell tells which plate its terrane rides on.
            let mut plate = vec![0; moment.turns.len()];
            for cell in &moment.cells {
                plate[usize::from(cell.terrane)] = usize::from(cell.plate);
            }
            let other = moments[1 - half];
            for (slot, (turn, name)) in moment.turns.iter().zip(&moment.names).enumerate() {
                let shell = moment.shells[plate[slot]];
                let k = *index.entry(name[0]).or_insert_with(|| {
                    // Unknown at the other moment: broken off its parent since, or about to join
                    // a neighbour. Then it keeps moving the way its plate does.
                    let there = other.and_then(|m| {
                        let find = |n: u32| m.names.iter().position(|x| x[0] == n);
                        find(name[0])
                            .or_else(|| find(name[1]))
                            .map(|j| m.turns[j])
                            .or_else(|| {
                                let dt = m.now - moment.now;
                                Some(Quat::from_scaled_axis(shell.omega * dt) * *turn)
                            })
                    });
                    let there = there.unwrap_or(*turn);
                    drifts.push(Drift {
                        turns: if half == 0 {
                            [*turn, there]
                        } else {
                            [there, *turn]
                        },
                        color: color_of(shell.id),
                    });
                    drifts.len() - 1
                });
                names[half * SLOTS + slot] = k as u32;
            }
        }
        drifts.truncate(MAX_TURNS);
        let pair = &mut self.pairs[which];
        pair.drifts = drifts;
        gpu.queue
            .write_buffer(&pair.names, 0, bytemuck::cast_slice(&names));
    }

    /// Set rivers to work on the land of a moment that has just been loaded.
    fn wear(&mut self, gpu: &Gpu, index: i64) {
        let known = |k: i64| {
            let held = self.loaded[place(k)].as_ref();
            held.is_some_and(|l| l.index == k && l.worn)
        };
        // Carried over from the moment before; or, where that is not known, from nothing.
        let before = index > 0 && known(index - 1);
        let (moments, from, aim) = if before {
            ([index - 1, index], From::Before, 1)
        } else {
            ([index, index], From::Crust, 2)
        };
        self.follow(gpu, WORKED, moments);
        // The maps of that very moment, as the crust would have them.
        self.paint(gpu, WORKED, 1.0, None, aim);
        let out = &self.worn[place(index)];
        self.job = Some((index, self.living.start(gpu, &self.aims, from, out)));
    }

    fn paint(&self, gpu: &Gpu, which: usize, share: f32, eye: Option<(DVec3, f64)>, aim: i32) {
        let pair = &self.pairs[which];
        let (Some(group), Some(loaded)) = (&pair.group, self.loaded.iter().flatten().next()) else {
            return;
        };
        let turns: Vec<Turn> = pair
            .drifts
            .iter()
            .map(|d| Turn {
                home: d.turns[0].slerp(d.turns[1], share).conjugate(),
                a: d.turns[0],
                b: d.turns[1],
                color: d.color,
            })
            .collect();
        gpu.queue
            .write_buffer(&pair.turns, 0, bytemuck::cast_slice(&turns));
        let radius = terra_world::PLANET_RADIUS_M;
        let eye = eye.map_or([0.0, 0.0, 0.0, -2.0], |(at, altitude)| {
            // A little beyond the horizon, so mountains there are painted too.
            let edge = (radius / (radius + altitude)).acos() + 0.12;
            at.normalize()
                .as_vec3()
                .extend(edge.cos() as f32)
                .to_array()
        });
        let uniform = Uniform {
            mix: share,
            n: loaded.moment.n as i32,
            size: SIZE as i32,
            aim,
            eye,
            held: [
                place(pair.moments[0]) as i32,
                place(pair.moments[1]) as i32,
                0,
                0,
            ],
        };
        gpu.queue
            .write_buffer(&pair.uniform, 0, bytemuck::bytes_of(&uniform));
        gpu.submit(|encoder| {
            let groups = [STRIDE.div_ceil(8), STRIDE.div_ceil(8), 6];
            dispatch(encoder, &self.paint, 0, &[group], groups);
        });
    }

    /// Ask for the maps on screen, to carve rivers into them elsewhere.
    pub fn read_back(&self, gpu: &Gpu) -> Readback {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let buffers = [(0, 4), (1, 8), (2, 8)].map(|(k, texel): (usize, u32)| {
            let row = (STRIDE * texel).next_multiple_of(256);
            let buffer = gpu.buffer(
                "globe readback",
                u64::from(row * STRIDE) * 6,
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            );
            encoder.copy_texture_to_buffer(
                self.images[k].as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(STRIDE),
                    },
                },
                self.images[k].size(),
            );
            buffer
        });
        gpu.queue.submit([encoder.finish()]);
        Readback { buffers }
    }
}

impl Readback {
    /// Wait for the maps. Blocks; not for the thread that draws.
    pub fn read(self, gpu: &Gpu) -> Fields {
        for buffer in &self.buffers {
            buffer.map_async(MapMode::Read, .., |r| r.expect("map globe readback"));
        }
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for the GPU");
        let interior = |k: usize, texel: usize| -> Vec<u8> {
            let row = (STRIDE as usize * texel).next_multiple_of(256);
            let data = self.buffers[k].get_mapped_range(..).expect("mapped range");
            let mut out = Vec::with_capacity(6 * SIZE * SIZE * texel);
            for face in 0..6 {
                for y in 0..SIZE {
                    let start = (face * STRIDE as usize + y + GUTTER) * row + GUTTER * texel;
                    out.extend_from_slice(&data[start..start + SIZE * texel]);
                }
            }
            out
        };
        let halves = |k: usize| -> Vec<[f32; 4]> {
            let raw: Vec<[half::f16; 4]> = bytemuck::pod_collect_to_vec(&interior(k, 8));
            raw.iter().map(|v| v.map(half::f16::to_f32)).collect()
        };
        Fields {
            size: SIZE,
            height: bytemuck::pod_collect_to_vec(&interior(0, 4)),
            climate: bytemuck::cast_vec(halves(1)),
            ground: bytemuck::cast_vec(halves(2)),
        }
    }
}

fn paint_home(gpu: &Gpu, out: &[TextureView; 2]) {
    let layout = gpu.layout(&[
        ("shape_out", Slot::StoreArray(HALF)),
        ("ground_out", Slot::StoreArray(HALF)),
    ]);
    let group = gpu.bind(
        &layout,
        &[
            ("shape_out", BindingResource::TextureView(&out[0])),
            ("ground_out", BindingResource::TextureView(&out[1])),
        ],
    );
    let pipeline = gpu.compute(&gpu.module("home"), "paint", &[&layout]);
    gpu.submit(|encoder| {
        let groups = (HOME + 4).div_ceil(8);
        dispatch(encoder, &pipeline, 0, &[&group], [groups, groups, 6]);
    });
}

/// Where a plate heads, as an arrow on the unit sphere, and its speed in cm a year.
pub fn arrow(shell: &Shell) -> (Vec3, Vec3, f32) {
    let speed = shell.omega.cross(shell.center);
    // A radian per million years is 637.1 cm a year.
    let cm = speed.length() * 637.1;
    let tip = (shell.center + speed.normalize_or_zero() * (0.03 + 0.012 * cm)).normalize();
    (shell.center, tip, cm)
}

/// The land of the last moment painted, for judging it: what was worn, and log2 of the water that
/// gathers in each cell. Without gutter.
pub fn worn_of(gpu: &Gpu, painter: &Painter, index: i64) -> Vec<[f32; 2]> {
    let row = (STRIDE * 8).next_multiple_of(256);
    let buffer = gpu.buffer(
        "worn readback",
        u64::from(row * STRIDE) * 6,
        BufferUsages::MAP_READ | BufferUsages::COPY_DST,
    );
    gpu.submit(|encoder| {
        encoder.copy_texture_to_buffer(
            painter.worn[place(index)].as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(STRIDE),
                },
            },
            painter.worn[place(index)].size(),
        );
    });
    let raw = crate::read_buffer(gpu, &buffer);
    let (stride, row) = (STRIDE as usize, row as usize / 4);
    let mut out = Vec::with_capacity(6 * SIZE * SIZE);
    for face in 0..6 {
        for y in 0..SIZE {
            let start = (face * stride + y + GUTTER) * row + GUTTER * 2;
            out.extend(
                bytemuck::cast_slice::<f32, [f32; 2]>(&raw[start..start + 2 * SIZE])
                    .iter()
                    .copied(),
            );
        }
    }
    out
}
