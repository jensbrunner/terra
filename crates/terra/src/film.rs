//! Shows any instant of a planet's life: turns two recorded moments into planet-wide maps on the
//! GPU, every frame while time moves. See `epoch.wgsl` for how, `chronicle.rs` for the moments.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Quat, Vec3};
use terra_core::{
    cube,
    planet::{molten, oceans},
    record::{Cell, Moment, Shell},
};
use wgpu::*;

use crate::{
    bake::GUTTER,
    chronicle::Chronicle,
    gpu::{Gpu, Slot},
};

/// Texels along a cube face edge, the same as the carved world that follows.
pub const SIZE: usize = 1024;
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
    now: f32,
    molten: f32,
    wet: f32,
    steam: f32,
    spare: f32,
    /// Direction of the eye, and the cosine beyond which it sees nothing.
    eye: [f32; 4],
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
    pub now: f32,
    pub carbon_ppm: f32,
    pub mean_c: f32,
    pub white: f32,
    pub land: f32,
    pub shells: Vec<Shell>,
}

pub struct Film {
    paint: ComputePipeline,
    layout: BindGroupLayout,
    group: Option<BindGroup>,
    uniform: Buffer,
    cells: Option<Buffer>,
    turns: Buffer,
    names: Buffer,
    home: [TextureView; 2],
    linear: Sampler,
    textures: [Texture; 3],
    /// Height, climate and ground, laid out like the maps of a [`crate::bake::Bake`].
    pub maps: [TextureView; 3],
    /// Plates and their edges, ready to lay over a picture.
    pub strata: TextureView,
    /// Which moment sits in each half of the cell buffer. Even ones go first.
    loaded: [Option<(usize, Moment, f32)>; 2],
    drifts: Vec<Drift>,
    /// The instant painted last, if that covered the whole globe.
    whole: Option<f32>,
}

/// Maps on their way back from the GPU.
pub struct Exposure {
    buffers: [Buffer; 3],
}

/// Interior texels of the target land, before rivers cut it.
pub struct Fields {
    pub size: usize,
    pub height: Vec<f32>,
    pub climate: Vec<[f32; 4]>,
    pub ground: Vec<[f32; 4]>,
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

impl Film {
    pub fn new(gpu: &Gpu, linear: &Sampler) -> Self {
        let layout = gpu.layout(&[
            Slot::Uniform,
            Slot::Read,
            Slot::Read,
            Slot::Read,
            Slot::FloatArray,
            Slot::FloatArray,
            Slot::Sampler,
            Slot::StoreArray(TextureFormat::R32Float),
            Slot::StoreArray(HALF),
            Slot::StoreArray(HALF),
            Slot::StoreArray(TextureFormat::Rgba8Unorm),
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
        let view = |t: &Texture| {
            t.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let textures = [
            map("film height", STRIDE, TextureFormat::R32Float),
            map("film climate", STRIDE, HALF),
            map("film ground", STRIDE, HALF),
        ];
        let strata = map("film strata", STRIDE, TextureFormat::Rgba8Unorm);
        let home = [
            map("rock shape", HOME + 4, HALF),
            map("rock ground", HOME + 4, HALF),
        ];
        let home = [view(&home[0]), view(&home[1])];
        paint_home(gpu, &home);
        let storage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        Self {
            paint: gpu.compute(&gpu.module("epoch"), "paint", &[&layout]),
            layout,
            group: None,
            uniform: gpu.buffer(
                "epoch",
                size_of::<Uniform>() as u64,
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            ),
            cells: None,
            turns: gpu.buffer("turns", (MAX_TURNS * size_of::<Turn>()) as u64, storage),
            names: gpu.buffer("terrane names", (2 * SLOTS * 4) as u64, storage),
            home,
            linear: linear.clone(),
            maps: [view(&textures[0]), view(&textures[1]), view(&textures[2])],
            textures,
            strata: view(&strata),
            loaded: [None, None],
            drifts: Vec::new(),
            whole: None,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu) {
        self.paint = gpu.compute(&gpu.module("epoch"), "paint", &[&self.layout]);
        self.whole = None;
    }

    /// Forget the planet shown so far.
    pub fn rewind(&mut self) {
        self.loaded = [None, None];
        self.whole = None;
    }

    /// Paint the maps for `now`. With an eye, only what it can see from `altitude` metres.
    pub fn show(
        &mut self,
        gpu: &Gpu,
        chronicle: &Chronicle,
        now: f32,
        eye: Option<(DVec3, f64)>,
    ) -> Option<Facts> {
        let last = chronicle.len().checked_sub(1)?;
        let place = (now / crate::chronicle::EVERY).clamp(0.0, last as f32);
        let first = (place as usize).min(last.saturating_sub(1));
        let blend = place - first as f32;
        let mut changed = false;
        for index in [first, (first + 1).min(last)] {
            let half = index % 2;
            if self.loaded[half].as_ref().is_some_and(|l| l.0 == index) {
                continue;
            }
            let moment = chronicle.moment(index)?;
            self.load(gpu, half, &moment);
            let land = moment.cells.iter().filter(|c| c.height > 32_768).count() as f32
                / moment.cells.len() as f32;
            self.loaded[half] = Some((index, moment, land));
            changed = true;
        }
        // With a single moment on record both halves show it.
        let (a, b) = (first % 2, (first + 1).min(last) % 2);
        if changed {
            self.follow(gpu);
        }
        // How far between the halves of the buffer, whichever of them is the earlier moment.
        let share = if a == b {
            a as f32
        } else if a == 0 {
            blend
        } else {
            1.0 - blend
        };
        if self.whole != Some(now) || changed {
            self.paint(gpu, now, share, eye);
            self.whole = eye.is_none().then_some(now);
        }
        let (_, ma, la) = self.loaded[a].as_ref()?;
        let (_, mb, lb) = self.loaded[b].as_ref()?;
        let mixed = |x: f32, y: f32| x + (y - x) * blend;
        Some(Facts {
            now: mixed(ma.now, mb.now),
            carbon_ppm: mixed(ma.carbon_ppm, mb.carbon_ppm),
            mean_c: mixed(ma.mean_c, mb.mean_c),
            white: mixed(ma.white, mb.white),
            land: mixed(*la, *lb),
            shells: if blend < 0.5 { ma } else { mb }.shells.clone(),
        })
    }

    /// Put one moment's cells into its half of the buffer, with two rings from the next faces.
    fn load(&mut self, gpu: &Gpu, half: usize, moment: &Moment) {
        let n = moment.n;
        let stride = n + 2 * GUTTER;
        let bytes = (6 * stride * stride * size_of::<Cell>()) as u64;
        let cells = self.cells.get_or_insert_with(|| {
            gpu.buffer(
                "recorded cells",
                2 * bytes,
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            )
        });
        let at = |face: usize, x: usize, y: usize| {
            let inside = |v: usize| (GUTTER..GUTTER + n).contains(&v);
            if inside(x) && inside(y) {
                return (face * n + y - GUTTER) * n + x - GUTTER;
            }
            let uv = |v: usize| (v as f64 - GUTTER as f64 + 0.5) / n as f64 * 2.0 - 1.0;
            let d = cube::direction(face, DVec2::new(uv(x), uv(y)));
            let (face, uv) = cube::locate(d);
            let cell = |v: f64| (((v * 0.5 + 0.5) * n as f64) as usize).min(n - 1);
            (face * n + cell(uv.y)) * n + cell(uv.x)
        };
        let mut padded = Vec::with_capacity(6 * stride * stride);
        for face in 0..6 {
            for y in 0..stride {
                for x in 0..stride {
                    padded.push(moment.cells[at(face, x, y)]);
                }
            }
        }
        gpu.queue
            .write_buffer(cells, half as u64 * bytes, bytemuck::cast_slice(&padded));
        if self.group.is_none() {
            let view = BindingResource::TextureView;
            self.group = Some(gpu.bind(
                &self.layout,
                &[
                    self.uniform.as_entire_binding(),
                    cells.as_entire_binding(),
                    self.turns.as_entire_binding(),
                    self.names.as_entire_binding(),
                    view(&self.home[0]),
                    view(&self.home[1]),
                    BindingResource::Sampler(&self.linear),
                    view(&self.maps[0]),
                    view(&self.maps[1]),
                    view(&self.maps[2]),
                    view(&self.strata),
                ],
            ));
        }
    }

    /// Match the terranes of both moments and find where each one was at either.
    fn follow(&mut self, gpu: &Gpu) {
        let moments = [&self.loaded[0], &self.loaded[1]].map(|l| l.as_ref().map(|l| &l.1));
        let mut index: HashMap<u32, usize> = HashMap::new();
        let mut names = vec![0_u32; 2 * SLOTS];
        self.drifts.clear();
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
                    self.drifts.push(Drift {
                        turns: if half == 0 {
                            [*turn, there]
                        } else {
                            [there, *turn]
                        },
                        color: color_of(shell.id),
                    });
                    self.drifts.len() - 1
                });
                names[half * SLOTS + slot] = k as u32;
            }
        }
        self.drifts.truncate(MAX_TURNS);
        gpu.queue
            .write_buffer(&self.names, 0, bytemuck::cast_slice(&names));
    }

    fn paint(&self, gpu: &Gpu, now: f32, share: f32, eye: Option<(DVec3, f64)>) {
        let (Some(group), Some(loaded)) = (&self.group, self.loaded.iter().flatten().next()) else {
            return;
        };
        let turns: Vec<Turn> = self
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
            .write_buffer(&self.turns, 0, bytemuck::cast_slice(&turns));
        let radius = terra_core::PLANET_RADIUS_M;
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
            n: loaded.1.n as i32,
            size: SIZE as i32,
            now,
            molten: molten(now),
            wet: oceans(now),
            steam: (1.0 - molten(now)) * (1.0 - oceans(now)),
            spare: 0.0,
            eye,
        };
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.paint);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(STRIDE.div_ceil(8), STRIDE.div_ceil(8), 6);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// Ask for the maps on screen, to carve rivers into them elsewhere.
    pub fn expose(&self, gpu: &Gpu) -> Exposure {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let buffers = [(0, 4), (1, 8), (2, 8)].map(|(k, texel): (usize, u32)| {
            let row = (STRIDE * texel).next_multiple_of(256);
            let buffer = gpu.buffer(
                "film readback",
                u64::from(row * STRIDE) * 6,
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            );
            encoder.copy_texture_to_buffer(
                self.textures[k].as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(STRIDE),
                    },
                },
                self.textures[k].size(),
            );
            buffer
        });
        gpu.queue.submit([encoder.finish()]);
        Exposure { buffers }
    }
}

impl Exposure {
    /// Wait for the maps. Blocks; not for the thread that draws.
    pub fn develop(self, gpu: &Gpu) -> Fields {
        for buffer in &self.buffers {
            buffer.map_async(MapMode::Read, .., |r| r.expect("map film readback"));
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
            climate: halves(1),
            ground: halves(2),
        }
    }
}

fn paint_home(gpu: &Gpu, out: &[TextureView; 2]) {
    let layout = gpu.layout(&[Slot::StoreArray(HALF), Slot::StoreArray(HALF)]);
    let group = gpu.bind(
        &layout,
        &[
            BindingResource::TextureView(&out[0]),
            BindingResource::TextureView(&out[1]),
        ],
    );
    let pipeline = gpu.compute(&gpu.module("home"), "paint", &[&layout]);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        let groups = (HOME + 4).div_ceil(8);
        pass.dispatch_workgroups(groups, groups, 6);
    }
    gpu.queue.submit([encoder.finish()]);
}

/// Where a plate heads, as an arrow on the unit sphere, and its speed in cm a year.
pub fn arrow(shell: &Shell) -> (Vec3, Vec3, f32) {
    let speed = shell.omega.cross(shell.center);
    // A radian per million years is 637.1 cm a year.
    let cm = speed.length() * 637.1;
    let tip = (shell.center + speed.normalize_or_zero() * (0.03 + 0.012 * cm)).normalize();
    (shell.center, tip, cm)
}
