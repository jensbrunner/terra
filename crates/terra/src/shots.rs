//! Headless captures of fixed views. The main feedback loop of the project.

use std::{path::Path, time::Instant};

use glam::{DVec2, DVec3};
use wgpu::*;

use crate::{
    bake::{Bake, GUTTER},
    camera::Camera,
    cube,
    gpu::Gpu,
    image,
    render::{Renderer, View, read_buffer},
};

#[derive(Clone, Copy)]
enum Site {
    /// The most prominent high ground.
    Peak,
    /// Steep land beside the sea.
    Coast,
    /// The best wooded hills.
    Forest,
    /// Dry, rugged land.
    Desert,
}

struct Shot {
    name: &'static str,
    site: Site,
    /// Metres east and north of the site.
    offset: [f64; 2],
    /// Metres above the ground.
    clearance: f64,
    heading: f64,
    pitch: f64,
    /// Sun elevation, and azimuth clockwise from the view heading, in degrees.
    sun: [f64; 2],
}

const SHOTS: &[Shot] = &[
    Shot {
        name: "01-orbit",
        site: Site::Peak,
        offset: [0.0, 0.0],
        clearance: 11_000_000.0,
        heading: 0.0,
        pitch: -90.0,
        sun: [40.0, 250.0],
    },
    Shot {
        name: "02-crescent",
        site: Site::Coast,
        offset: [0.0, 0.0],
        clearance: 14_000_000.0,
        heading: 0.0,
        pitch: -90.0,
        sun: [-20.0, 60.0],
    },
    Shot {
        name: "03-limb",
        site: Site::Peak,
        offset: [0.0, -900_000.0],
        clearance: 380_000.0,
        heading: 0.0,
        pitch: -17.0,
        sun: [22.0, -70.0],
    },
    Shot {
        name: "04-aircraft",
        site: Site::Peak,
        offset: [0.0, -45_000.0],
        clearance: 9_000.0,
        heading: 0.0,
        pitch: -14.0,
        sun: [32.0, -75.0],
    },
    Shot {
        name: "05-ridge",
        site: Site::Peak,
        offset: [2_000.0, -9_000.0],
        clearance: 700.0,
        heading: 0.0,
        pitch: -4.0,
        sun: [18.0, 80.0],
    },
    Shot {
        name: "06-coast",
        site: Site::Coast,
        offset: [0.0, 0.0],
        clearance: 1_200.0,
        heading: 40.0,
        pitch: -10.0,
        sun: [35.0, 110.0],
    },
    Shot {
        name: "07-sunset",
        site: Site::Coast,
        offset: [0.0, 0.0],
        clearance: 260.0,
        heading: 0.0,
        pitch: -2.0,
        sun: [3.0, 12.0],
    },
    Shot {
        name: "08-forest",
        site: Site::Forest,
        offset: [0.0, 0.0],
        clearance: 160.0,
        heading: 20.0,
        pitch: -9.0,
        sun: [38.0, 130.0],
    },
    Shot {
        name: "09-forest-ground",
        site: Site::Forest,
        offset: [0.0, 0.0],
        clearance: 1.7,
        heading: 20.0,
        pitch: 0.0,
        sun: [32.0, 70.0],
    },
    Shot {
        name: "10-peak-ground",
        site: Site::Peak,
        offset: [2_000.0, -9_000.0],
        clearance: 1.7,
        heading: 0.0,
        pitch: 3.0,
        sun: [24.0, -80.0],
    },
    Shot {
        name: "11-shore-ground",
        site: Site::Coast,
        offset: [0.0, 0.0],
        clearance: 1.7,
        heading: 0.0,
        pitch: 0.0,
        sun: [14.0, -60.0],
    },
    Shot {
        name: "12-desert",
        site: Site::Desert,
        offset: [0.0, 0.0],
        clearance: 300.0,
        heading: 120.0,
        pitch: -6.0,
        sun: [12.0, 70.0],
    },
];

fn find(bake: &Bake, site: Site) -> DVec3 {
    let n = bake.size;
    let stride = n + 2 * GUTTER;
    let mut best = (f32::NEG_INFINITY, DVec3::X);
    for face in 0..6 {
        for y in (3..n - 3).step_by(2) {
            for x in (3..n - 3).step_by(2) {
                let at = |dx: isize, dy: isize| {
                    (face * stride + (y as isize + dy) as usize + GUTTER) * stride
                        + (x as isize + dx) as usize
                        + GUTTER
                };
                let i = at(0, 0);
                let h = bake.height[i];
                let [temperature, rain, _, relief] = bake.climate[i];
                let [trees, _, ice, _] = bake.ground[i];
                let ring =
                    [(3, 0), (-3, 0), (0, 3), (0, -3)].map(|(dx, dy)| bake.height[at(dx, dy)]);
                let high = ring.into_iter().fold(f32::MIN, f32::max);
                let low = ring.into_iter().fold(f32::MAX, f32::min);
                let score = match site {
                    Site::Peak if h > 0.0 && ice < 5.0 => h + (h - low) * 0.8,
                    Site::Coast if h > 0.0 && h < 60.0 && low < 0.0 && temperature > 8.0 => {
                        high + rain * 300.0
                    }
                    Site::Forest if h > 80.0 && h < 900.0 => {
                        trees * 1500.0 + (high - low).min(700.0) + relief * 300.0
                    }
                    Site::Desert if h > 100.0 => {
                        -rain * 2500.0 + (high - low).min(900.0) + temperature * 20.0
                    }
                    _ => continue,
                };
                if score > best.0 {
                    let uv = |i: usize| (i as f64 + 0.5) / n as f64 * 2.0 - 1.0;
                    best = (score, cube::direction(face, DVec2::new(uv(x), uv(y))));
                }
            }
        }
    }
    best.1
}

/// Where a new session starts: wooded land that shows green, relief and sea.
pub fn opening(bake: &Bake) -> DVec3 {
    find(bake, Site::Coast)
}

/// Settle and save one view.
pub fn photograph(
    gpu: &Gpu,
    renderer: &mut Renderer,
    size: [u32; 2],
    view: &View,
    frames: u32,
    path: &Path,
) {
    renderer.settle(gpu, &view.camera, view.clearance);
    let studio = Studio::new(gpu, renderer.output, size);
    for frame in 0..frames {
        let view = View {
            time: view.time + f64::from(frame) / 60.0,
            snap: true,
            cut: frame == 0,
            ..*view
        };
        renderer.render(gpu, &studio.view, size, &view);
    }
    studio.save(gpu, path);
}

/// An offscreen image that can be written to disk.
struct Studio {
    target: Texture,
    view: TextureView,
    read: Buffer,
    row: u32,
    size: [u32; 2],
}

impl Studio {
    fn new(gpu: &Gpu, format: TextureFormat, size: [u32; 2]) -> Self {
        let target = gpu.texture(
            "studio",
            [size[0], size[1], 1],
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let row = (size[0] * 4).next_multiple_of(256);
        Self {
            view: target.create_view(&Default::default()),
            read: gpu.buffer(
                "studio read",
                u64::from(row * size[1]),
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            ),
            target,
            row,
            size,
        }
    }

    fn save(&self, gpu: &Gpu, path: &Path) {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.read,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.row),
                    rows_per_image: None,
                },
            },
            self.target.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let data = read_buffer(gpu, &self.read);
        let bytes: &[u8] = bytemuck::cast_slice(&data);
        let mut pixels: Vec<u8> = bytes
            .chunks_exact(self.row as usize)
            .flat_map(|r| &r[..self.size[0] as usize * 4])
            .copied()
            .collect();
        if matches!(
            self.target.format(),
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
        ) {
            pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p.swap(0, 2));
        }
        image::write_png(path, self.size, &pixels).expect("write capture");
    }
}

fn sun_for(direction: DVec3, heading: f64, sun: [f64; 2]) -> DVec3 {
    let (east, north) = cube::tangent(direction);
    let (s, c) = (heading + sun[1]).to_radians().sin_cos();
    let (es, ec) = sun[0].to_radians().sin_cos();
    ((north * c + east * s) * ec + direction * es).normalize()
}

pub fn run(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    size: [u32; 2],
    filter: &[&str],
    scale: f32,
) {
    let wanted = |s: &&Shot| filter.is_empty() || filter.iter().any(|f| s.name.contains(f));
    for shot in SHOTS.iter().filter(wanted) {
        let site = find(&renderer.planet.bake, shot.site);
        let (east, north) = cube::tangent(site);
        let offset = east * shot.offset[0] + north * shot.offset[1];
        let direction = (site + offset / terra_core::PLANET_RADIUS_M).normalize();
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        let view = View {
            camera: Camera::looking(direction, ground + shot.clearance, shot.heading, shot.pitch),
            sun: sun_for(direction, shot.heading, shot.sun),
            time: 100.0,
            delta: 1.0 / 60.0,
            clearance: shot.clearance,
            snap: true,
            cut: true,
            scale,
        };
        let started = Instant::now();
        renderer.settle(gpu, &view.camera, shot.clearance);
        let streamed = started.elapsed();
        photograph(
            gpu,
            renderer,
            size,
            &view,
            48,
            &out.join(format!("{}.png", shot.name)),
        );
        renderer.read_timings(gpu);
        report(
            renderer,
            &format!(
                "{:18} streamed {:4.0} ms",
                shot.name,
                streamed.as_secs_f64() * 1e3
            ),
        );
    }
}

fn report(renderer: &Renderer, label: &str) {
    let stats = &renderer.stats;
    let total: f32 = stats.passes.iter().map(|p| p.1).sum();
    let passes: Vec<_> = stats
        .passes
        .iter()
        .map(|(n, t)| format!("{n} {t:.2}"))
        .collect();
    println!(
        "{label} · {}/{} tiles · GPU {total:.2} ms ({})",
        stats.drawn,
        stats.leaves,
        passes.join(", ")
    );
}

/// Fly from orbit to the ground and along it at a fixed 60 Hz step, streaming as the app does.
pub fn flight(gpu: &Gpu, renderer: &mut Renderer, out: &Path, size: [u32; 2], scale: f32) {
    const FRAMES: u32 = 1200;
    let studio = Studio::new(gpu, renderer.output, size);
    let site = find(&renderer.planet.bake, Site::Coast);
    let sun = sun_for(site, 0.0, [38.0, 70.0]);
    let (east, north) = cube::tangent(site);
    let mut cpu = Vec::new();
    let mut waiting = 0;
    let mut clearance = 9.0e6;
    for frame in 0..FRAMES {
        let t = f64::from(frame) / f64::from(FRAMES);
        // Fall for the first two thirds, then skim the land.
        let fall = (t / 0.66).min(1.0);
        let goal = 9.0e6_f64.powf(1.0 - fall) * 12.0_f64.powf(fall);
        let along = (t - 0.45).max(0.0) * 20_000.0;
        let direction =
            (site + (north * along + east * along * 0.4) / terra_core::PLANET_RADIUS_M).normalize();
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        clearance += (goal - clearance) * 0.2;
        let pitch = -89.0 + 86.0 * (fall * 1.1).min(1.0).powi(2);
        let view = View {
            camera: Camera::looking(direction, ground + clearance, 20.0, pitch),
            sun,
            time: f64::from(frame) / 60.0,
            delta: 1.0 / 60.0,
            clearance,
            snap: frame == 0,
            cut: frame == 0,
            scale,
        };
        let started = Instant::now();
        let missing = renderer.stream(gpu, &view.camera, clearance, 32);
        renderer.render(gpu, &studio.view, size, &view);
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for frame");
        cpu.push(started.elapsed().as_secs_f32() * 1e3);
        waiting += u32::from(missing > 32);
        if frame % 100 == 0 {
            studio.save(gpu, &out.join(format!("{frame:04}.png")));
            renderer.read_timings(gpu);
            report(renderer, &format!("{frame:4} {clearance:9.0} m"));
        }
    }
    cpu.sort_by(f32::total_cmp);
    let at = |q: f32| cpu[((cpu.len() - 1) as f32 * q) as usize];
    println!(
        "whole frame, unthrottled: median {:.2} ms · p95 {:.2} · p99 {:.2} · worst {:.2}; {waiting} frames behind on tiles",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0)
    );
}
