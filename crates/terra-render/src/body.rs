//! One cloud as a solid body: made once, lit on the GPU, drawn with fine noise eating into its skin.
//! The first stage of docs/clouds.md; only `look cloud` uses it.

use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec3, Vec4, vec3};
use terra_world::cube;
use wgpu::*;

use crate::{
    clouds,
    common::{HDR, attachment},
    gpu::{Gpu, Layout, Raster, Slot},
    sky::Clouds,
    timer::Timer,
};

/// Cells along an edge of the box, and the edge of a cell in metres.
const SIZE: u32 = 192;
pub const CELL_M: f32 = 4096.0 / SIZE as f32;
/// The same of the coarser grid that holds the light within.
const GLOW: u32 = 64;
pub const GLOW_CELL_M: f32 = 4096.0 / GLOW as f32;
/// Extinction of dense cloud per metre, and how much of it light that wanders notices.
pub const THICK: f32 = 0.065;
pub const SPREAD: f32 = 0.115;
/// Clouds stand this high over the floor of their box, metres.
pub const BASE_M: f64 = 650.0;

const FINE: TextureFormat = TextureFormat::Rgba32Float;
const HALF: TextureFormat = TextureFormat::Rgba16Float;
const ONE: TextureFormat = TextureFormat::R32Float;

/// How a cloud is grown.
#[derive(Clone, Copy, Debug)]
pub struct Growth {
    /// How long warm air has been rising, in seconds.
    pub seconds: f32,
    /// Tells clouds of the same age apart.
    pub which: u32,
}

/// Mirror of `Stand` in `body.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Stand {
    eye: Vec3,
    edge: f32,
    east: Vec3,
    floor: f32,
    north: Vec3,
    spare: f32,
    up: Vec3,
    spare2: f32,
}

pub struct Body {
    /// Middle of the box's floor, metres from the planet's centre.
    place: DVec3,
    axes: [DVec3; 3],
    floor: f32,
    stand: Buffer,
    group: BindGroup,
    pipeline: RenderPipeline,
    lamp: Lamp,
}

fn volume(gpu: &Gpu, label: &str, size: u32, format: TextureFormat) -> TextureView {
    let usage = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
    gpu.mipped(label, [size; 3], 1, TextureDimension::D3, format, usage)
        .create_view(&Default::default())
}

fn sampler(gpu: &Gpu, sideways: AddressMode) -> Sampler {
    gpu.device.create_sampler(&SamplerDescriptor {
        address_mode_u: sideways,
        address_mode_v: sideways,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    })
}

fn uniform(gpu: &Gpu, v: Vec4) -> Buffer {
    let usage = BufferUsages::UNIFORM | BufferUsages::COPY_DST;
    gpu.filled("now", bytemuck::bytes_of(&v), usage)
}

fn run(pass: &mut ComputePass, pipeline: &ComputePipeline, group: &BindGroup, size: [u32; 3]) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(size[0] / 4, size[1] / 4, size[2] / 4);
}

fn compute(gpu: &Gpu, record: impl FnOnce(&mut ComputePass)) {
    gpu.submit(|encoder| record(&mut encoder.begin_compute_pass(&Default::default())));
}

fn wait(gpu: &Gpu) {
    gpu.device
        .poll(PollType::wait_indefinitely())
        .expect("wait for the cloud");
}

/// Let warm air rise for `seconds`. Returns the field `mould.wgsl` starts from.
fn grow(gpu: &Gpu, Growth { seconds, which }: Growth) -> TextureView {
    let layout = gpu.layout(&[
        ("a", Slot::Volume),
        ("b", Slot::Volume),
        ("c", Slot::Volume),
        ("around", Slot::Sampler),
        ("now", Slot::Uniform),
        ("x", Slot::StoreVolume(FINE)),
        ("y", Slot::StoreVolume(FINE)),
        ("z", Slot::StoreVolume(ONE)),
    ]);
    let module = gpu.module("grow");
    let pipeline = |entry| gpu.compute(&module, entry, &[&layout]);
    let around = sampler(gpu, AddressMode::Repeat);
    let now = uniform(gpu, Vec4::ZERO);
    let fine = |label| volume(gpu, label, SIZE, FINE);
    let one = |label| volume(gpu, label, SIZE, ONE);
    let [v0, v1, v2] = ["v0", "v1", "v2"].map(fine);
    let [s0, s1, s2] = ["s0", "s1", "s2"].map(fine);
    let [p0, p1, gap] = ["p0", "p1", "gap"].map(one);
    let nothing = volume(gpu, "nothing", 4, FINE);
    let [spare, spare2] = ["spare", "spare2"].map(|l| volume(gpu, l, 4, FINE));
    let small = volume(gpu, "small", 4, ONE);
    let view = |v| BindingResource::TextureView(v);
    let bind = |a, b, c, x, y, z| {
        gpu.bind(
            &layout,
            &[
                ("a", view(a)),
                ("b", view(b)),
                ("c", view(c)),
                ("around", BindingResource::Sampler(&around)),
                ("now", now.as_entire_binding()),
                ("x", view(x)),
                ("y", view(y)),
                ("z", view(z)),
            ],
        )
    };
    let n = &nothing;
    let begin = [
        bind(&v1, n, n, &v0, &s0, &p0),
        bind(&v0, n, n, &v1, &s1, &p1),
    ];
    let steps = [
        ("carry", bind(&v0, &s0, n, &v1, &s1, &small)),
        ("sharpen", bind(&v0, &v1, &v0, &v2, &spare2, &small)),
        ("sharpen", bind(&s0, &s1, &v0, &s2, &spare2, &small)),
        ("push", bind(&v2, &s2, n, &v1, &s0, &small)),
        ("gather", bind(&v1, n, n, &spare, &spare2, &gap)),
    ];
    let press = [
        bind(&gap, n, &p0, &spare, &spare2, &p1),
        bind(&gap, n, &p1, &spare, &spare2, &p0),
    ];
    let relieve = bind(&v1, n, &p0, &v0, &spare2, &small);
    let steps = steps.map(|(entry, group)| (pipeline(entry), group));
    let (rest, press_by, relieve_by) = (pipeline("rest"), pipeline("press"), pipeline("relieve"));
    let size = [SIZE; 3];
    compute(gpu, |pass| {
        for group in &begin {
            run(pass, &rest, group, size);
        }
    });
    let mut time = 0.0_f32;
    let mut count = 0;
    while time < seconds {
        let step = Vec4::new(time, seconds + 1.0, which as f32, 0.0);
        gpu.queue.write_buffer(&now, 0, bytemuck::bytes_of(&step));
        compute(gpu, |pass| {
            for (by, group) in &steps {
                run(pass, by, group, size);
            }
            for k in 0..40 {
                run(pass, &press_by, &press[k % 2], size);
            }
            run(pass, &relieve_by, &relieve, size);
        });
        time += 2.5;
        count += 1;
        if count % 16 == 0 {
            wait(gpu);
        }
    }
    let field = fine("grown");
    compute(gpu, |pass| {
        let group = bind(&v0, &s0, n, &field, &spare2, &small);
        run(pass, &pipeline("yield_"), &group, size);
    });
    field
}

/// Everything of `mould.wgsl`.
struct Mould {
    layout: Layout,
    module: crate::gpu::Module,
    hold: Sampler,
    nothing: TextureView,
    spare: [TextureView; 2],
}

impl Mould {
    fn new(gpu: &Gpu) -> Self {
        Self {
            layout: gpu.layout(&[
                ("a", Slot::Volume),
                ("b", Slot::Volume),
                ("hold", Slot::Sampler),
                ("now", Slot::Uniform),
                ("x", Slot::StoreVolume(FINE)),
                ("y", Slot::StoreVolume(HALF)),
            ]),
            module: gpu.module("mould"),
            hold: sampler(gpu, AddressMode::ClampToEdge),
            nothing: volume(gpu, "nothing", 4, FINE),
            spare: [
                volume(gpu, "spare x", 4, FINE),
                volume(gpu, "spare y", 4, HALF),
            ],
        }
    }

    fn pipeline(&self, gpu: &Gpu, entry: &str) -> ComputePipeline {
        gpu.compute(&self.module, entry, &[&self.layout])
    }

    fn bind(
        &self,
        gpu: &Gpu,
        read: [&TextureView; 2],
        now: &Buffer,
        write: [&TextureView; 2],
    ) -> BindGroup {
        let view = BindingResource::TextureView;
        gpu.bind(
            &self.layout,
            &[
                ("a", view(read[0])),
                ("b", view(read[1])),
                ("hold", BindingResource::Sampler(&self.hold)),
                ("now", now.as_entire_binding()),
                ("x", view(write[0])),
                ("y", view(write[1])),
            ],
        )
    }
}

/// Works out the light within a body, again each frame.
struct Lamp {
    now: Buffer,
    reach: (ComputePipeline, BindGroup),
    wander: (ComputePipeline, [BindGroup; 2]),
    spill: (ComputePipeline, BindGroup),
    lit: std::cell::Cell<Vec3>,
}

impl Lamp {
    fn new(gpu: &Gpu, mould: &Mould, body: &TextureView, glow: &TextureView) -> Self {
        let now = uniform(gpu, Vec4::Z);
        let [thin, reach, a, b] =
            ["thin", "reach", "wander a", "wander b"].map(|l| volume(gpu, l, GLOW, FINE));
        let [x, y] = &mould.spare;
        let bind = |read, write| mould.bind(gpu, read, &now, write);
        // The body stays as it is, so this is done once.
        let thinned = bind([body, &mould.nothing], [&thin, y]);
        compute(gpu, |pass| {
            run(pass, &mould.pipeline(gpu, "thin"), &thinned, [GLOW; 3]);
        });
        Self {
            reach: (
                mould.pipeline(gpu, "reach"),
                bind([&thin, &mould.nothing], [&reach, y]),
            ),
            wander: (
                mould.pipeline(gpu, "wander"),
                [bind([&reach, &a], [&b, y]), bind([&reach, &b], [&a, y])],
            ),
            spill: (mould.pipeline(gpu, "spill"), bind([&reach, &a], [x, glow])),
            now,
            lit: Vec3::ZERO.into(),
        }
    }

    /// `sun` as the box sees it.
    fn shine(&self, gpu: &Gpu, encoder: &mut CommandEncoder, timer: &Timer, sun: Vec3) {
        // After a jump the light starts anew, else it goes on from the last frame.
        let rounds = if self.lit.replace(sun).dot(sun) > 0.999 {
            8
        } else {
            240
        };
        gpu.queue
            .write_buffer(&self.now, 0, bytemuck::bytes_of(&sun.extend(0.0)));
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("cloud light"),
            timestamp_writes: timer.compute("cloud light"),
        });
        let size = [GLOW; 3];
        run(&mut pass, &self.reach.0, &self.reach.1, size);
        for k in 0..rounds {
            run(&mut pass, &self.wander.0, &self.wander.1[k % 2], size);
        }
        run(&mut pass, &self.spill.0, &self.spill.1, size);
    }
}

/// The distance to the surface of a field, and what else drawing needs of it.
fn measure(gpu: &Gpu, mould: &Mould, growth: Growth) -> TextureView {
    let size = [SIZE; 3];
    let fine = |label| volume(gpu, label, SIZE, FINE);
    let [x, y] = &mould.spare;
    let none = &mould.nothing;
    let still = uniform(gpu, Vec4::ZERO);
    let once = |entry: &str, read: [&TextureView; 2], write: [&TextureView; 2]| {
        compute(gpu, |pass| {
            let group = mould.bind(gpu, read, &still, write);
            run(pass, &mould.pipeline(gpu, entry), &group, size);
        });
    };
    let field = fine("field");
    once("calm", [&grow(gpu, growth), none], [&field, y]);
    let [mut near, mut other] = ["near", "other"].map(fine);
    once("seed", [&field, none], [&near, y]);
    for jump in [128, 64, 32, 16, 8, 4, 2, 1, 1] {
        let now = uniform(gpu, Vec4::splat(jump as f32));
        compute(gpu, |pass| {
            let group = mould.bind(gpu, [none, &near], &now, [&other, y]);
            run(pass, &mould.pipeline(gpu, "flood"), &group, size);
        });
        std::mem::swap(&mut near, &mut other);
    }
    let body = volume(gpu, "cloud body", SIZE, HALF);
    once("measure", [&field, &near], [x, &body]);
    body
}

impl Body {
    /// A cloud whose base stands `base` metres above the sea in direction `at`.
    pub fn new(gpu: &Gpu, scene: &Layout, growth: Growth, at: DVec3, base: f64) -> Self {
        let started = Instant::now();
        let mould = Mould::new(gpu);
        let body = measure(gpu, &mould, growth);
        wait(gpu);
        println!(
            "cloud {} at {} s made in {:.1?}",
            growth.which,
            growth.seconds,
            started.elapsed()
        );
        let glow = volume(gpu, "cloud glow", GLOW, HALF);
        let lamp = Lamp::new(gpu, &mould, &body, &glow);
        let detail = clouds::noise(gpu, "cloud detail", "detail");
        let stand = gpu.buffer(
            "stand",
            size_of::<Stand>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        // Depth comes from the clouds' own group.
        let layout = gpu.layout(&[
            ("body", Slot::Volume),
            ("glow", Slot::Volume),
            ("detail", Slot::Volume),
            ("stand", Slot::Uniform),
        ]);
        let view = BindingResource::TextureView;
        let group = gpu.bind(
            &layout,
            &[
                ("body", view(&body)),
                ("glow", view(&glow)),
                ("detail", view(&detail)),
                ("stand", stand.as_entire_binding()),
            ],
        );
        let depth = gpu.layout(&[("depth", Slot::Depth)]);
        let up = at.normalize();
        let (east, north) = cube::tangent(up);
        let floor = base - BASE_M;
        Self {
            place: up * (terra_world::PLANET_RADIUS_M + floor),
            axes: [east, north, up],
            floor: floor as f32,
            stand,
            group,
            pipeline: gpu.raster(
                &gpu.module("body"),
                &[scene, &depth, &layout],
                Raster {
                    targets: &[HDR, HDR],
                    ..Default::default()
                },
            ),
            lamp,
        }
    }

    /// Light it and draw it where the other clouds would be drawn.
    pub(crate) fn draw(
        &self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        timer: &Timer,
        scene: &BindGroup,
        clouds: &Clouds,
        (camera, sun): (DVec3, DVec3),
    ) {
        let edge = SIZE as f32 * CELL_M;
        let inside = |v: DVec3| {
            let [x, y, z] = self.axes.map(|a| a.dot(v) as f32);
            vec3(x, y, z)
        };
        let [east, north, up] = self.axes.map(DVec3::as_vec3);
        let stand = Stand {
            eye: inside(camera - self.place) + vec3(edge * 0.5, edge * 0.5, 0.0),
            edge,
            east,
            floor: self.floor,
            north,
            spare: 0.0,
            up,
            spare2: 0.0,
        };
        gpu.queue
            .write_buffer(&self.stand, 0, bytemuck::bytes_of(&stand));
        self.lamp.shine(gpu, encoder, timer, inside(sun));
        let clear = Operations {
            load: LoadOp::Clear(Color::BLACK),
            store: StoreOp::Store,
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("cloud body"),
            color_attachments: &[
                attachment(&clouds.light, clear),
                attachment(&clouds.place, clear),
            ],
            timestamp_writes: timer.raster("cloud body"),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, &clouds.group, &[]);
        pass.set_bind_group(2, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn the_shader_reads_where_it_stands_as_written() {
        crate::shader_check::layout(
            "body",
            "Stand",
            size_of::<Stand>(),
            &[
                ("east", offset_of!(Stand, east)),
                ("floor", offset_of!(Stand, floor)),
                ("up", offset_of!(Stand, up)),
            ],
        );
    }
}
