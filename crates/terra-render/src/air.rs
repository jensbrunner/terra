//! The planet's air: a small simulation on the graphics card that the clouds follow.
//!
//! Two layers of wind (`air.wgsl`) carry moisture (`moist.wgsl`), and every [`BEAT`] of the planet's time
//! the sky is painted from them (`weather.wgsl`). What is seen lies between two paintings while the
//! next one is made, a little each frame. It takes from the land and its climate and gives nothing back.

use bytemuck::{Pod, Zeroable};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use glam::{DVec3, Vec3};
use half::f16;
use terra_world::{
    cube,
    sphere::{GUTTER, Padded},
};
use wgpu::*;

use crate::gpu::{Gpu, Layout, Slot, array_view, on_read};

/// Cells of the wind along a face.
pub const CELLS: usize = 128;
/// The same for the moisture and for the painted sky.
const MOIST: u32 = 1024;
const SKY: u32 = 2048;
const SKY_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
const HELD: TextureFormat = TextureFormat::Rgba16Float;
/// Seconds of a step of the wind, and steps between two paintings.
const STEP: f64 = 120.0;
const STEPS: usize = 10;
/// Seconds between two paintings.
pub const BEAT: f64 = STEP * STEPS as f64;
/// Moisture moves this often in between.
const CARRIES: usize = 2;
/// Rows of the sky painted at once.
const ROWS: u32 = 256;
/// Beats the air has lived before anyone sees it: first the wind alone, then with moisture.
const ALONE: usize = 72 * 9;
const MOVED: usize = 72 * 3;
/// Bytes from one row of the winds to the next where they are read.
const ROW: u32 = ((CELLS + 2 * GUTTER) as u32 * 8).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
/// Seconds after which the ground gives other amounts of water.
const DAY: f64 = 64_800.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Stage {
    from: u32,
    to: u32,
    dt: f32,
    salt: u32,
}

/// Mirror of the struct in `moist.wgsl` and `weather.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Job {
    face: u32,
    row: u32,
    dt: f32,
    time: f32,
    day: i32,
    part: f32,
    spare: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
enum Work {
    /// Move the wind by a step.
    Flow,
    /// Write it down for the others.
    Tell,
    Carry(u32),
    /// The moisture has moved on all faces.
    Turn,
    Paint(u32, u32),
}

impl Work {
    /// Whether it matters for what comes after, and not only for the eye.
    fn moves(&self) -> bool {
        !matches!(self, Self::Paint(..))
    }
}

struct Pipelines {
    survey: ComputePipeline,
    start: ComputePipeline,
    flow: ComputePipeline,
    mend: ComputePipeline,
    tell: ComputePipeline,
    carry: ComputePipeline,
    paint: ComputePipeline,
}

struct Layouts {
    flow: Layout,
    survey: Layout,
    tell: Layout,
    rain: Layout,
    carry: Layout,
    paint: Layout,
}

/// The ground under the air, as the graphics card has it.
struct Land([TextureView; 3]);

pub struct Air {
    layouts: Layouts,
    pipelines: Pipelines,
    linear: Sampler,
    repeat: Sampler,
    shape: TextureView,
    land: Land,
    stages: [BindGroup; 3],
    /// Nothing, where a shader skips a group.
    none: BindGroup,
    /// The rain of either moisture.
    rains: [BindGroup; 2],
    winds_out: BindGroup,
    winds: TextureView,
    /// The same on this side, as texels with alpha, a few frames late.
    known: Arc<Mutex<Vec<f16>>>,
    copied: Option<Buffer>,
    moisture: [TextureView; 2],
    /// Which of the two holds the latest.
    latest: usize,
    /// Three paintings, layer after layer: two that are seen and one that is made.
    pub sky: TextureView,
    painted: [TextureView; 3],
    /// Paintings finished since the beginning; the last two are seen.
    beats: usize,
    /// How much of the next one is done.
    done: usize,
    /// Seconds since the older of the two that are seen.
    since: f64,
}

/// All that has to be done from one painting to the next.
fn works() -> Vec<Work> {
    let mut works = Vec::new();
    for k in 0..STEPS {
        works.push(Work::Flow);
        if (k + 1) % (STEPS / CARRIES) == 0 {
            works.push(Work::Tell);
            works.extend((0..6).map(Work::Carry));
            works.push(Work::Turn);
        }
    }
    for face in 0..6 {
        works.extend((0..SKY / ROWS).map(|k| Work::Paint(face, k * ROWS)));
    }
    works
}

fn stride(cells: u32) -> u32 {
    cells + 2 * GUTTER as u32
}

impl Air {
    /// Air over this land, a few weeks old. Another `salt` makes other weather. Takes the graphics card
    /// some seconds, in small portions with a `rest` after each.
    pub fn new(
        gpu: &Gpu,
        land: &[TextureView; 3],
        shape: &TextureView,
        salt: u32,
        rest: Duration,
    ) -> Self {
        let mut air = Self::young(gpu, land, shape, salt);
        air.settle(gpu, rest);
        air
    }

    /// Air that has not lived yet, and holds no clouds.
    pub fn young(gpu: &Gpu, land: &[TextureView; 3], shape: &TextureView, salt: u32) -> Self {
        let layouts = Layouts {
            flow: gpu.layout(&[
                ("stage", Slot::Uniform),
                ("air", Slot::Write),
                ("grounds", Slot::Write),
            ]),
            survey: gpu.layout(&[
                ("land_height", Slot::FloatArray),
                ("land_climate", Slot::FloatArray),
                ("linear", Slot::Sampler),
            ]),
            tell: gpu.layout(&[("winds_out", Slot::StoreArray(HELD))]),
            rain: gpu.layout(&[("moisture", Slot::FloatArray), ("smooth_", Slot::Sampler)]),
            carry: gpu.layout(&[
                ("job", Slot::Uniform),
                ("winds", Slot::FloatArray),
                ("land_height", Slot::FloatArray),
                ("land_climate", Slot::FloatArray),
                ("linear", Slot::Sampler),
                ("before", Slot::FloatArray),
                ("after", Slot::StoreArray(HELD)),
            ]),
            paint: gpu.layout(&[
                ("job", Slot::Uniform),
                ("winds", Slot::FloatArray),
                ("land_height", Slot::FloatArray),
                ("land_climate", Slot::FloatArray),
                ("linear", Slot::Sampler),
                ("repeat", Slot::Sampler),
                ("moisture", Slot::FloatArray),
                ("cloud_shape", Slot::Volume),
                ("weather_out", Slot::StoreArray(SKY_FORMAT)),
            ]),
        };
        let linear = crate::scene::sampler(gpu, AddressMode::ClampToEdge, None);
        let repeat = crate::scene::sampler(gpu, AddressMode::Repeat, None);
        let both = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
        let cells = u64::from(stride(CELLS as u32));
        let cells = 6 * cells * cells * 16;
        let air = gpu.buffer(
            "air",
            cells * 6,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let grounds = gpu.buffer("ground under the air", cells, BufferUsages::STORAGE);
        let side = stride(CELLS as u32);
        let usage = both | TextureUsages::COPY_SRC;
        let winds = array_view(&gpu.texture("winds", [side, side, 12], HELD, usage));
        let side = stride(MOIST);
        let moisture = ["moisture a", "moisture b"]
            .map(|label| array_view(&gpu.texture(label, [side, side, 6], HELD, both)));
        let sky = gpu.texture("sky", [SKY, SKY, 18], SKY_FORMAT, both);
        // Three thirds of a step, each from the state before all of them.
        let stages = [(0, 1, 1.0 / 3.0), (1, 2, 0.5), (2, 0, 1.0)].map(|(from, to, share)| {
            let stage = Stage {
                from,
                to,
                dt: (STEP * share) as f32,
                salt,
            };
            let stage = gpu.filled("stage", bytemuck::bytes_of(&stage), BufferUsages::UNIFORM);
            gpu.bind(
                &layouts.flow,
                &[
                    ("stage", stage.as_entire_binding()),
                    ("air", air.as_entire_binding()),
                    ("grounds", grounds.as_entire_binding()),
                ],
            )
        });
        Self {
            pipelines: Pipelines::new(gpu, &layouts),
            none: gpu.bind(&gpu.layout(&[]), &[]),
            rains: std::array::from_fn(|k| {
                gpu.bind(
                    &layouts.rain,
                    &[
                        ("moisture", BindingResource::TextureView(&moisture[k])),
                        ("smooth_", BindingResource::Sampler(&linear)),
                    ],
                )
            }),
            winds_out: gpu.bind(
                &layouts.tell,
                &[("winds_out", BindingResource::TextureView(&winds))],
            ),
            layouts,
            linear,
            repeat,
            shape: shape.clone(),
            land: Land(land.clone()),
            stages,
            winds,
            known: Arc::default(),
            copied: None,
            moisture,
            latest: 0,
            painted: std::array::from_fn(|k| {
                sky.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    base_array_layer: 6 * k as u32,
                    array_layer_count: Some(6),
                    ..Default::default()
                })
            }),
            sky: array_view(&sky),
            beats: 0,
            done: 0,
            since: 0.0,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu) {
        self.pipelines = Pipelines::new(gpu, &self.layouts);
    }

    /// The same air over ground that has changed a little.
    pub fn over(&mut self, gpu: &Gpu, land: &[TextureView; 3]) {
        self.land = Land(land.clone());
        gpu.submit(|encoder| {
            self.survey(gpu, &mut encoder.begin_compute_pass(&Default::default()))
        });
    }

    /// Let it find its own weather.
    fn settle(&mut self, gpu: &Gpu, rest: Duration) {
        let portion = |air: &mut Self, record: &mut dyn FnMut(&mut Self, &mut ComputePass)| {
            let held = gpu.busy();
            gpu.submit(|encoder| {
                record(air, &mut encoder.begin_compute_pass(&Default::default()));
            });
            gpu.device
                .poll(PollType::wait_indefinitely())
                .expect("wait for the air");
            drop(held);
            thread::sleep(rest);
        };
        portion(self, &mut |air, pass| {
            air.survey(gpu, pass);
            pass.set_pipeline(&air.pipelines.start);
            let groups = stride(CELLS as u32).div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 6);
        });
        for _ in 0..ALONE / 4 {
            portion(self, &mut |air, pass| {
                (0..4 * STEPS).for_each(|_| air.work(gpu, pass, Work::Flow));
            });
        }
        // The first moisture is what the ground asks for.
        let works = works();
        let moves: Vec<_> = works.iter().copied().filter(Work::moves).collect();
        for _ in 0..MOVED {
            for some in moves.chunks(moves.len().div_ceil(3)) {
                portion(self, &mut |air, pass| {
                    some.iter().for_each(|w| air.work(gpu, pass, *w))
                });
            }
            self.beats += 1;
        }
        for _ in 0..2 {
            for some in works.chunks(4) {
                portion(self, &mut |air, pass| {
                    some.iter().for_each(|w| air.work(gpu, pass, *w))
                });
            }
            self.beats += 1;
        }
        self.learn(gpu);
    }

    /// Have the winds copied to this side, once this work is done.
    fn note(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder) {
        let texture = self.winds.texture();
        let read = gpu.buffer(
            "winds read",
            u64::from(ROW * texture.height() * texture.depth_or_array_layers()),
            BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        );
        let to = TexelCopyBufferInfo {
            buffer: &read,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW),
                rows_per_image: Some(texture.height()),
            },
        };
        encoder.copy_texture_to_buffer(texture.as_image_copy(), to, texture.size());
        self.copied = Some(read);
    }

    /// Take the copy in, after it was handed to the graphics card.
    fn hear(&mut self) {
        if let Some(read) = self.copied.take() {
            let known = self.known.clone();
            on_read(read, move |winds| {
                *known.lock().expect("the winds") = winds;
            });
        }
    }

    /// The wind that carries clouds over this place, metres a second along the axes of the planet.
    pub fn wind_at(&self, direction: DVec3) -> DVec3 {
        let known = self.known.lock().expect("the winds");
        if known.is_empty() {
            return DVec3::ZERO;
        }
        let (face, uv) = cube::locate(direction);
        let p = (uv * 0.5 + 0.5) * CELLS as f64 - 0.5;
        let (base, part) = (p.floor(), (p - p.floor()).as_vec2());
        let padded = Padded(CELLS);
        let at = |layer: usize, x: isize, y: isize| {
            let row = (face + layer) * padded.stride() + (y + GUTTER as isize) as usize;
            let i = row * ROW as usize / 2 + (x + GUTTER as isize) as usize * 4;
            Vec3::from_slice(&[known[i], known[i + 1], known[i + 2]].map(f16::to_f32))
        };
        let wind = |layer| {
            let (x, y) = (base.x as isize, base.y as isize);
            let low = at(layer, x, y).lerp(at(layer, x + 1, y), part.x);
            let high = at(layer, x, y + 1).lerp(at(layer, x + 1, y + 1), part.x);
            low.lerp(high, part.y)
        };
        // As in `moist.wgsl`.
        wind(0).lerp(wind(6), 0.30).as_dvec3()
    }

    fn survey(&self, gpu: &Gpu, pass: &mut ComputePass) {
        let view = BindingResource::TextureView;
        let group = gpu.bind(
            &self.layouts.survey,
            &[
                ("land_height", view(&self.land.0[0])),
                ("land_climate", view(&self.land.0[1])),
                ("linear", BindingResource::Sampler(&self.linear)),
            ],
        );
        pass.set_pipeline(&self.pipelines.survey);
        pass.set_bind_group(0, &self.stages[0], &[]);
        pass.set_bind_group(1, &group, &[]);
        let groups = stride(CELLS as u32).div_ceil(8);
        pass.dispatch_workgroups(groups, groups, 6);
    }

    /// Let `seconds` pass. Paints ahead no more than it has to.
    pub fn pass(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        timed: Option<ComputePassTimestampWrites>,
        seconds: f64,
    ) {
        self.hear();
        if seconds <= 0.0 {
            return;
        }
        let works = works();
        self.since += seconds;
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("air"),
            timestamp_writes: timed,
        });
        let beats = self.beats;
        loop {
            let due = (self.since / BEAT * works.len() as f64).ceil() as usize;
            while self.done < due.min(works.len()) {
                self.work(gpu, &mut pass, works[self.done]);
                self.done += 1;
            }
            if self.since < BEAT {
                break;
            }
            self.since -= BEAT;
            self.beats += 1;
            self.done = 0;
        }
        drop(pass);
        if self.beats != beats {
            self.note(gpu, encoder);
        }
    }

    /// Let `seconds` pass at once, without a picture.
    pub fn run(&mut self, gpu: &Gpu, seconds: f64) {
        let mut left = seconds;
        // Nobody sees the paintings in between.
        let works: Vec<_> = works().into_iter().filter(Work::moves).collect();
        while self.done == 0 && left > 4.0 * BEAT {
            gpu.submit(|encoder| {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                works.iter().for_each(|w| self.work(gpu, &mut pass, *w));
            });
            self.beats += 1;
            left -= BEAT;
            if self.beats.is_multiple_of(8) {
                gpu.device
                    .poll(PollType::wait_indefinitely())
                    .expect("wait for the air");
            }
        }
        while left > 0.0 {
            let part = left.min(BEAT);
            gpu.submit(|encoder| self.pass(gpu, encoder, None, part));
            gpu.device
                .poll(PollType::wait_indefinitely())
                .expect("wait for the air");
            left -= part;
        }
        self.learn(gpu);
    }

    /// Know the winds of this moment.
    fn learn(&mut self, gpu: &Gpu) {
        gpu.submit(|encoder| self.note(gpu, encoder));
        self.hear();
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for the winds");
    }

    /// The winds, for the clouds that arrange themselves along them.
    pub fn winds(&self) -> &TextureView {
        &self.winds
    }

    /// The two paintings that are seen, and how far one has become the other.
    pub fn seen(&self) -> [f32; 3] {
        let slot = |back: usize| ((self.beats + 3 - back) % 3) as f32;
        [slot(2), slot(1), (self.since / BEAT) as f32]
    }

    fn work(&mut self, gpu: &Gpu, pass: &mut ComputePass, work: Work) {
        let view = BindingResource::TextureView;
        // A few beats past the one before last.
        let time = (self.beats + 1) as f64 * BEAT;
        let mut job = Job {
            face: 0,
            row: 0,
            dt: (BEAT / CARRIES as f64) as f32,
            time: (time % 36_000_000.0) as f32,
            day: (time / DAY) as i32,
            part: (time / DAY).fract() as f32,
            spare: [0.0; 2],
        };
        let uniform =
            |job: &Job| gpu.filled("air job", bytemuck::bytes_of(job), BufferUsages::UNIFORM);
        match work {
            Work::Flow => {
                let side = stride(CELLS as u32);
                pass.set_bind_group(1, &self.none, &[]);
                pass.set_bind_group(2, &self.none, &[]);
                pass.set_bind_group(3, &self.rains[self.latest], &[]);
                for stage in &self.stages {
                    pass.set_bind_group(0, stage, &[]);
                    pass.set_pipeline(&self.pipelines.flow);
                    pass.dispatch_workgroups(CELLS as u32 / 8, CELLS as u32 / 8, 6);
                    pass.set_pipeline(&self.pipelines.mend);
                    pass.dispatch_workgroups(side.div_ceil(64), 4 * GUTTER as u32, 6);
                }
            }
            Work::Tell => {
                pass.set_pipeline(&self.pipelines.tell);
                pass.set_bind_group(0, &self.stages[0], &[]);
                pass.set_bind_group(1, &self.none, &[]);
                pass.set_bind_group(2, &self.winds_out, &[]);
                let groups = stride(CELLS as u32).div_ceil(8);
                pass.dispatch_workgroups(groups, groups, 6);
            }
            Work::Carry(face) => {
                job.face = face;
                if self.beats == 0 {
                    // Nothing to carry yet.
                    job.day = -1;
                }
                let group = gpu.bind(
                    &self.layouts.carry,
                    &[
                        ("job", uniform(&job).as_entire_binding()),
                        ("winds", view(&self.winds)),
                        ("land_height", view(&self.land.0[0])),
                        ("land_climate", view(&self.land.0[1])),
                        ("linear", BindingResource::Sampler(&self.linear)),
                        ("before", view(&self.moisture[self.latest])),
                        ("after", view(&self.moisture[1 - self.latest])),
                    ],
                );
                pass.set_pipeline(&self.pipelines.carry);
                pass.set_bind_group(0, &group, &[]);
                let groups = stride(MOIST).div_ceil(8);
                pass.dispatch_workgroups(groups, groups, 1);
            }
            Work::Turn => self.latest = 1 - self.latest,
            Work::Paint(face, row) => {
                (job.face, job.row) = (face, row);
                let group = gpu.bind(
                    &self.layouts.paint,
                    &[
                        ("job", uniform(&job).as_entire_binding()),
                        ("winds", view(&self.winds)),
                        ("land_height", view(&self.land.0[0])),
                        ("land_climate", view(&self.land.0[1])),
                        ("linear", BindingResource::Sampler(&self.linear)),
                        ("repeat", BindingResource::Sampler(&self.repeat)),
                        ("moisture", view(&self.moisture[self.latest])),
                        ("cloud_shape", view(&self.shape)),
                        ("weather_out", view(&self.painted[self.beats % 3])),
                    ],
                );
                pass.set_pipeline(&self.pipelines.paint);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(SKY / 8, ROWS / 8, 1);
            }
        }
    }

    /// The weather now as a flat map, 1440 × 720 points of three times four numbers; see `chart.wgsl`.
    pub fn chart(&self, gpu: &Gpu) -> Vec<f32> {
        let layout = gpu.layout(&[
            ("winds", Slot::FloatArray),
            ("land_height", Slot::FloatArray),
            ("land_climate", Slot::FloatArray),
            ("linear", Slot::Sampler),
            ("painted", Slot::FloatArray),
            ("chart", Slot::Write),
        ]);
        let [wide, high] = CHART;
        let chart = gpu.buffer(
            "chart",
            u64::from(wide * high) * 48,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let view = BindingResource::TextureView;
        let group = gpu.bind(
            &layout,
            &[
                ("winds", view(&self.winds)),
                ("land_height", view(&self.land.0[0])),
                ("land_climate", view(&self.land.0[1])),
                ("linear", BindingResource::Sampler(&self.linear)),
                ("painted", view(&self.painted[(self.beats + 2) % 3])),
                ("chart", chart.as_entire_binding()),
            ],
        );
        let draw = gpu.compute(&gpu.module("chart"), "draw", &[&layout]);
        let mut read = None;
        gpu.submit(|encoder| {
            crate::gpu::dispatch(encoder, &draw, 0, &[&group], [wide / 8, high / 8, 1]);
            read = Some(gpu.copy_out(encoder, &chart));
        });
        crate::read_buffer(gpu, &read.expect("copied"))
    }
}

/// Points of [`Air::chart`] around the planet and from pole to pole.
pub const CHART: [u32; 2] = [1440, 720];

impl Pipelines {
    fn new(gpu: &Gpu, layouts: &Layouts) -> Self {
        let none = gpu.layout(&[]);
        let air = gpu.module("air");
        Self {
            survey: gpu.compute(&air, "survey", &[&layouts.flow, &layouts.survey]),
            start: gpu.compute(&air, "start", &[&layouts.flow]),
            flow: gpu.compute(&air, "flow", &[&layouts.flow, &none, &none, &layouts.rain]),
            mend: gpu.compute(&air, "mend", &[&layouts.flow]),
            tell: gpu.compute(&air, "tell", &[&layouts.flow, &none, &layouts.tell]),
            carry: gpu.compute(&gpu.module("moist"), "carry", &[&layouts.carry]),
            paint: gpu.compute(&gpu.module("weather"), "weather", &[&layouts.paint]),
        }
    }
}
