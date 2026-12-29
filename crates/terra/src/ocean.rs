//! Wave maps for the open sea and a chart of the shore around the camera.

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec3};
use std::f64::consts::TAU;
use terra_core::{PLANET_RADIUS_M, cube};
use wgpu::{util::DeviceExt, *};

use crate::{
    gpu::{Gpu, Layout, Slot},
    planet::Patch,
};

const HDR: TextureFormat = TextureFormat::Rgba16Float;
const SHEET: u32 = 256;
const SHEET_LEVELS: u32 = 7;
/// Edges of the three repeating wave maps, metres. No simple ratio, so repeats never line up.
const SPANS: [f64; 3] = [437.0, 97.0, 23.0];
/// Shortest and longest wave in each map, metres.
const LENGTHS: [[f64; 2]; 3] = [[24.0, 150.0], [5.0, 24.0], [0.7, 5.0]];
/// Mean square slope each map contributes.
pub const SLOPES: [f64; 3] = [0.0022, 0.0075, 0.0120];
pub const WAVES: usize = 40;
const LACE: u32 = 512;
pub const SIDE: u32 = 257;
/// Half the edge of each chart, metres.
const REACH: [f64; 3] = [256.0, 1536.0, 9216.0];
/// Above this clearance no surf can be seen, metres.
const CEILING: f64 = 20_000.0;

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Wave {
    k: [f32; 2],
    amplitude: f32,
    speed: f32,
    phase: f32,
    spare: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Chart {
    /// Camera-relative centre at sea level.
    center: Vec3,
    /// 1 once drawn.
    ready: f32,
    /// A camera-relative offset dotted with these gives -1..1 across the chart.
    u: Vec3,
    reach: f32,
    v: Vec3,
    spare: f32,
}

/// Mirror of `Sea` in `sea.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Sea {
    east: Vec3,
    time: f32,
    north: Vec3,
    spare: f32,
    /// Camera position on each wave map (xy), its edge and its mean square slope.
    sheets: [[f32; 4]; 3],
    /// Camera position modulo 4096 m, for foam.
    at: [f32; 4],
    charts: [Chart; 3],
}

struct Place {
    face: usize,
    uv: DVec2,
    center: DVec3,
    axes: [DVec3; 2],
}

pub struct Ocean {
    clock: Buffer,
    sea: Buffer,
    waves: BindGroup,
    steps: Vec<BindGroup>,
    sheet: ComputePipeline,
    shrink: ComputePipeline,
    sheets: TextureView,
    lace: TextureView,
    chart: TextureView,
    chart_group: BindGroup,
    paces: Vec<[BindGroup; 10]>,
    survey: [ComputePipeline; 4],
    places: [Option<Place>; 3],
    /// Axes and position on an endless flat sea that rolls along under the camera.
    east: DVec3,
    at: DVec2,
    last: Option<DVec3>,
}

fn spectrum() -> Vec<Wave> {
    let mut state = 0x9e37_79b9_u32;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        f64::from(state) / f64::from(u32::MAX)
    };
    let mut waves = Vec::new();
    for ((span, [short, long]), slope) in SPANS.into_iter().zip(LENGTHS).zip(SLOPES) {
        let mut set = Vec::new();
        let mut total = 0.0;
        for i in 0..WAVES {
            // Evenly over the logarithm of length, with some disorder.
            let length = long * (short / long).powf((i as f64 + random()) / WAVES as f64);
            // Short waves run every way, long ones with the wind.
            let spread = 0.45 + 0.9 * (1.0 - (length / 60.0).min(1.0));
            let angle = 0.5 + (random() + random() - 1.0) * 1.6 * spread;
            // Whole waves only, so the map repeats without a seam.
            let whole = (DVec2::from_angle(angle) * span / length).round();
            let whole = if whole == DVec2::ZERO {
                DVec2::X
            } else {
                whole
            };
            let k = whole * TAU / span;
            // Few waves are longer than the wind can raise.
            let steep = (-(length / 70.0).powi(2)).exp() + 0.05;
            total += steep * steep * 0.5;
            set.push((k, steep));
        }
        let scale = (slope / total).sqrt();
        waves.extend(set.into_iter().map(|(k, steep)| Wave {
            k: k.as_vec2().to_array(),
            amplitude: (steep * scale / k.length()) as f32,
            speed: (9.81 * k.length()).sqrt() as f32,
            phase: (random() * TAU) as f32,
            spare: [0.0; 3],
        }));
    }
    waves
}

impl Ocean {
    /// `terrain` is the layout of the group that evaluates the ground.
    pub fn new(gpu: &Gpu, terrain: &Layout) -> Self {
        let array = |label, size: u32, layers, levels| {
            gpu.device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: HDR,
                usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let whole = |texture: &Texture| {
            texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let chain = |texture: &Texture| -> Vec<TextureView> {
            (0..texture.mip_level_count())
                .map(|k| {
                    texture.create_view(&TextureViewDescriptor {
                        dimension: Some(TextureViewDimension::D2Array),
                        base_mip_level: k,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect()
        };
        let view = BindingResource::TextureView;
        let uniform = BufferUsages::UNIFORM | BufferUsages::COPY_DST;
        let clock = gpu.buffer("sea clock", 16, uniform);
        let sea = gpu.buffer("sea", size_of::<Sea>() as u64, uniform);
        let init = |label, contents: &[u8], usage| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };

        let sheets = array("wave maps", SHEET, 3, SHEET_LEVELS);
        let lace = array("lace", LACE, 1, LACE.ilog2());
        let module = gpu.module("waves");
        let store = Slot::StoreArray(HDR);
        let layouts = [
            gpu.layout(&[
                ("waves", Slot::Read),
                ("clock", Slot::Uniform),
                ("sheet_out", store),
            ]),
            gpu.layout(&[("finer", Slot::DataArray), ("coarser", store)]),
            gpu.layout(&[("lace_out", store)]),
        ];
        let step = |chain: &[TextureView]| -> Vec<BindGroup> {
            chain
                .windows(2)
                .map(|w| {
                    gpu.bind(
                        &layouts[1],
                        &[
                            ("finer", BindingResource::TextureView(&w[0])),
                            ("coarser", BindingResource::TextureView(&w[1])),
                        ],
                    )
                })
                .collect()
        };
        let sheet_chain = chain(&sheets);
        let spectrum = init(
            "spectrum",
            bytemuck::cast_slice(&spectrum()),
            BufferUsages::STORAGE,
        );
        let waves = gpu.bind(
            &layouts[0],
            &[
                ("waves", spectrum.as_entire_binding()),
                ("clock", clock.as_entire_binding()),
                ("sheet_out", view(&sheet_chain[0])),
            ],
        );
        let empty = gpu.layout(&[]);
        let shrink = gpu.compute(&module, "shrink", &[&empty, &layouts[1]]);
        let paint = gpu.compute(&module, "lace", &[&empty, &empty, &layouts[2]]);
        let lace_chain = chain(&lace);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&paint);
            pass.set_bind_group(
                2,
                &gpu.bind(&layouts[2], &[("lace_out", view(&lace_chain[0]))]),
                &[],
            );
            pass.dispatch_workgroups(LACE / 8, LACE / 8, 1);
        }
        shrink_all(&mut encoder, &shrink, &step(&lace_chain), LACE, 1);
        gpu.queue.submit([encoder.finish()]);

        let cells = u64::from(SIDE * SIDE);
        let chart = whole(&array("shore charts", SIDE, 3, 1));
        let chart_layout = gpu.layout(&[
            ("bed", Slot::Write),
            ("seeds", Slot::Write),
            ("chart", store),
        ]);
        let pace_layout = gpu.layout(&[("pace", Slot::Uniform)]);
        let chart_group = gpu.bind(
            &chart_layout,
            &[
                (
                    "bed",
                    gpu.buffer("sea floor", cells * 4, BufferUsages::STORAGE)
                        .as_entire_binding(),
                ),
                (
                    "seeds",
                    gpu.buffer("waterline", cells * 16, BufferUsages::STORAGE)
                        .as_entire_binding(),
                ),
                ("chart", view(&chart)),
            ],
        );
        // Jumps halve from 128 to 1, then once more to mend the few misses; the tenth is for drawing.
        let paces = (0..3)
            .map(|layer| {
                std::array::from_fn(|k| {
                    let jump = (128 >> k.min(7)).max(1);
                    let pace = [jump, (k % 2) as i32, layer, 0];
                    let buffer = init("pace", bytemuck::bytes_of(&pace), BufferUsages::UNIFORM);
                    gpu.bind(&pace_layout, &[("pace", buffer.as_entire_binding())])
                })
            })
            .collect();
        let survey = gpu.module("shore");
        let groups = [terrain, &chart_layout, &pace_layout];
        Self {
            waves,
            steps: step(&sheet_chain),
            sheet: gpu.compute(&module, "sheet", &[&layouts[0]]),
            shrink,
            sheets: whole(&sheets),
            lace: whole(&lace),
            chart,
            chart_group,
            paces,
            survey: ["sound", "waterline", "flood", "draw"]
                .map(|entry| gpu.compute(&survey, entry, &groups)),
            places: [None, None, None],
            clock,
            sea,
            east: DVec3::X,
            at: DVec2::ZERO,
            last: None,
        }
    }

    /// Layout of [`Ocean::resources`].
    pub const SLOTS: [(&'static str, Slot); 4] = [
        ("sea", Slot::Uniform),
        ("wave_maps", Slot::FloatArray),
        ("lace", Slot::FloatArray),
        ("shore_charts", Slot::FloatArray),
    ];

    pub fn resources(&self) -> [(&'static str, BindingResource<'_>); 4] {
        [
            ("sea", self.sea.as_entire_binding()),
            ("wave_maps", BindingResource::TextureView(&self.sheets)),
            ("lace", BindingResource::TextureView(&self.lace)),
            ("shore_charts", BindingResource::TextureView(&self.chart)),
        ]
    }

    /// Redraw whichever shore chart the camera has left furthest behind. Submits its own work.
    fn chart(
        &mut self,
        gpu: &Gpu,
        patches: &Buffer,
        ground: &BindGroup,
        bake: usize,
        up: DVec3,
        all: bool,
    ) {
        let camera = up * PLANET_RADIUS_M;
        let mut stale: Vec<(f64, usize)> = (0..3)
            .map(|k| {
                let away = |p: &Place| (p.center - camera).length() / REACH[k];
                (self.places[k].as_ref().map_or(f64::MAX, away), k)
            })
            .filter(|(away, _)| *away > 0.12)
            .collect();
        stale.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, k) in stale.into_iter().take(if all { 3 } else { 1 }) {
            let (face, uv) = cube::locate(up);
            let half = REACH[k] / PLANET_RADIUS_M / std::f64::consts::FRAC_PI_4;
            let center = cube::direction(face, uv) * PLANET_RADIUS_M;
            let axis = |d: DVec2| cube::direction(face, uv + d * half) * PLANET_RADIUS_M - center;
            // Dual axes, because cube faces are not square away from their middle.
            let (a, b) = (axis(DVec2::X), axis(DVec2::Y));
            let n = a.cross(b);
            let scale = n.length_squared();
            self.places[k] = Some(Place {
                face,
                uv,
                center,
                axes: [b.cross(n) / scale, n.cross(a) / scale],
            });
            let place = self.places[k].as_ref().expect("just set");
            let patch = Patch::new(place.face, place.uv, half, REACH[k] / 128.0, 0, bake);
            gpu.queue
                .write_buffer(patches, 0, bytemuck::bytes_of(&patch));
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let groups = SIDE.div_ceil(8);
            let mut run = |pipeline: &ComputePipeline, pace: &BindGroup| {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, ground, &[]);
                pass.set_bind_group(1, &self.chart_group, &[]);
                pass.set_bind_group(2, pace, &[]);
                pass.dispatch_workgroups(groups, groups, 1);
            };
            let [sound, waterline, flood, draw] = &self.survey;
            run(sound, &self.paces[k][0]);
            run(waterline, &self.paces[k][0]);
            for pace in &self.paces[k][..9] {
                run(flood, pace);
            }
            run(draw, &self.paces[k][9]);
            gpu.queue.submit([encoder.finish()]);
        }
    }

    /// Bring waves and charts up to date for a frame.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        gpu: &Gpu,
        patches: &Buffer,
        ground: &BindGroup,
        bake: usize,
        camera: DVec3,
        clearance: f64,
        time: f64,
    ) {
        let up = camera.normalize();
        let moved = self.last.map_or(DVec3::ZERO, |last| camera - last);
        let jumped = self.last.is_none() || moved.length() > REACH[0];
        self.last = Some(camera);
        self.east = (self.east - up * self.east.dot(up))
            .try_normalize()
            .unwrap_or_else(|| up.any_orthonormal_vector());
        let north = up.cross(self.east);
        self.at += DVec2::new(moved.dot(self.east), moved.dot(north));
        if clearance < CEILING {
            self.chart(gpu, patches, ground, bake, up, jumped);
        }
        let sea = Sea {
            east: self.east.as_vec3(),
            time: time as f32,
            north: north.as_vec3(),
            spare: 0.0,
            sheets: std::array::from_fn(|k| {
                let p = self.at.rem_euclid(DVec2::splat(SPANS[k])).as_vec2();
                [p.x, p.y, SPANS[k] as f32, SLOPES[k] as f32]
            }),
            at: {
                let p = self.at.rem_euclid(DVec2::splat(4096.0)).as_vec2();
                [p.x, p.y, 0.0, 0.0]
            },
            charts: std::array::from_fn(|k| match &self.places[k] {
                Some(place) if clearance < CEILING => Chart {
                    center: (place.center - camera).as_vec3(),
                    ready: 1.0,
                    u: place.axes[0].as_vec3(),
                    reach: REACH[k] as f32,
                    v: place.axes[1].as_vec3(),
                    spare: 0.0,
                },
                _ => Chart::default(),
            }),
        };
        gpu.queue
            .write_buffer(&self.sea, 0, bytemuck::bytes_of(&sea));
        let clock = [
            time as f32,
            SPANS[0] as f32,
            SPANS[1] as f32,
            SPANS[2] as f32,
        ];
        gpu.queue
            .write_buffer(&self.clock, 0, bytemuck::bytes_of(&clock));
    }

    pub fn draw(&self, encoder: &mut CommandEncoder, timing: Option<ComputePassTimestampWrites>) {
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("waves"),
                timestamp_writes: timing,
            });
            pass.set_pipeline(&self.sheet);
            pass.set_bind_group(0, &self.waves, &[]);
            pass.dispatch_workgroups(SHEET / 8, SHEET / 8, 3);
        }
        shrink_all(encoder, &self.shrink, &self.steps, SHEET, 3);
    }
}

fn shrink_all(
    encoder: &mut CommandEncoder,
    pipeline: &ComputePipeline,
    steps: &[BindGroup],
    size: u32,
    layers: u32,
) {
    for (k, step) in steps.iter().enumerate() {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, step, &[]);
        let groups = (size >> (k + 1)).div_ceil(8);
        pass.dispatch_workgroups(groups, groups, layers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn shaders_read_the_sea_as_written() {
        crate::shader_check::layout(
            "light",
            "Sea",
            size_of::<Sea>(),
            &[
                ("sheets", offset_of!(Sea, sheets)),
                ("charts", offset_of!(Sea, charts)),
            ],
        );
    }
}
