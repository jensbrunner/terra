//! Headless captures of fixed views. The main feedback loop of the project.

use std::{path::Path, time::Instant};

use glam::DVec3;
use terra_core::{
    cube,
    sphere::{Cells, Padded},
};
use wgpu::*;

use crate::{
    camera::Camera,
    carve::{Climate, Maps, Soil},
    ear::{Around, Ear},
    gpu::Gpu,
    image,
    land::Land,
    life::Life,
    pace,
    pilot::{EYE_M, Ground, Input, Pilot, Solid},
    render::{Renderer, Show, Uploaded, View, read_buffer},
    sound::Scene,
    store::{self, LandId},
    ui::{self, Overlay, State},
};

#[derive(Clone, Copy)]
pub enum Site {
    /// The most prominent high ground.
    Peak,
    /// Steep land beside the sea.
    Coast,
    /// The best wooded hills.
    Forest,
    /// Dry, rugged land.
    Desert,
    /// A gentle shore near the coast site. Headings are relative to the open sea.
    Beach,
    /// Hills with scattered trees.
    Open,
    /// Woods that lose their leaves.
    Temperate,
    /// The snout of a glacier among mountains.
    Glacier,
    /// A valley that ice has left.
    Trough,
    /// The same, drowned by the sea.
    Fjord,
    /// A sizeable river through wooded lowland.
    River,
}

#[derive(Clone)]
pub struct Shot {
    pub name: String,
    site: Site,
    /// Metres east and north of the site.
    offset: [f64; 2],
    /// Metres above the ground.
    clearance: f64,
    heading: f64,
    pitch: f64,
    /// Sun elevation, and azimuth clockwise from the view heading, in degrees.
    sun: [f64; 2],
    /// Seconds on the clock that moves waves and clouds.
    time: f64,
}

/// Name, site, metres east and north of it, clearance, heading, pitch, sun elevation and azimuth.
type Row = (&'static str, Site, [f64; 2], f64, f64, f64, [f64; 2]);

#[rustfmt::skip]
const SHOTS: &[Row] = &[
    ("01-orbit", Site::Peak, [0.0, 0.0], 11.0e6, 0.0, -90.0, [40.0, 250.0]),
    ("02-crescent", Site::Coast, [0.0, 0.0], 14.0e6, 0.0, -90.0, [-20.0, 60.0]),
    ("03-limb", Site::Peak, [0.0, -900e3], 380e3, 0.0, -17.0, [22.0, -70.0]),
    ("04-aircraft", Site::Peak, [0.0, -45e3], 9000.0, 0.0, -14.0, [32.0, -75.0]),
    ("05-ridge", Site::Peak, [2000.0, -9000.0], 700.0, 0.0, -4.0, [18.0, 80.0]),
    ("06-coast", Site::Coast, [0.0, 0.0], 1200.0, 40.0, -10.0, [35.0, 110.0]),
    ("07-sunset", Site::Coast, [0.0, 0.0], 260.0, 0.0, -2.0, [3.0, 12.0]),
    ("08-forest", Site::Forest, [0.0, -3000.0], 2500.0, 20.0, -14.0, [38.0, 130.0]),
    ("09-forest-ground", Site::Forest, [-3000.0, 6000.0], 1.7, 200.0, 2.0, [28.0, -60.0]),
    ("10-peak-ground", Site::Peak, [2600.0, -9600.0], 1.7, 300.0, 4.0, [24.0, -80.0]),
    ("11-shore-ground", Site::Coast, [0.0, 0.0], 1.7, 0.0, 0.0, [14.0, -60.0]),
    ("12-desert", Site::Desert, [0.0, 0.0], 300.0, 120.0, -6.0, [12.0, 70.0]),
    ("13-clouds-high", Site::Forest, [0.0, -300e3], 400e3, 0.0, -35.0, [25.0, -60.0]),
    ("14-river", Site::River, [0.0, -6000.0], 2600.0, 0.0, -20.0, [40.0, 120.0]),
    ("15-rivers-high", Site::River, [0.0, -30e3], 22e3, 0.0, -35.0, [45.0, 100.0]),
    ("16-surf", Site::Beach, [0.0, 0.0], 1.7, 35.0, -5.0, [32.0, 60.0]),
    ("17-bay", Site::Beach, [0.0, 0.0], 60.0, 55.0, -17.0, [38.0, 50.0]),
    ("18-beach-high", Site::Beach, [0.0, 0.0], 700.0, 80.0, -28.0, [42.0, 100.0]),
    ("19-surf-evening", Site::Beach, [0.0, 0.0], 2.4, 20.0, -4.0, [7.0, 15.0]),
    // After views from the ground on purpose: orbit once kept their shadows.
    ("20-ocean-orbit", Site::Coast, [0.0, 0.0], 6.0e6, 0.0, -90.0, [45.0, 0.0]),
    ("21-coast-orbit", Site::Coast, [0.0, 0.0], 1.5e6, 0.0, -70.0, [45.0, 0.0]),
    ("22-open-woodland", Site::Open, [0.0, 0.0], 900.0, 0.0, -20.0, [38.0, 110.0]),
];

impl Shot {
    fn from_row(&(name, site, offset, clearance, heading, pitch, sun): &Row) -> Self {
        Self {
            name: name.to_owned(),
            site,
            offset,
            clearance,
            heading,
            pitch,
            sun,
            time: 100.0,
        }
    }

    /// The fixed views whose names contain any of the comma-separated `filter` words.
    pub fn fixed(filter: Option<&str>) -> Vec<Self> {
        SHOTS
            .iter()
            .filter(|row| filter.is_none_or(|f| f.split(',').any(|word| row.0.contains(word))))
            .map(Self::from_row)
            .collect()
    }

    /// One free view: `site,east,north,clearance,heading,pitch,sun elevation,sun azimuth`,
    /// then optionally the seconds on the clock.
    pub fn free(text: &str) -> Self {
        let (site, numbers) = text.split_once(',').expect("--at expects site,numbers");
        let site = match site {
            "peak" => Site::Peak,
            "coast" => Site::Coast,
            "forest" => Site::Forest,
            "desert" => Site::Desert,
            "river" => Site::River,
            "beach" => Site::Beach,
            "open" => Site::Open,
            "temperate" => Site::Temperate,
            "glacier" => Site::Glacier,
            "trough" => Site::Trough,
            "fjord" => Site::Fjord,
            other => panic!("unknown site {other}"),
        };
        let n: Vec<f64> = numbers
            .split(',')
            .map(|n| n.parse().expect("--at expects numbers after the site"))
            .collect();
        let mut shot =
            Self::from_row(&("free", site, [n[0], n[1]], n[2], n[3], n[4], [n[5], n[6]]));
        shot.time = n.get(7).copied().unwrap_or(shot.time);
        shot
    }
}

fn find(maps: &Maps, site: Site) -> DVec3 {
    let n = maps.size;
    let padded = Padded(n);
    let mut best = (f32::NEG_INFINITY, DVec3::X);
    for face in 0..6 {
        for y in (3..n - 3).step_by(2) {
            for x in (3..n - 3).step_by(2) {
                let at = |dx: isize, dy: isize| padded.at(face, x as isize + dx, y as isize + dy);
                let i = at(0, 0);
                let h = maps.height[i];
                let Climate {
                    warmth: temperature,
                    rain,
                    shaped,
                    relief,
                } = maps.climate[i];
                let drained = maps.drained[i];
                let Soil { trees, ice, .. } = maps.ground[i];
                let ring =
                    [(3, 0), (-3, 0), (0, 3), (0, -3)].map(|(dx, dy)| maps.height[at(dx, dy)]);
                let high = ring.into_iter().fold(f32::MIN, f32::max);
                let low = ring.into_iter().fold(f32::MAX, f32::min);
                let dry = ring.iter().filter(|h| **h > 0.0).count();
                let score = match site {
                    Site::Peak if h > 0.0 && ice < 5.0 => h + (h - low) * 0.8,
                    Site::Coast | Site::Beach
                        if h > 0.0 && h < 60.0 && matches!(dry, 2 | 3) && temperature > 8.0 =>
                    {
                        // Hills behind the shore, but no wall.
                        high.min(900.0) + rain.min(2.0) * 300.0 + trees * 400.0
                    }
                    Site::Temperate
                        if h > 60.0 && h < 700.0 && (9.0..12.0).contains(&temperature) =>
                    {
                        trees * 900.0 + (high - low).min(600.0)
                    }
                    Site::Glacier if (60.0..500.0).contains(&ice) && relief > 0.3 => {
                        relief * 900.0 - (ice - 200.0).abs() + (high - low).min(1500.0)
                            - (temperature + 4.0).abs() * 60.0
                    }
                    Site::Trough if h > 20.0 && ice < 1.0 && relief > 0.3 => {
                        shaped * 1500.0 + (high - low).min(1500.0) + temperature.min(6.0) * 60.0
                    }
                    Site::Fjord if h < -20.0 && dry >= 3 && ice < 1.0 && relief > 0.2 => {
                        shaped * 1500.0 + high.min(1500.0)
                    }
                    Site::Forest if h > 80.0 && h < 900.0 => {
                        trees * 1500.0 + (high - low).min(700.0) + relief * 300.0
                    }
                    Site::River if h > 15.0 && h < 400.0 => {
                        trees * 6.0 + drained.min(14.0) - relief * 12.0 - (high - low) * 0.01
                    }
                    Site::Open if h > 100.0 && h < 1500.0 && temperature > 10.0 => {
                        (high - low).min(500.0) - (trees - 0.24).abs() * 6000.0
                    }
                    Site::Desert if h > 100.0 => {
                        -rain * 2500.0 + (high - low).min(900.0) + temperature * 20.0
                    }
                    _ => continue,
                };
                if score > best.0 {
                    best = (score, Cells(n).direction_at(face, x as isize, y as isize));
                }
            }
        }
    }
    best.1
}

/// Where a new session starts: wooded land that shows green, relief and sea.
pub fn opening(maps: &Maps) -> DVec3 {
    find(maps, Site::Coast)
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

/// Make the ground of one instant, or read it back if it was carved before.
pub fn land(gpu: &Gpu, renderer: &mut Renderer, id: LandId, again: bool) -> Land {
    let known = if again { None } else { store::known(id) };
    let (land, maps) = known.unwrap_or_else(|| {
        println!("living up to year {} million", id.age_myr);
        let life = Life::open(id.seed, false);
        let now = f64::from(id.age_myr);
        life.wait(now);
        renderer.painter.show(gpu, &life, now, None);
        let readback = renderer.painter.read_back(gpu);
        store::carve(gpu, id, readback).expect("carve the world")
    });
    renderer.settle_on(gpu, Uploaded::new(gpu, maps));
    land
}

/// One place as an ice age comes and goes: photographs after each of `years`.
pub fn ages(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    size: [u32; 2],
    mut land: Land,
    shot: &Shot,
    years: &[f64],
) {
    let site = find(&renderer.tiles.tree.maps, shot.site);
    let (east, north) = cube::tangent(site);
    let offset = east * shot.offset[0] + north * shot.offset[1];
    let direction = (site + offset / terra_core::PLANET_RADIUS_M).normalize();
    let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
    let camera = Camera::looking(direction, ground + shot.clearance, shot.heading, shot.pitch);
    let mut now = 0.0_f64;
    let first = land.bed.clone();
    for &stop in years {
        let started = Instant::now();
        while now < stop - 1.0 {
            let span = (stop - now).min(2000.0);
            let chill = pace::chill((now + span * 0.5) / pace::ICE_AGE);
            land.live(chill as f32, span as f32);
            now += span;
        }
        let lived = started.elapsed();
        renderer.renew(gpu, Uploaded::new(gpu, land.maps()));
        println!(
            "{now:7.0} years: ice {:.1} s, maps {:.1} s, sea {:.0} m",
            lived.as_secs_f64(),
            (started.elapsed() - lived).as_secs_f64(),
            land.sea
        );
        let moved = |least: f32| {
            let count = first
                .iter()
                .zip(&land.bed)
                .filter(|(a, b)| **a > 0.0 && (*a - *b).abs() > least)
                .count();
            count as f64 / first.iter().filter(|h| **h > 0.0).count() as f64 * 100.0
        };
        println!(
            "        ground moved by over 5 m on {:.1} % of the land, 20 m on {:.1} %, 60 m on {:.1} %",
            moved(5.0),
            moved(20.0),
            moved(60.0)
        );
        let view = View {
            camera,
            sun: sun_for(direction, shot.heading, shot.sun),
            time: shot.time,
            wind: shot.time,
            delta: 1.0 / 60.0,
            clearance: shot.clearance,
            snap: true,
            cut: true,
            scale: 1.0,
            show: Show {
                cloud: 0.0,
                year: [0.0, 0.0, pace::chill(now / pace::ICE_AGE) as f32],
                ..Show::LAND
            },
        };
        renderer.settle(gpu, &view.camera, shot.clearance);
        photograph(
            gpu,
            renderer,
            size,
            &view,
            48,
            &out.join(format!("{now:07.0}.png")),
        );
    }
}

/// Which instants of a life to photograph, and from where.
pub struct Held {
    pub ages: Vec<f64>,
    /// Longitude and latitude below the camera.
    pub from: [f64; 2],
    pub plates: bool,
    /// Look at the highest range of the first instant instead.
    pub peak: bool,
    /// Metres above the sea.
    pub height: f64,
    /// Degrees below the horizon the camera looks, 90 straight down.
    pub pitch: f64,
    /// Photograph the carved world of each instant as well, to compare.
    pub still: bool,
    /// See `Show::year`.
    pub year: [f32; 3],
}

/// The whole globe at a list of ages, always seen from the same place.
pub fn film(
    gpu: &Gpu,
    renderer: &mut Renderer,
    life: &Life,
    out: &Path,
    size: [u32; 2],
    held: &Held,
) {
    let studio = Studio::new(gpu, renderer.output, size);
    let direction = if held.peak {
        // A life remembers only a few moments, so it is the first instant that decides.
        let now = held.ages[0];
        life.wait(now);
        renderer.painter.show(gpu, life, now, None);
        let id = LandId {
            seed: life.seed,
            age_myr: now as u32,
            ..Default::default()
        };
        let maps = store::known(id).map_or_else(
            || {
                let readback = renderer.painter.read_back(gpu);
                store::carve(gpu, id, readback).expect("carve the world").1
            },
            |known| known.1,
        );
        find(&maps, Site::Peak)
    } else {
        let [lon, lat] = held.from.map(f64::to_radians);
        DVec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin())
    };
    for &now in &held.ages {
        life.wait(now);
        let started = Instant::now();
        let mut show = Show::GLOBE;
        show.plates = f32::from(u8::from(held.plates));
        show.year = held.year;
        let altitude = held.height;
        let view = View {
            camera: Camera::looking(direction, altitude, 0.0, -held.pitch),
            sun: sun_for(direction, 0.0, [34.0, -70.0]),
            time: 100.0,
            wind: 100.0,
            delta: 1.0 / 60.0,
            clearance: altitude,
            snap: true,
            cut: false,
            scale: 1.0,
            show,
        };
        let facts = renderer
            .painter
            .show(gpu, life, now, Some((direction, altitude)));
        let loaded = started.elapsed();
        // Time the painting alone, both moments being in place.
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for the globe");
        let started = Instant::now();
        for k in 0..10 {
            renderer.painter.show(
                gpu,
                life,
                now + 0.001 * f64::from(k),
                Some((direction, altitude)),
            );
        }
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for the globe");
        let painted = started.elapsed() / 10;
        for _ in 0..24 {
            renderer.render(gpu, &studio.view, size, &view);
        }
        studio.save(
            gpu,
            &out.join(format!(
                "{now:06.1}{}.png",
                if held.plates { "p" } else { "" }
            )),
        );
        renderer.read_timings(gpu);
        if held.still {
            renderer.painter.show(gpu, life, now, None);
            let id = LandId {
                seed: life.seed,
                age_myr: now as u32,
                ..Default::default()
            };
            let maps = store::known(id).map_or_else(
                || {
                    let readback = renderer.painter.read_back(gpu);
                    store::carve(gpu, id, readback).expect("carve the world").1
                },
                |known| known.1,
            );
            renderer.settle_on(gpu, Uploaded::new(gpu, maps));
            renderer.settle(gpu, &view.camera, altitude);
            let view = View {
                show: Show {
                    cloud: Show::GLOBE.cloud,
                    year: held.year,
                    ..Show::LAND
                },
                ..view
            };
            let name = format!("{now:06.1}s.png");
            photograph(gpu, renderer, size, &view, 32, &out.join(name));
        }
        let facts = facts.expect("the globe has this moment");
        report(
            renderer,
            &format!(
                "{now:5.0} Myr · load {:.1} ms, paint {:.2} ms · {:.0} °C, land {:.0} %, ice {:.0} %, largest continent {:.0} %",
                loaded.as_secs_f64() * 1e3,
                painted.as_secs_f64() * 1e3,
                facts.mean_c,
                facts.land * 100.0,
                facts.white * 100.0,
                facts.gathered * 100.0,
            ),
        );
    }
}

#[allow(clippy::too_many_arguments, reason = "one call, from the command line")]
pub fn run(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    size: [u32; 2],
    shots: &[Shot],
    scale: f32,
    clear: bool,
    year: [f32; 3],
) {
    for shot in shots {
        let site = find(&renderer.tiles.tree.maps, shot.site);
        let (east, north) = cube::tangent(site);
        let offset = east * shot.offset[0] + north * shot.offset[1];
        let mut direction = (site + offset / terra_core::PLANET_RADIUS_M).normalize();
        let mut heading = shot.heading;
        if matches!(shot.site, Site::Beach) {
            let (place, seaward) = beach(gpu, renderer, direction);
            direction = place;
            heading += seaward;
        } else if shot.clearance < 3.0 {
            direction = foothold(gpu, renderer, direction, matches!(shot.site, Site::Coast));
        }
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        let view = View {
            camera: Camera::looking(direction, ground + shot.clearance, heading, shot.pitch),
            sun: sun_for(direction, heading, shot.sun),
            time: shot.time,
            wind: shot.time,
            delta: 1.0 / 60.0,
            clearance: shot.clearance,
            snap: true,
            cut: true,
            scale,
            show: Show {
                cloud: if clear { 0.0 } else { 1.0 },
                year,
                ..Show::LAND
            },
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
        if shot.clearance < 3000.0 {
            println!("{:18} {}", "", hear(gpu, renderer, &view));
        }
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

/// What one would hear at a view, in words.
fn hear(gpu: &Gpu, renderer: &Renderer, view: &View) -> String {
    let mut ear = Ear::default();
    let eye = view.camera.position;
    let mut scene = Scene::default();
    for _ in 0..100 {
        let spots = ear.spots(eye);
        renderer.ground(gpu, eye.normalize(), spots);
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for soundings");
        for (_, found) in renderer.ground(gpu, eye.normalize(), spots) {
            ear.hear(found);
        }
        let around = Around {
            camera: &view.camera,
            clearance: view.clearance,
            sun: view.sun,
            land: Some(&renderer.tiles.tree.maps),
            volume: 1.0,
        };
        scene = ear.listen(&around, 1.0 / 60.0);
    }
    [
        ("wind", scene.wind),
        ("leaves", scene.leaves),
        ("surf", scene.surf),
        ("river", scene.river),
        ("birds", scene.birds),
        ("crickets", scene.crickets),
    ]
    .iter()
    .filter(|(_, loud)| *loud > 0.02)
    .map(|(name, loud)| format!("{name} {loud:.2} "))
    .collect::<String>()
        + &format!("on {:?}", scene.ground)
}

/// A spot just above the waterline that looks out on open water, and the heading of that water.
fn beach(gpu: &Gpu, renderer: &Renderer, from: DVec3) -> (DVec3, f64) {
    for i in 0..12000 {
        let (s, c) = (f64::from(i) * 2.399_963).sin_cos();
        let r = 18000.0 * (f64::from(i) / 12000.0).sqrt();
        let step = |d: DVec3, x: f64, y: f64| {
            let (east, north) = cube::tangent(d);
            (d + (east * x + north * y) / terra_core::PLANET_RADIUS_M).normalize()
        };
        let here = step(from, c * r, s * r);
        if !(0.8..2.2).contains(&renderer.probe(gpu, &[here])[0]) {
            continue;
        }
        let ring = |r: f64| {
            let points: Vec<_> = (0..8)
                .map(|k| {
                    let (s, c) = (f64::from(k) * 45.0_f64).to_radians().sin_cos();
                    step(here, s * r, c * r)
                })
                .collect();
            renderer.probe(gpu, &points)
        };
        let (near, far) = (ring(45.0), ring(400.0));
        // Water ahead and to both sides of ahead.
        for (k, &depth) in near.iter().enumerate() {
            let ahead = [(k + 7) % 8, k, (k + 1) % 8];
            if depth < -0.4 && ahead.iter().all(|&j| far[j] < -2.0) {
                return (here, k as f64 * 45.0);
            }
        }
    }
    println!("no beach within 18 km");
    (foothold(gpu, renderer, from, true), 0.0)
}

/// The gentlest dry ground within a kilometre and a half.
pub fn foothold(gpu: &Gpu, renderer: &Renderer, direction: DVec3, shore: bool) -> DVec3 {
    const STEP: f64 = 12.0;
    let (east, north) = cube::tangent(direction);
    let at = |x: f64, y: f64| {
        (direction + (east * x + north * y) / terra_core::PLANET_RADIUS_M).normalize()
    };
    let mut best = (f64::INFINITY, direction);
    for ring in 0..24 {
        for turn in 0..5 {
            // Golden-angle spiral, so spots spread evenly.
            let i = f64::from(ring * 5 + turn);
            let (s, c) = (i * 2.399_963).sin_cos();
            let r = 1500.0 * (i / 120.0).sqrt();
            let (x, y) = (c * r, s * r);
            let h = renderer.probe(gpu, &[at(x, y), at(x + STEP, y), at(x, y + STEP)]);
            if h[0] < 1.5 {
                continue;
            }
            let slope = (h[1] - h[0]).hypot(h[2] - h[0]) / STEP;
            let score = slope.max(0.12)
                + r * 1e-5
                + if shore {
                    (h[0] - 2.0).abs() * 0.05
                } else {
                    0.0
                };
            if score < best.0 {
                best = (score, at(x, y));
            }
        }
    }
    best.1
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
    let site = find(&renderer.tiles.tree.maps, Site::Coast);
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
            wind: f64::from(frame) / 60.0,
            delta: 1.0 / 60.0,
            clearance,
            snap: frame == 0,
            cut: frame == 0,
            scale,
            show: Show {
                // Seasons cost a little, so let them be there.
                year: [-0.6, 0.6, 0.0],
                ..Show::LAND
            },
        };
        let started = Instant::now();
        let missing = renderer.stream(gpu, &view.camera, clearance, 10);
        renderer.render(gpu, &studio.view, size, &view);
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for frame");
        cpu.push(started.elapsed().as_secs_f32() * 1e3);
        waiting += u32::from(missing > 10);
        if frame % 100 == 0 {
            studio.save(gpu, &out.join(format!("{frame:04}.png")));
            renderer.read_timings(gpu);
            report(renderer, &format!("{frame:4} {clearance:9.0} m"));
        }
    }
    let mut slow: Vec<_> = cpu.iter().copied().enumerate().collect();
    slow.sort_by(|a, b| b.1.total_cmp(&a.1));
    let slow: Vec<_> = slow[..12]
        .iter()
        .map(|(frame, ms)| format!("{frame}: {ms:.1}"))
        .collect();
    println!("slowest frames, ms: {}", slow.join(", "));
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

/// Walk through a wood as the window would, heading for another trunk or boulder every few seconds,
/// and report how close the walker came.
pub fn walk(gpu: &Gpu, renderer: &mut Renderer, out: &Path, size: [u32; 2]) {
    const HZ: f64 = 60.0;
    let site = foothold(
        gpu,
        renderer,
        find(&renderer.tiles.tree.maps, Site::Forest),
        false,
    );
    let height = renderer.probe(gpu, &[site])[0].max(0.0);
    let mut pilot = Pilot::new(site, height + EYE_M, 30.0, -4.0);
    let mut ground = Ground {
        at: site,
        height,
        slope: DVec3::ZERO,
    };
    let sun = sun_for(site, 0.0, [38.0, 70.0]);
    let studio = Studio::new(gpu, renderer.output, size);
    let mut solids: Vec<Solid> = Vec::new();
    let (mut walked, mut met, mut most, mut closest, mut held) = (0.0, 0, 0, f64::INFINITY, 0);
    let mut touching = false;
    renderer.settle(gpu, &pilot.camera(), EYE_M);
    for frame in 0..(40.0 * HZ) as u32 {
        for (new, _) in renderer.ground(gpu, pilot.position.normalize(), [site; 3]) {
            ground = new;
        }
        if let Some(new) = renderer.solids(gpu, pilot.position) {
            solids = new;
        }
        most = most.max(solids.len());
        let before = pilot.position;
        let mut input = Input {
            thrust: DVec3::Z,
            ..Default::default()
        };
        if frame % 300 == 30 {
            let camera = pilot.camera();
            let right = camera.forward.cross(camera.up);
            let ahead = |s: &Solid| {
                let d = s.foot - pilot.position;
                (d.dot(right), d.dot(camera.forward))
            };
            let goal = solids
                .iter()
                .map(ahead)
                .filter(|(x, z)| *z > 0.0 && x.hypot(*z) > 4.0)
                .min_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1)));
            if let Some((x, z)) = goal {
                input.look[0] = x.atan2(z);
            }
        }
        // Let the first answers arrive.
        if frame > 10 {
            pilot.update(input, ground, &solids, 1.0 / HZ);
        }
        let went = (pilot.position - before).length();
        walked += went;
        held += u32::from(frame > 30 && went < 0.01);
        let up = pilot.position.normalize();
        let gap = solids
            .iter()
            .map(|s| {
                let d = pilot.position - s.foot;
                (d - up * d.dot(up)).length() - s.radius
            })
            .fold(f64::INFINITY, f64::min);
        closest = closest.min(gap);
        if gap < 0.36 && !touching {
            met += 1;
        }
        let view = View {
            camera: pilot.camera(),
            sun,
            time: f64::from(frame) / HZ,
            wind: f64::from(frame) / HZ,
            delta: 1.0 / HZ as f32,
            clearance: pilot.clearance(ground),
            snap: frame == 0,
            cut: frame == 0,
            scale: 1.0,
            show: Show::LAND,
        };
        renderer.stream(gpu, &view.camera, view.clearance, 10);
        renderer.render(gpu, &studio.view, size, &view);
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for frame");
        if gap < 0.36 && !touching && met <= 4 {
            studio.save(gpu, &out.join(format!("met{met}.png")));
        }
        touching = gap < 0.40;
    }
    println!(
        "walked {walked:.0} m, {:.0} m from the start; up to {most} solid things near; met {met}; \
         closest {closest:.2} m from a surface; stood still for {held} frames",
        (pilot.position.normalize() - site).length() * terra_core::PLANET_RADIUS_M
    );
}

/// The interface with its panel open, over the opening site.
pub fn panel(gpu: &Gpu, renderer: &mut Renderer, id: LandId, size: [u32; 2], out: &Path) {
    let site = opening(&renderer.tiles.tree.maps);
    let clearance = 900.0;
    let ground = renderer.probe(gpu, &[site])[0].max(0.0);
    let view = View {
        camera: Camera::looking(site, ground + clearance, 40.0, -8.0),
        sun: sun_for(site, 40.0, [30.0, 80.0]),
        time: 100.0,
        wind: 100.0,
        delta: 1.0 / 60.0,
        clearance,
        snap: true,
        cut: false,
        scale: 1.0,
        show: Show::LAND,
    };
    renderer.settle(gpu, &view.camera, clearance);
    let studio = Studio::new(gpu, renderer.output, size);
    for _ in 0..32 {
        renderer.render(gpu, &studio.view, size, &view);
    }
    let mut overlay = Overlay::new(gpu, renderer.output);
    let mut state = State {
        open: true,
        place: Some(ui::place(&renderer.tiles.tree.maps, site)),
        clearance,
        ..State::new(id.seed)
    };
    state.elapsed = f64::from(id.age_myr);
    state.pace.set(0.0);
    // A panel knows its size only after its first layout, so draw a few times.
    let input = |time: f64| egui::RawInput {
        time: Some(time),
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size[0] as f32, size[1] as f32),
        )),
        ..Default::default()
    };
    for k in 0..12 {
        renderer.render(gpu, &studio.view, size, &view);
        overlay.draw(gpu, &studio.view, size, input(f64::from(k)), &mut state);
    }
    studio.save(gpu, out);
}
