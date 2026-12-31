//! The land as rivers shape it, for the whole planet at once, from one moment of its life to the
//! next. `living.wgsl` says how; docs/living.md says why.

use bytemuck::{Pod, Zeroable};
use terra_world::sphere::{Cells, GUTTER};
use wgpu::*;

use crate::gpu::{Gpu, Layout, Slot, array_view};

/// Doublings that reach from the source of the longest river to the sea.
const REACH: usize = 12;
/// How firmly land keeps its shape over a pass of a moment: some 6 million years of memory.
const HOLD: f32 = 6.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    n: u32,
    room: u32,
    hold: f32,
    unit: f32,
}

/// What a step begins with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum From {
    /// Bare crust: the land rivers would make of it, given for ever.
    Crust,
    /// The land of the moment before, moved along with its rock.
    Before,
}

pub struct Living {
    size: u32,
    layout: Layout,
    round: Layout,
    rounds: [BindGroup; 2],
    uniform: Buffer,
    /// What was worn, as `epoch.wgsl` carries it over; then heights.
    pub carried: Buffer,
    tally: Buffer,
    indirect: Buffer,
    buffers: Vec<(&'static str, Buffer)>,
    steps: Vec<(&'static str, ComputePipeline)>,
}

/// Kernels that run over every cell or once; all others run over the list of land.
const WHOLE: [&str; 6] = ["begin", "empty", "list", "count", "shore", "show"];
const KERNELS: [&str; 22] = [
    "begin",
    "empty",
    "list",
    "count",
    "shore",
    "show",
    "route",
    "follow",
    "forget",
    "search_level",
    "search_cell",
    "search_edge",
    "join",
    "joined",
    "rain",
    "keep",
    "pass_on",
    "cut",
    "cut_on",
    "lift",
    "lift_on",
    "finish",
];

impl Living {
    pub fn new(gpu: &Gpu, size: usize) -> Self {
        let layout = gpu.layout(&[
            ("living", Slot::Uniform),
            ("aim", Slot::FloatArray),
            ("climate", Slot::FloatArray),
            ("ground", Slot::FloatArray),
            ("beyond", Slot::Read),
            ("height", Slot::Write),
            ("place", Slot::Write),
            ("cells", Slot::Write),
            ("tally", Slot::Write),
            ("down", Slot::Write),
            ("basin", Slot::Write),
            ("way_out", Slot::Write),
            ("links", Slot::Write),
            ("sums", Slot::Write),
            ("loose", Slot::Write),
            ("silt", Slot::Write),
            ("worn_out", Slot::StoreArray(TextureFormat::Rg32Float)),
        ]);
        let round = gpu.layout(&[("round", Slot::Uniform)]);
        let rounds = [[0_u32, 1, 0, 0], [1, 0, 0, 0]].map(|r| {
            let buffer = gpu.filled("round", bytemuck::cast_slice(&r), BufferUsages::UNIFORM);
            gpu.bind(&round, &[("round", buffer.as_entire_binding())])
        });
        let all = Cells(size).count() as u64;
        // Never yet has more than 40 % of a planet been land.
        let room = all / 2;
        let make = |name, count: u64| {
            gpu.buffer(
                name,
                count * 4,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            )
        };
        let buffers = vec![
            ("beyond", beyond(gpu, size)),
            ("place", make("place", all)),
            ("cells", make("cells", room)),
            ("down", make("down", room)),
            ("basin", make("basin", room)),
            ("way_out", make("way out", 3 * room)),
            ("links", make("links", 8 * room)),
            ("sums", make("sums", 4 * room)),
            ("loose", make("loose", all)),
            ("silt", make("silt", all)),
        ];
        Self {
            size: size as u32,
            uniform: gpu.buffer(
                "living",
                size_of::<Uniform>() as u64,
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            ),
            carried: make("carried", all),
            tally: make("tally", 4),
            indirect: gpu.buffer("tally", 16, BufferUsages::INDIRECT | BufferUsages::COPY_DST),
            buffers,
            steps: pipelines(gpu, &layout, &round),
            layout,
            round,
            rounds,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu) {
        self.steps = pipelines(gpu, &self.layout, &self.round);
    }

    /// Start on the land of a moment. `maps` hold what the crust would make, its climate and its
    /// ground; `carried` what was worn before. The answer goes to `out`.
    pub fn start(&self, gpu: &Gpu, maps: &[TextureView; 3], from: From, out: &Texture) -> Job {
        let out = array_view(out);
        let mut resources = vec![
            ("living", self.uniform.as_entire_binding()),
            ("aim", BindingResource::TextureView(&maps[0])),
            ("climate", BindingResource::TextureView(&maps[1])),
            ("ground", BindingResource::TextureView(&maps[2])),
            ("height", self.carried.as_entire_binding()),
            ("tally", self.tally.as_entire_binding()),
            ("worn_out", BindingResource::TextureView(&out)),
        ];
        for (name, buffer) in &self.buffers {
            resources.push((name, buffer.as_entire_binding()));
        }
        let [passes, joins] = match from {
            From::Crust => [24, 7],
            From::Before => [4, 3],
        };
        let uniform = Uniform {
            n: self.size,
            room: (Cells(self.size as usize).count() / 2) as u32,
            hold: if from == From::Crust { 0.0 } else { HOLD },
            unit: if from == From::Crust { 0.25 } else { 8.0 },
        };
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let mut slices = Vec::new();
        for pass in 0..passes {
            slices.extend(pass_of(joins, pass == 0, pass + 1 == passes));
        }
        Job {
            group: gpu.bind(&self.layout, &resources),
            slices,
            done: 0,
        }
    }

    /// Do the next slices of a job.
    pub fn work(&self, gpu: &Gpu, job: &mut Job, slices: usize) {
        let end = (job.done + slices).min(job.slices.len());
        for slice in &job.slices[job.done..end] {
            gpu.submit(|encoder| {
                for (name, round) in slice {
                    if *name == LISTED {
                        encoder.copy_buffer_to_buffer(&self.tally, 4, &self.indirect, 0, 12);
                    } else {
                        self.run(encoder, &job.group, name, *round);
                    }
                }
            });
        }
        job.done = end;
    }

    fn run(&self, encoder: &mut CommandEncoder, group: &BindGroup, name: &str, round: usize) {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, group, &[]);
        pass.set_bind_group(1, &self.rounds[round], &[]);
        let step = self.steps.iter().find(|s| s.0 == name);
        pass.set_pipeline(&step.expect("a kernel of living.wgsl").1);
        let across = |cells: u32| [cells.div_ceil(8), cells.div_ceil(8), 6];
        let [x, y, z] = match name {
            "empty" | "count" => [1; 3],
            "show" => across(self.size + 2 * GUTTER as u32),
            _ => across(self.size),
        };
        if WHOLE.contains(&name) {
            pass.dispatch_workgroups(x, y, z);
        } else {
            pass.dispatch_workgroups_indirect(&self.indirect, 0);
        }
    }
}

/// Kernels in the order they run, each with its round of doubling.
type Slice = Vec<(&'static str, usize)>;

/// Stands between kernels where the length of the list is made known to those that run over it.
const LISTED: &str = "listed";

/// The land of one moment, under way.
pub struct Job {
    group: BindGroup,
    slices: Vec<Slice>,
    done: usize,
}

impl Job {
    /// Slices done, and slices in all.
    pub fn progress(&self) -> [usize; 2] {
        [self.done, self.slices.len()]
    }
}

/// One pass over the land, in slices of about the same cost.
fn pass_of(joins: usize, first: bool, last: bool) -> Vec<Slice> {
    let plain = |names: &[&'static str]| -> Slice { names.iter().map(|n| (*n, 0)).collect() };
    let doubled = |names: &[&'static str], rounds: std::ops::Range<usize>| -> Slice {
        rounds
            .flat_map(|k| names.iter().map(move |n| (*n, k % 2)).collect::<Slice>())
            .collect()
    };
    let half = REACH / 2;
    let mut route = plain(if first { &["begin"] } else { &[] });
    route.extend(plain(&["empty", "list", "count", LISTED, "route"]));
    route.extend(plain(&["follow"; 7]));
    let mut join = Slice::new();
    for _ in 0..joins {
        join.extend(plain(&[
            "forget",
            "search_level",
            "search_cell",
            "search_edge",
        ]));
        join.extend(plain(&["join", "joined"]));
        join.extend(plain(&["follow"; 4]));
    }
    let mut gather = plain(&["rain"]);
    gather.extend(doubled(&["keep", "pass_on"], 0..half));
    let mut cut = plain(&["cut"]);
    cut.extend(doubled(&["cut_on"], 0..REACH));
    let mut lift = plain(&["lift"]);
    lift.extend(doubled(&["lift_on"], 0..REACH));
    lift.extend(plain(&["finish", "shore"]));
    if last {
        lift.extend(plain(&["show"]));
    }
    vec![
        route,
        join,
        gather,
        doubled(&["keep", "pass_on"], half..REACH),
        cut,
        lift,
    ]
}

fn pipelines(gpu: &Gpu, layout: &Layout, round: &Layout) -> Vec<(&'static str, ComputePipeline)> {
    let module = gpu.module("living");
    KERNELS
        .iter()
        .map(|name| (*name, gpu.compute(&module, name, &[layout, round])))
        .collect()
}

/// The neighbours of all cells along the edges of the faces: left, right, bottom, top.
fn beyond(gpu: &Gpu, size: usize) -> Buffer {
    let cells = Cells(size);
    let mut list = Vec::with_capacity(6 * 4 * size * 8);
    for face in 0..6 {
        for side in 0..4 {
            for t in 0..size {
                let (x, y) = [(0, t), (size - 1, t), (t, 0), (t, size - 1)][side];
                let i = cells.at(face, x, y);
                list.extend((0..8).map(|k| cells.neighbor(i, k) as u32));
            }
        }
    }
    gpu.filled("beyond", bytemuck::cast_slice(&list), BufferUsages::STORAGE)
}
