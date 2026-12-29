//! A library of clouds: warm air rising in a box, caught at some ages, once for ever.
//! `grow.wgsl` is the air, `mould.wgsl` makes of it what `fill.wgsl` sets into the sky.

use std::{fs, path::Path, time::Instant};

use glam::Vec4;
use wgpu::*;

use crate::gpu::{Gpu, Layout, Slot, mip_view};

/// Raise it after any change to the clouds, or old ones are read back.
const VERSION: u32 = 1;

/// Cells along an edge of the box air rises in, and the edge of a cell in metres.
const SIZE: u32 = 192;
pub const EDGE_M: f32 = 4096.0;
pub const CELL_M: f32 = EDGE_M / SIZE as f32;
/// The same of a cloud in the library.
pub const CELLS: u32 = 128;
/// Extinction of dense cloud per metre, and how much of it light that wanders notices.
pub const THICK: f32 = 0.065;
pub const SPREAD: f32 = 0.115;
/// Clouds stand this high over the floor of their box, metres.
pub const BASE_M: f32 = 650.0;
/// When a growing cloud is caught, seconds, and which are grown.
pub const AGES: [f32; 3] = [620.0, 760.0, 920.0];
pub const SORTS: [u32; 6] = [0, 1, 2, 3, 4, 6];

const FINE: TextureFormat = TextureFormat::Rgba32Float;
const ONE: TextureFormat = TextureFormat::R32Float;
const PACKED: TextureFormat = TextureFormat::Rg8Unorm;
/// Down to 8 cells along the edge of a cloud.
const LEVELS: u32 = 5;
const SHELF: [u32; 3] = [CELLS * AGES.len() as u32, CELLS * SORTS.len() as u32, CELLS];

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

/// Let warm air rise. Returns the field `mould.wgsl` starts from at each of `AGES`.
fn grow(gpu: &Gpu, which: u32) -> [TextureView; 3] {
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
    let fields = AGES.map(|_| fine("grown"));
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
    let caught = pipeline("yield_");
    for (age, field) in AGES.into_iter().zip(&fields) {
        while time < age {
            let step = Vec4::new(time, 1e9, which as f32, 0.0);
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
        compute(gpu, |pass| {
            let group = bind(&v0, &s0, n, field, &spare2, &small);
            run(pass, &caught, &group, size);
        });
    }
    fields
}

/// What `mould.wgsl` works with.
struct Mould {
    layout: Layout,
    module: crate::gpu::Module,
    hold: Sampler,
    nothing: TextureView,
    spare: TextureView,
    unpacked: TextureView,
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
                ("packed", Slot::StoreVolume(PACKED)),
            ]),
            module: gpu.module("mould"),
            hold: sampler(gpu, AddressMode::ClampToEdge),
            nothing: volume(gpu, "nothing", 4, FINE),
            spare: volume(gpu, "spare", 4, FINE),
            unpacked: volume(gpu, "unpacked", 4, PACKED),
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
                ("packed", view(write[1])),
            ],
        )
    }
}

/// How deep below the surface of a grown field each cell lies.
fn measure(gpu: &Gpu, mould: &Mould, grown: &TextureView) -> TextureView {
    let size = [SIZE; 3];
    let fine = |label| volume(gpu, label, SIZE, FINE);
    let y = &mould.unpacked;
    let none = &mould.nothing;
    let still = uniform(gpu, Vec4::ZERO);
    let once = |entry: &str, read: [&TextureView; 2], write: [&TextureView; 2]| {
        compute(gpu, |pass| {
            let group = mould.bind(gpu, read, &still, write);
            run(pass, &mould.pipeline(gpu, entry), &group, size);
        });
    };
    let field = fine("field");
    once("calm", [grown, none], [&field, y]);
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
    let body = fine("cloud body");
    once("measure", [&field, &near], [&body, y]);
    body
}

/// The first level of the library, grown anew.
fn fill(gpu: &Gpu, mould: &Mould, shelf: &TextureView) {
    let pack = mould.pipeline(gpu, "pack");
    for (y, which) in SORTS.into_iter().enumerate() {
        let started = Instant::now();
        for (x, grown) in grow(gpu, which).iter().enumerate() {
            let body = measure(gpu, mould, grown);
            let at = Vec4::new(x as f32, y as f32, 0.0, 0.0) * CELLS as f32;
            let now = uniform(gpu, at);
            compute(gpu, |pass| {
                let group = mould.bind(gpu, [&body, &mould.nothing], &now, [&mould.spare, shelf]);
                run(pass, &pack, &group, [CELLS; 3]);
            });
        }
        wait(gpu);
        println!("cloud {which} grown in {:.1?}", started.elapsed());
    }
}

/// Clouds side by side in one volume, ages along x and sorts along y, with smaller copies of themselves.
pub fn load(gpu: &Gpu) -> TextureView {
    let usage = TextureUsages::STORAGE_BINDING
        | TextureUsages::TEXTURE_BINDING
        | TextureUsages::COPY_SRC
        | TextureUsages::COPY_DST;
    let dimension = TextureDimension::D3;
    let library = gpu.mipped("cloud library", SHELF, LEVELS, dimension, PACKED, usage);
    let levels: Vec<_> = (0..LEVELS).map(|k| mip_view(&library, k)).collect();
    let mould = Mould::new(gpu);

    let path = Path::new("build/worlds").join(format!("clouds.v{VERSION}.bin"));
    let row = SHELF[0] * 2;
    let bytes = u64::from(row) * u64::from(SHELF[1] * SHELF[2]);
    let extent = library.size();
    let laid_out = TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(row),
        rows_per_image: Some(SHELF[1]),
    };
    match fs::read(&path) {
        Ok(kept) if kept.len() as u64 == bytes => {
            gpu.queue
                .write_texture(library.as_image_copy(), &kept, laid_out, extent);
        }
        _ => {
            fill(gpu, &mould, &levels[0]);
            let usage = BufferUsages::MAP_READ | BufferUsages::COPY_DST;
            let read = gpu.buffer("cloud library read", bytes, usage);
            gpu.submit(|encoder| {
                let to = TexelCopyBufferInfo {
                    buffer: &read,
                    layout: laid_out,
                };
                encoder.copy_texture_to_buffer(library.as_image_copy(), to, extent);
            });
            read.map_async(MapMode::Read, .., |result| result.expect("map the clouds"));
            wait(gpu);
            // A missing file only costs the next start the growing.
            let _ = fs::create_dir_all("build/worlds");
            let _ = fs::write(&path, &*read.get_mapped_range(..).expect("mapped range"));
        }
    }
    let coarsen = mould.pipeline(gpu, "coarsen");
    let still = uniform(gpu, Vec4::ZERO);
    for k in 1..LEVELS as usize {
        compute(gpu, |pass| {
            let read = [&levels[k - 1], &mould.nothing];
            let group = mould.bind(gpu, read, &still, [&mould.spare, &levels[k]]);
            run(pass, &coarsen, &group, SHELF.map(|s| s >> k));
        });
    }
    library.create_view(&Default::default())
}
