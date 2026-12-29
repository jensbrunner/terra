//! The clouds around the eye, kept in three nested boxes that slide along with it. Only what comes into
//! view or has grown old is filled again; `volume.wgsl` says how they lie in space.

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec2, Vec3, dvec2};
use terra_world::{PLANET_RADIUS_M, cube};
use wgpu::*;

use crate::{
    clouds,
    common::{HDR, attachment},
    gpu::{Gpu, Layout, Raster, Slot},
    library,
    sky::Clouds,
    timer::Timer,
    view::View,
};

/// Voxels along an edge of a box, tiles along it that are filled as one, and cells of the light's grid.
const SIZE: u32 = 512;
const TILES: i64 = 16;
const TILE: u32 = SIZE / TILES as u32;
const GLOW: u32 = 256;
/// Voxels along an edge of the cells that tell rays where it is clear.
const BRICK: u32 = 4;
/// Voxels up, of all boxes.
const LAYERS: u32 = 224;
/// Metres across and up one voxel, and voxels up, of each box.
const BOXES: [(f32, f32, u32); 3] = [(32.0, 32.5, 128), (128.0, 130.0, 64), (512.0, 260.0, 32)];

/// Tiles filled a frame at most because they came into view, and because they are old, in each box.
const NEW: [usize; 3] = [12, 8, 4];
const OLD: [usize; 3] = [3, 2, 1];
/// After everything was forgotten without a cut, this many frames do so many times as much.
const SETTLE: u32 = 120;
const HASTE: usize = 3;
/// The light of a box is worked out again in this many slices.
const SLICES: u32 = 8;
/// Above this the boxes show too little to be worth filling, metres.
const REACH_M: f64 = 60_000.0;
/// How far one may go before the flat map is laid anew, metres.
const STRAY_M: f64 = 150_000.0;

const VOXEL: TextureFormat = TextureFormat::Rg8Unorm;
const ONE: TextureFormat = TextureFormat::R32Float;

/// Mirrors of the structs in `volume.wgsl` and `fill.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Box_ {
    cell: f32,
    rise: f32,
    first: f32,
    tall: f32,
    eye: Vec2,
    low: Vec2,
    high: Vec2,
    spare: Vec2,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Volumes {
    east: Vec3,
    rounds: u32,
    north: Vec3,
    axis: f32,
    up: Vec3,
    altitude: f32,
    map: Vec2,
    bodies: u32,
    slice: u32,
    boxes: [Box_; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Job {
    at: Vec2,
    texel: [u32; 2],
    which: u32,
    spare: [u32; 3],
}

/// Which tile of the map each tile of a box holds, and since which frame.
struct Tiles {
    held: Vec<Option<([i64; 2], u32)>>,
}

fn slot([x, y]: [i64; 2]) -> usize {
    (y.rem_euclid(TILES) * TILES + x.rem_euclid(TILES)) as usize
}

impl Tiles {
    fn new() -> Self {
        Self {
            held: vec![None; (TILES * TILES) as usize],
        }
    }

    fn holds(&self, tile: [i64; 2]) -> bool {
        self.held[slot(tile)].is_some_and(|(t, _)| t == tile)
    }

    /// The tiles to fill now, with the eye at `eye` in tiles: those missing, nearest first, then the oldest.
    fn wanted(&self, eye: DVec2, new: usize, old: usize) -> Vec<[i64; 2]> {
        let corner = eye.round().as_i64vec2() - TILES / 2;
        let all = (0..TILES * TILES).map(|i| [corner.x + i % TILES, corner.y + i / TILES]);
        let (known, mut missing): (Vec<_>, Vec<_>) = all.partition(|&t| self.holds(t));
        let far = |t: &[i64; 2]| (dvec2(t[0] as f64, t[1] as f64) + 0.5 - eye).length();
        missing.sort_by(|a, b| far(a).total_cmp(&far(b)));
        missing.truncate(new);
        let mut known: Vec<_> = known
            .into_iter()
            .map(|t| (self.held[slot(t)].map_or(0, |h| h.1), t))
            .collect();
        known.sort_unstable();
        missing.extend(known.into_iter().take(old).map(|k| k.1));
        missing
    }

    /// The rectangle around the eye without a gap, in tiles.
    fn known(&self, eye: DVec2) -> [DVec2; 2] {
        let middle = eye.floor().as_i64vec2();
        if !self.holds(middle.to_array()) {
            return [eye; 2];
        }
        let (mut low, mut high) = (middle, middle);
        let mut open = [true; 4];
        while open.contains(&true) {
            for (side, open) in open.iter_mut().enumerate() {
                let axis = side / 2;
                let next = if side % 2 == 0 {
                    low[axis] - 1
                } else {
                    high[axis] + 1
                };
                let whole = (low[1 - axis]..=high[1 - axis]).all(|k| {
                    let mut tile = [next; 2];
                    tile[1 - axis] = k;
                    self.holds(tile)
                });
                *open = *open && whole && high[axis] - low[axis] + 1 < TILES;
                if *open && side % 2 == 0 {
                    low[axis] = next;
                } else if *open {
                    high[axis] = next;
                }
            }
        }
        [low.as_dvec2(), high.as_dvec2() + 1.0]
    }
}

/// The flat map: a plane that touches the planet near the eye, and moves with the wind.
struct Chart {
    axes: [DVec3; 3],
}

impl Chart {
    fn at(up: DVec3) -> Self {
        let (east, north) = cube::tangent(up);
        Self {
            axes: [east, north, up],
        }
    }

    fn place(&self, p: DVec3) -> DVec2 {
        dvec2(self.axes[0].dot(p), self.axes[1].dot(p))
    }
}

struct Pipelines {
    fill: ComputePipeline,
    spread: ComputePipeline,
    reach: ComputePipeline,
    wander: ComputePipeline,
    spill: ComputePipeline,
    draw: RenderPipeline,
}

struct Layouts {
    fill: Layout,
    glow: Layout,
    depth: Layout,
    draw: Layout,
}

/// Per box, what the light is worked out with.
struct Lamp {
    /// One for each slice.
    reach: Vec<BindGroup>,
    wander: [BindGroup; 2],
    spill: BindGroup,
}

pub(crate) struct Volumetric {
    layouts: Layouts,
    pipelines: Pipelines,
    uniform: Buffer,
    jobs: Buffer,
    fill: BindGroup,
    /// Along each axis, for each box.
    spread: [[BindGroup; 3]; 3],
    lamps: [Lamp; 3],
    draw: BindGroup,
    chart: Chart,
    tiles: [Tiles; 3],
    /// Frames drawn, and amount of cloud the boxes were filled with.
    count: u32,
    /// Frames in which more is done than usual, after all was forgotten.
    settle: u32,
    grown: bool,
    amount: f32,
}

fn volume(gpu: &Gpu, label: &str, size: [u32; 3], format: TextureFormat) -> TextureView {
    let usage = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
    gpu.mipped(label, size, 1, TextureDimension::D3, format, usage)
        .create_view(&Default::default())
}

fn seen(view: &TextureView) -> BindingResource<'_> {
    BindingResource::TextureView(view)
}

fn pipelines(gpu: &Gpu, scene: &Layout, layouts: &Layouts) -> Pipelines {
    let glow = gpu.module("glow");
    let light = |entry| gpu.compute(&glow, entry, &[scene, &layouts.glow]);
    Pipelines {
        fill: gpu.compute(&gpu.module("fill"), "fill", &[scene, &layouts.fill]),
        spread: light("spread"),
        reach: light("reach"),
        wander: light("wander"),
        spill: light("spill"),
        draw: gpu.raster(
            &gpu.module("billows"),
            &[scene, &layouts.depth, &layouts.draw],
            Raster {
                targets: &[HDR, HDR],
                ..Default::default()
            },
        ),
    }
}

impl Volumetric {
    pub fn new(gpu: &Gpu, scene: &Layout, grown: bool) -> Self {
        let layouts = Layouts {
            fill: gpu.layout(&[
                ("volumes", Slot::Uniform),
                ("jobs", Slot::Read),
                ("grown", Slot::Volume),
                ("voxels_out", Slot::StoreVolume(VOXEL)),
                ("thin_out", Slot::StoreVolume(ONE)),
                ("full_out", Slot::StoreVolume(ONE)),
            ]),
            glow: gpu.layout(&[
                ("volumes", Slot::Uniform),
                ("thin", Slot::Volume),
                ("a", Slot::Volume),
                ("b", Slot::Volume),
                ("out", Slot::StoreVolume(HDR)),
                ("far", Slot::StoreVolume(ONE)),
                ("turn", Slot::Uniform),
            ]),
            depth: gpu.layout(&[("depth", Slot::Depth)]),
            draw: gpu.layout(&[
                ("volumes", Slot::Uniform),
                ("voxels", Slot::Volume),
                ("bricks", Slot::Volume),
                ("glow", Slot::Volume),
                ("detail", Slot::Volume),
            ]),
        };
        let voxels = volume(gpu, "cloud voxels", [SIZE, SIZE, LAYERS], VOXEL);
        let brick = |label| {
            volume(
                gpu,
                label,
                [SIZE / BRICK, SIZE / BRICK, LAYERS / BRICK],
                ONE,
            )
        };
        let [full, near, nearer, bricks] = ["full bricks", "near", "nearer", "bricks"].map(brick);
        let grid = [GLOW, GLOW, 96];
        let thin = volume(gpu, "cloud thinned", grid, ONE);
        let [reach, wander, wander2, glow] = ["cloud reach", "wander a", "wander b", "cloud glow"]
            .map(|label| volume(gpu, label, grid, HDR));
        let nothing = volume(gpu, "nothing", [4; 3], HDR);
        let (spare, spare_far) = (
            volume(gpu, "spare", [4; 3], HDR),
            volume(gpu, "spare far", [4; 3], ONE),
        );
        let uniform = gpu.buffer(
            "volumes",
            size_of::<Volumes>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let jobs = gpu.buffer(
            "cloud jobs",
            3 * (TILES * TILES) as u64 * size_of::<Job>() as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        );
        let light = |[a, b]: [&TextureView; 2], out, far, turn: [u32; 2]| {
            let turn = [turn[0], turn[1], 0, 0];
            let turn = gpu.filled("turn", bytemuck::cast_slice(&turn), BufferUsages::UNIFORM);
            gpu.bind(
                &layouts.glow,
                &[
                    ("volumes", uniform.as_entire_binding()),
                    ("thin", seen(&thin)),
                    ("a", seen(a)),
                    ("b", seen(b)),
                    ("out", seen(out)),
                    ("far", seen(far)),
                    ("turn", turn.as_entire_binding()),
                ],
            )
        };
        let none = &nothing;
        let step = |from, to, b, axis| light([from, none], &spare, to, [b, axis]);
        let library = if grown {
            library::load(gpu)
        } else {
            volume(gpu, "no library", [4; 3], VOXEL)
        };
        let detail = clouds::noise(gpu, "cloud detail", "detail");
        let lamps = [0, 1, 2].map(|b| Lamp {
            reach: (0..SLICES)
                .map(|s| light([none; 2], &reach, &spare_far, [b, s * GLOW / SLICES]))
                .collect(),
            wander: [
                light([&reach, &wander], &wander2, &spare_far, [b, 0]),
                light([&reach, &wander2], &wander, &spare_far, [b, 0]),
            ],
            spill: light([&reach, &wander], &glow, &spare_far, [b, 0]),
        });
        Self {
            fill: gpu.bind(
                &layouts.fill,
                &[
                    ("volumes", uniform.as_entire_binding()),
                    ("jobs", jobs.as_entire_binding()),
                    ("grown", seen(&library)),
                    ("voxels_out", seen(&voxels)),
                    ("thin_out", seen(&thin)),
                    ("full_out", seen(&full)),
                ],
            ),
            spread: [0, 1, 2].map(|b| {
                [
                    step(&full, &near, b, 0),
                    step(&near, &nearer, b, 1),
                    step(&nearer, &bricks, b, 2),
                ]
            }),
            lamps,
            draw: gpu.bind(
                &layouts.draw,
                &[
                    ("volumes", uniform.as_entire_binding()),
                    ("voxels", seen(&voxels)),
                    ("bricks", seen(&bricks)),
                    ("glow", seen(&glow)),
                    ("detail", seen(&detail)),
                ],
            ),
            pipelines: pipelines(gpu, scene, &layouts),
            layouts,
            uniform,
            jobs,
            chart: Chart::at(DVec3::Z),
            tiles: [Tiles::new(), Tiles::new(), Tiles::new()],
            count: 0,
            settle: 0,
            grown,
            amount: 0.0,
        }
    }

    pub fn reload(&mut self, gpu: &Gpu, scene: &Layout) {
        self.pipelines = pipelines(gpu, scene, &self.layouts);
        self.forget();
    }

    /// All that is stored is of another sky.
    pub fn forget(&mut self) {
        self.tiles = [Tiles::new(), Tiles::new(), Tiles::new()];
    }

    /// Bring the boxes up to date and light them. False where they are of no use.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        scene: &BindGroup,
        view: &View,
    ) -> bool {
        let eye = view.camera.position;
        let up = eye.normalize();
        if view.camera.altitude() > REACH_M || view.show.globe {
            return false;
        }
        if (up - self.chart.axes[2]).length() * PLANET_RADIUS_M > STRAY_M {
            self.chart = Chart::at(up);
            self.forget();
        }
        if self.amount != view.show.cloud {
            self.amount = view.show.cloud;
            self.forget();
        }
        let empty = self.tiles[0].held.iter().all(Option::is_none);
        // Where the picture jumps anyway, a slow frame does not show.
        let fresh = empty && view.cut;
        if empty {
            self.settle = SETTLE;
        }
        self.settle = self.settle.saturating_sub(1);
        let haste = if self.settle > 0 { HASTE } else { 1 };
        self.count += 1;

        // Where the eye is on the map, which the wind carries along.
        let there = self.chart.place(eye + clouds::WIND * view.wind);
        let mut data = Volumes {
            east: self.chart.axes[0].as_vec3(),
            north: self.chart.axes[1].as_vec3(),
            up: self.chart.axes[2].as_vec3(),
            axis: self.chart.axes[2].dot(eye) as f32,
            altitude: view.camera.altitude() as f32,
            map: self.chart.place(eye).as_vec2(),
            slice: self.count,
            bodies: u32::from(self.grown),
            ..Default::default()
        };
        let mut jobs = Vec::new();
        let mut first = 0;
        for (b, (cell, rise, tall)) in BOXES.into_iter().enumerate() {
            let tiles = &mut self.tiles[b];
            let edge = f64::from(cell) * f64::from(TILE);
            let eye = there / edge;
            let new = if fresh { usize::MAX } else { NEW[b] * haste };
            for tile in tiles.wanted(eye, new, OLD[b]) {
                let at = (dvec2(tile[0] as f64, tile[1] as f64) - eye) * edge;
                jobs.push(Job {
                    at: at.as_vec2() + cell * 0.5,
                    texel: tile.map(|t| t.rem_euclid(TILES) as u32 * TILE),
                    which: b as u32,
                    spare: [0; 3],
                });
                tiles.held[slot(tile)] = Some((tile, self.count));
            }
            let [low, high] = tiles.known(eye).map(|k| ((k - eye) * edge).as_vec2());
            data.boxes[b] = Box_ {
                cell,
                rise,
                first: first as f32,
                tall: tall as f32,
                eye: (eye / TILES as f64).rem_euclid(DVec2::ONE).as_vec2(),
                low,
                high,
                spare: Vec2::ZERO,
            };
            first += tall;
        }
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
        gpu.queue
            .write_buffer(&self.jobs, 0, bytemuck::cast_slice(&jobs));

        let with = &self.pipelines;
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("cloud fill"),
            timestamp_writes: timer.compute("cloud fill"),
        });
        let mut run = |by: &ComputePipeline, group: &BindGroup, size: [u32; 3]| {
            pass.set_pipeline(by);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.dispatch_workgroups(size[0], size[1], size[2]);
        };
        run(
            &with.fill,
            &self.fill,
            [TILE / 8, TILE / 8, jobs.len() as u32],
        );
        // One box a frame, the finest every other one; after a jump all at once.
        let turn = [0, 1, 0, 2][self.count as usize % 4];
        for (b, groups) in self.spread.iter().enumerate() {
            for group in groups.iter().filter(|_| fresh || b == turn) {
                let up = BOXES[b].2.div_ceil(BRICK * 4);
                run(
                    &with.spread,
                    group,
                    [SIZE / BRICK / 4, SIZE / BRICK / 4, up],
                );
            }
        }
        drop(pass);

        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("cloud light"),
            timestamp_writes: timer.compute("cloud light"),
        });
        let mut run = |by: &ComputePipeline, group: &BindGroup, size: [u32; 3]| {
            pass.set_pipeline(by);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.dispatch_workgroups(size[0], size[1], size[2]);
        };
        for (b, lamp) in self.lamps.iter().enumerate() {
            if !fresh && b != turn {
                continue;
            }
            let part = (self.count / if b == 0 { 2 } else { 4 }) % SLICES;
            for (s, group) in lamp.reach.iter().enumerate() {
                if fresh || s as u32 == part {
                    run(&with.reach, group, [GLOW / 8, GLOW / SLICES / 8, 32]);
                }
            }
            // Always an even number, so that the last one lands where it is read.
            let rounds = if fresh { [400, 100, 40][b] } else { 2 * haste };
            for k in 0..rounds {
                run(&with.wander, &lamp.wander[k % 2], [GLOW / 4, GLOW / 4, 8]);
            }
            run(&with.spill, &lamp.spill, [GLOW / 4, GLOW / 4, 8]);
        }
        true
    }

    /// Draw them where the clouds are drawn.
    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        scene: &BindGroup,
        clouds: &Clouds,
    ) {
        let clear = Operations {
            load: LoadOp::Clear(Color::BLACK),
            store: StoreOp::Store,
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("clouds"),
            color_attachments: &[
                attachment(&clouds.light, clear),
                attachment(&clouds.place, clear),
            ],
            timestamp_writes: timer.raster("clouds"),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.draw);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, &clouds.group, &[]);
        pass.set_bind_group(2, &self.draw, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn the_shaders_read_the_boxes_as_written() {
        crate::shader_check::layout(
            "billows",
            "Volumes",
            size_of::<Volumes>(),
            &[
                ("axis", offset_of!(Volumes, axis)),
                ("map", offset_of!(Volumes, map)),
                ("boxes", offset_of!(Volumes, boxes)),
            ],
        );
    }

    #[test]
    fn boxes_follow_the_eye_without_a_gap() {
        let mut tiles = Tiles::new();
        for k in 0..60 {
            let eye = dvec2(f64::from(k) * 0.4 - 9.0, f64::from(k) * -0.3);
            let new = if k == 0 { usize::MAX } else { 12 };
            for tile in tiles.wanted(eye, new, 0) {
                tiles.held[slot(tile)] = Some((tile, k));
            }
            let [low, high] = tiles.known(eye);
            assert!((eye - low).min_element() > 6.0, "{eye} {low}");
            assert!((high - eye).min_element() > 6.0, "{eye} {high}");
        }
    }

    #[test]
    fn what_is_not_filled_is_not_claimed() {
        let mut tiles = Tiles::new();
        assert_eq!(tiles.known(dvec2(0.5, 0.5)), [dvec2(0.5, 0.5); 2]);
        for tile in tiles.wanted(dvec2(0.5, 0.5), 9, 0) {
            tiles.held[slot(tile)] = Some((tile, 1));
        }
        let [low, high] = tiles.known(dvec2(0.5, 0.5));
        assert!((low.x..high.x).contains(&0.5) && (high - low).max_element() <= 5.0);
    }
}
