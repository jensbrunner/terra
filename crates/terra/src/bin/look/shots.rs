//! Headless captures of fixed views. The main feedback loop of the project.

use std::{path::Path, time::Instant};

use glam::DVec3;
use terra_world::{
    PLANET_RADIUS_M, cube,
    sphere::{Cells, Padded},
};
use wgpu::*;

use terra::{
    ear::{Around, Ear},
    pace,
    pilot::{EYE_M, Input, Pilot, STEP_M},
    sound::Scene,
    ui::{self, Overlay, State},
};
use terra_render::photo::{Studio, photograph, write_png};
use terra_render::{
    CHART, Renderer, Show, Uploaded, View,
    camera::Camera,
    gpu::Gpu,
    probe::{Ground, Solid},
};
use terra_world::{
    carve::{Climate, Maps, Soil},
    land::Land,
    life::Life,
    region::Region,
    store::{self, LandId},
};

#[derive(Clone, Copy, Debug)]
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
    /// The edge of an ice sheet over level ground.
    Sheet,
    /// A sea of sand.
    Dunes,
    /// Grassland among hills.
    Meadow,
    /// Green rolling country with trees here and there.
    Hills,
    /// High pastures below bare peaks.
    Alp,
    Tables,
    Ribs,
    Old,
    /// The shore of a lake in the hills. Headings are relative to the water.
    Lake,
}

const SITES: [Site; 20] = {
    use Site::*;
    [
        Peak, Coast, Forest, Desert, Beach, Open, Temperate, Glacier, Trough, Fjord, River, Sheet,
        Dunes, Meadow, Alp, Tables, Ribs, Old, Lake, Hills,
    ]
};

impl Site {
    fn named(name: &str) -> Self {
        SITES
            .into_iter()
            .find(|s| format!("{s:?}").eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("unknown site {name}"))
    }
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
    ("09-forest-ground", Site::Forest, [-3000.0, 4500.0], 1.7, 200.0, 2.0, [28.0, -60.0]),
    ("10-peak-ground", Site::Peak, [2600.0, -9600.0], 1.7, 300.0, 4.0, [24.0, -80.0]),
    ("11-shore-ground", Site::Beach, [0.0, 0.0], 1.7, 340.0, -2.0, [14.0, -60.0]),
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
    ("23-mixed-forest", Site::Temperate, [800.0, 3000.0], 1.7, 200.0, 4.0, [40.0, 80.0]),
    ("24-dunes", Site::Dunes, [0.0, 0.0], 70.0, 30.0, -7.0, [14.0, -80.0]),
    ("25-dunes-ground", Site::Dunes, [900.0, 400.0], 1.7, 60.0, 0.0, [22.0, 100.0]),
    ("26-meadow", Site::Meadow, [0.0, 0.0], 1.7, 90.0, -1.0, [7.0, -50.0]),
    ("27-hills", Site::Hills, [0.0, 0.0], 40.0, 90.0, -7.0, [20.0, 80.0]),
    ("28-alp", Site::Alp, [0.0, 0.0], 1.7, 0.0, 6.0, [16.0, 110.0]),
    ("29-alp-high", Site::Alp, [0.0, 0.0], 900.0, 0.0, -8.0, [30.0, 100.0]),
    ("30-lake", Site::Lake, [0.0, 0.0], 1.7, 120.0, -6.0, [35.0, 120.0]),
    ("31-glacier", Site::Glacier, [0.0, 0.0], 40.0, 0.0, -12.0, [38.0, 100.0]),
    ("32-tables", Site::Tables, [0.0, -6000.0], 900.0, 0.0, -8.0, [22.0, 90.0]),
    ("33-ribs", Site::Ribs, [0.0, -6000.0], 1100.0, 0.0, -9.0, [30.0, 100.0]),
    ("34-old-hills", Site::Old, [0.0, -6000.0], 900.0, 0.0, -8.0, [25.0, 100.0]),
];

/// Views of what lies below the clouds, which would hide it.
const CLOUDLESS: [&str; 2] = ["14-river", "15-rivers-high"];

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

    /// Free views with semicolons between them.
    pub fn several(text: &str) -> Vec<Self> {
        let mut shots: Vec<_> = text.split(';').map(Self::free).collect();
        if shots.len() > 1 {
            for (i, shot) in shots.iter_mut().enumerate() {
                shot.name = format!("free-{}", i + 1);
            }
        }
        shots
    }

    /// One free view: `site,east,north,clearance,heading,pitch,sun elevation,sun azimuth`,
    /// then optionally the seconds on the clock.
    pub fn free(text: &str) -> Self {
        let (site, numbers) = text.split_once(',').expect("--at expects site,numbers");
        let site = Site::named(site);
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
    if matches!(site, Site::Lake) {
        for reach in &maps.rivers.reaches {
            let Some((middle, level, width)) = reach.lake() else {
                continue;
            };
            let (face, x, y) = Cells(n).split(Cells(n).index(middle));
            let i = padded.at(face, x as isize, y as isize);
            let mild = (maps.climate[i].warmth - 7.0).abs();
            let score = maps.climate[i].relief * 900.0 - mild * 90.0 + maps.ground[i].trees * 200.0
                - (width - 1200.0).abs() * 0.1;
            if level > 40.0 && maps.ground[i].ice < 1.0 && score > best.0 {
                best = (score, middle);
            }
        }
        return best.1;
    }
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
                    Site::Sheet if h > 0.0 && ice > 20.0 && relief < 0.3 => {
                        500.0 - (ice - 120.0).abs() - relief * 800.0 - drained.min(20.0) * 5.0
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
                    Site::Dunes if h > 60.0 && relief < 0.25 => {
                        -rain * 2500.0 - (high - low).min(900.0) + temperature * 20.0
                    }
                    Site::Meadow
                        if h > 80.0 && h < 1200.0 && (8.0..15.0).contains(&temperature) =>
                    {
                        maps.ground[i].grass * 900.0 - (trees - 0.22).abs() * 1200.0
                            + (high - low).min(500.0) * 0.6
                    }
                    Site::Hills
                        if h > 120.0
                            && h < 900.0
                            && relief < 0.2
                            && (7.0..14.0).contains(&temperature) =>
                    {
                        maps.ground[i].grass * 600.0 + rain.min(1.0) * 500.0
                            - (trees - 0.30).abs() * 1500.0
                    }
                    Site::Alp if h > 300.0 && ice < 1.0 && (3.0..9.0).contains(&temperature) => {
                        maps.ground[i].grass * 500.0 + relief * 900.0 + (high - h).min(1800.0) * 0.6
                            - rain.min(0.6) * -400.0
                            - (trees - 0.25).abs() * 700.0
                    }
                    Site::Tables if h > 100.0 && shaped < 0.02 && relief > 0.3 => {
                        relief * 900.0 - (rain - 0.25).abs() * 2500.0 + temperature.min(18.0) * 20.0
                    }
                    Site::Ribs if h > 100.0 && shaped < 0.02 && rain > 1.4 => {
                        relief * 1500.0 + temperature * 20.0
                    }
                    Site::Old
                        if h > 100.0
                            && shaped < 0.02
                            && (0.7..1.0).contains(&rain)
                            && (8.0..18.0).contains(&temperature) =>
                    {
                        -(relief - 0.27).abs() * 3000.0 + (high - low).min(500.0)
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

/// Wear down the country around a site and keep it for `--region`; drafts are only drawn.
pub fn region(renderer: &Renderer, site: &str, side: usize, seed: i32) {
    let maps = &renderer.tiles.tree.maps;
    let center = find(maps, Site::named(site));
    let region = Region::carve(maps, center, side, seed);
    for (k, name) in ["wide", "near"].iter().enumerate() {
        let path = format!("build/look/region-{site}-{name}.png");
        super::image::country(&region, k, 0, path.as_ref());
        let path = format!("build/look/region-{site}-{name}-close.png");
        super::image::country(&region, k, side / 4, path.as_ref());
    }
    if side == terra_world::region::SIDE {
        region.write(&Region::path(site)).expect("keep the region");
    }
}

/// Where a new session starts: wooded land that shows green, relief and sea.
pub fn opening(maps: &Maps) -> DVec3 {
    find(maps, Site::Coast)
}

fn sun_for(direction: DVec3, heading: f64, sun: [f64; 2]) -> DVec3 {
    let (east, north) = cube::tangent(direction);
    let (s, c) = (heading + sun[1]).to_radians().sin_cos();
    let (es, ec) = sun[0].to_radians().sin_cos();
    ((north * c + east * s) * ec + direction * es).normalize()
}

/// The place so many metres east and north of another.
fn beside(direction: DVec3, [x, y]: [f64; 2]) -> DVec3 {
    let (east, north) = cube::tangent(direction);
    (direction + (east * x + north * y) / PLANET_RADIUS_M).normalize()
}

/// A still picture of the land from `camera`, `clearance` metres up.
fn still(camera: Camera, sun: DVec3, clearance: f64) -> View {
    View {
        camera,
        sun,
        time: 100.0,
        wind: 100.0,
        delta: 1.0 / 60.0,
        clearance,
        snap: true,
        cut: true,
        scale: 1.0,
        show: Show::LAND,
    }
}

/// Carve the world of one instant of a life.
fn carve(gpu: &Gpu, renderer: &mut Renderer, life: &Life, id: LandId) -> (Land, Maps) {
    let now = f64::from(id.age_myr);
    life.wait(now);
    renderer.painter.show(gpu, life, now, None);
    let fields = renderer.painter.read_back(gpu).read(gpu);
    let (mut land, maps) = store::carve(id, &fields);
    let started = Instant::now();
    store::remember(id, &mut land).expect("save the world");
    println!("written down in {:.1} s", started.elapsed().as_secs_f32());
    (land, maps)
}

/// The carved maps of an instant of this life, saved or made now.
fn maps_of(gpu: &Gpu, renderer: &mut Renderer, life: &Life, now: f64) -> Maps {
    let id = LandId {
        seed: life.seed,
        age_myr: now as u32,
        ..Default::default()
    };
    store::known(id)
        .unwrap_or_else(|| carve(gpu, renderer, life, id))
        .1
}

/// Make the ground of one instant, or read it back if it was carved before.
pub fn land(gpu: &Gpu, renderer: &mut Renderer, id: LandId, again: bool) -> Land {
    let known = if again { None } else { store::known(id) };
    let (land, maps) = known.unwrap_or_else(|| {
        println!("living up to year {} million", id.age_myr);
        carve(gpu, renderer, &Life::open(id.seed, false), id)
    });
    renderer.settle_on(gpu, Uploaded::new(gpu, maps));
    land
}

/// Where one looks at the cloud from: name, metres from it, metres above the sea, heading toward it,
/// pitch, sun elevation and azimuth from the heading.
#[rustfmt::skip]
const CLOUD_SHOTS: &[(&str, [f64; 4], [f64; 2])] = &[
    ("1-side", [5200.0, 1000.0, 300.0, 14.0], [38.0, 80.0]),
    ("2-behind-me", [5200.0, 1000.0, 20.0, 14.0], [35.0, 160.0]),
    ("3-against", [5200.0, 1000.0, 110.0, 14.0], [30.0, 20.0]),
    ("4-flying-by", [2300.0, 2300.0, 70.0, 4.0], [40.0, 110.0]),
    ("5-evening", [5600.0, 1000.0, 300.0, 13.0], [4.0, 70.0]),
    ("6-above", [4500.0, 5600.0, 20.0, -32.0], [45.0, 100.0]),
];

/// The clouds over one place from all sides, and what they cost.
pub fn clouds(gpu: &Gpu, renderer: &mut Renderer, out: &Path, size: [u32; 2], only: Option<&str>) {
    let site = find(&renderer.tiles.tree.maps, Site::Coast);
    for &(name, [away, height, heading, pitch], sun) in CLOUD_SHOTS {
        if only.is_some_and(|o| !o.split(',').any(|word| name.contains(word))) {
            continue;
        }
        let (s, c) = heading.to_radians().sin_cos();
        let direction = beside(site, [-s * away, -c * away]);
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        let altitude = height.max(ground + 60.0);
        let camera = Camera::looking(direction, altitude, heading, pitch);
        let view = still(camera, sun_for(direction, heading, sun), altitude - ground);
        let picture = out.join(format!("{name}.png"));
        photograph(gpu, renderer, size, &view, 48, &picture);
        renderer.read_timings(gpu);
        let passes = renderer.stats.passes.iter();
        let costs: Vec<String> = passes
            .filter(|(name, _)| name.starts_with("cloud"))
            .map(|(name, ms)| format!("{name} {ms:.2} ms"))
            .collect();
        println!("{name:14} {}", costs.join(", "));
    }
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
    let direction = beside(site, shot.offset);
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
        let sun = sun_for(direction, shot.heading, shot.sun);
        let view = View {
            time: shot.time,
            wind: shot.time,
            show: Show {
                cloud: 0.0,
                year: [0.0, 0.0, pace::chill(now / pace::ICE_AGE) as f32],
                ..Show::LAND
            },
            ..still(camera, sun, shot.clearance)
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
        find(&maps_of(gpu, renderer, life, held.ages[0]), Site::Peak)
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
        let camera = Camera::looking(direction, altitude, 0.0, -held.pitch);
        let view = View {
            cut: false,
            show,
            ..still(camera, sun_for(direction, 0.0, [34.0, -70.0]), altitude)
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
            let maps = maps_of(gpu, renderer, life, now);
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
        let mut direction = beside(site, shot.offset);
        let mut heading = shot.heading;
        if matches!(shot.site, Site::Beach) {
            let (place, seaward) = beach(gpu, renderer, direction);
            direction = place;
            heading += seaward;
        } else if matches!(shot.site, Site::Lake) {
            let (place, water) = lakeside(gpu, renderer, direction);
            direction = place;
            heading += water;
        } else if matches!(shot.site, Site::Hills) {
            direction = knoll(gpu, renderer, direction);
        } else if matches!(shot.site, Site::Glacier) && shot.clearance < 100.0 {
            let (place, ice) = overlook(gpu, renderer, direction);
            direction = place;
            heading += ice;
        } else if matches!(shot.site, Site::Dunes) && shot.clearance < 100.0 {
            direction = crest(gpu, renderer, direction);
        } else if shot.clearance < 3.0 {
            direction = foothold(gpu, renderer, direction, matches!(shot.site, Site::Coast));
        }
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        let camera = Camera::looking(direction, ground + shot.clearance, heading, shot.pitch);
        let view = View {
            time: shot.time,
            wind: shot.time,
            scale,
            show: Show {
                cloud: f32::from(u8::from(!clear && !CLOUDLESS.contains(&shot.name.as_str()))),
                year,
                ..Show::LAND
            },
            ..still(
                camera,
                sun_for(direction, heading, shot.sun),
                shot.clearance,
            )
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
        let here = beside(from, [c * r, s * r]);
        if !(0.8..2.2).contains(&renderer.probe(gpu, &[here])[0]) {
            continue;
        }
        let ring = |r: f64| {
            let points: Vec<_> = (0..8)
                .map(|k| {
                    let (s, c) = (f64::from(k) * 45.0_f64).to_radians().sin_cos();
                    beside(here, [s * r, c * r])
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

/// A spot on the shore of the lake whose middle is `from`, and the heading of the water.
fn lakeside(gpu: &Gpu, renderer: &Renderer, from: DVec3) -> (DVec3, f64) {
    let mut best = (f64::INFINITY, from, 0.0);
    for turn in 0..16 {
        let bearing = f64::from(turn) * 22.5;
        let (s, c) = bearing.to_radians().sin_cos();
        let out = |metres: f64| beside(from, [s * metres, c * metres]);
        let line: Vec<_> = (0..200).map(|k| out(f64::from(k) * 20.0)).collect();
        let found = renderer.tiles.survey(gpu, &line);
        let Some(k) = (1..190).find(|&k| found[k - 1][1] > 0.0 && found[k][1] <= 0.0) else {
            continue;
        };
        let rise = f64::from((found[k + 3][0] - found[k - 1][0]).abs()) + k as f64 * 0.01;
        if rise < best.0 {
            // The step the shore lies in, halved until it is found.
            let [mut wet, mut dry] = [(k - 1) as f64 * 20.0, k as f64 * 20.0];
            for _ in 0..6 {
                let middle = (wet + dry) * 0.5;
                if renderer.tiles.survey(gpu, &[out(middle)])[0][1] > 0.0 {
                    wet = middle;
                } else {
                    dry = middle;
                }
            }
            best = (rise, out(dry + 1.5), bearing + 180.0);
        }
    }
    (best.1, best.2)
}

/// The top of the knoll that stands highest over the ground 300 m around it, within 15 km.
fn knoll(gpu: &Gpu, renderer: &Renderer, from: DVec3) -> DVec3 {
    let mut best = (0.0, from);
    for i in 0..1500 {
        let (s, c) = (f64::from(i) * 2.399_963).sin_cos();
        let r = 15_000.0 * (f64::from(i) / 1500.0).sqrt();
        let here = beside(from, [c * r, s * r]);
        let mut spots = vec![here];
        spots.extend((0..7).map(|k| {
            let (s, c) = (f64::from(k) * std::f64::consts::TAU / 7.0).sin_cos();
            beside(here, [s * 300.0, c * 300.0])
        }));
        let found = renderer.tiles.survey(gpu, &spots);
        let dry = found.iter().all(|f| f[1] <= 0.0);
        let rise =
            f64::from(found[0][0]) * 7.0 - found[1..].iter().map(|f| f64::from(f[0])).sum::<f64>();
        if dry && rise > best.0 {
            best = (rise, here);
        }
    }
    best.1
}

/// Rock a little above a glacier, and the heading of the ice.
fn overlook(gpu: &Gpu, renderer: &Renderer, from: DVec3) -> (DVec3, f64) {
    let mut best = (0.0, from, 0.0);
    for i in 0..500 {
        let (s, c) = (f64::from(i) * 2.399_963).sin_cos();
        let r = 25_000.0 * (f64::from(i) / 500.0).sqrt();
        let here = beside(from, [c * r, s * r]);
        let ring = (0..8).flat_map(|k| [(k, 600.0), (k, 1800.0)]);
        let ring: Vec<_> = ring
            .map(|(k, r)| {
                let (s, c) = (f64::from(k) * 45.0_f64).to_radians().sin_cos();
                ([s * r, c * r], beside(here, [s * r, c * r]))
            })
            .collect();
        let spots: Vec<_> = std::iter::once(here)
            .chain(ring.iter().map(|r| r.1))
            .collect();
        let found = renderer.tiles.survey(gpu, &spots);
        if found[0][2] > 1.0 {
            continue;
        }
        let (mut toward, mut ice) = ([0.0, 0.0], 0.0);
        for (spot, (offset, _)) in found[1..].iter().zip(&ring) {
            let above = found[0][0] - spot[0];
            if spot[2] > 1.5 && (60.0..700.0).contains(&above) {
                toward = [toward[0] + offset[0], toward[1] + offset[1]];
                ice += 1.0;
            }
        }
        // Ice ahead, mountains behind.
        let score = if ice > 9.0 { 18.0 - ice } else { ice };
        if score > best.0 {
            best = (score, here, toward[0].atan2(toward[1]).to_degrees());
        }
    }
    (best.1, best.2)
}

/// The highest ground within some 600 metres.
fn crest(gpu: &Gpu, renderer: &Renderer, from: DVec3) -> DVec3 {
    let spots: Vec<_> = (0..400)
        .map(|i| {
            let (s, c) = (f64::from(i) * 2.399_963).sin_cos();
            let r = 600.0 * (f64::from(i) / 400.0).sqrt();
            beside(from, [c * r, s * r])
        })
        .collect();
    let heights = spots.chunks(8).flat_map(|some| renderer.probe(gpu, some));
    let best = heights.zip(&spots).max_by(|a, b| a.0.total_cmp(&b.0));
    *best.expect("spots to choose from").1
}

/// The gentlest dry ground within a kilometre and a half.
pub fn foothold(gpu: &Gpu, renderer: &Renderer, direction: DVec3, shore: bool) -> DVec3 {
    const STEP: f64 = 12.0;
    let at = |x: f64, y: f64| beside(direction, [x, y]);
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

/// The weather of so many days, as flat maps, and in numbers: does it stay alive, and within bounds?
pub fn weather(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    days: f64,
    every: f64,
    pictures: bool,
) {
    std::fs::create_dir_all(out).expect("folder");
    let [wide, high] = CHART.map(|n| n as usize);
    let started = Instant::now();
    println!(
        "  day  cover%   ice%   wind m/s  aloft m/s  strongest  storms  poles/middle/waist cover%   warmth changes"
    );
    let mut last: Option<Vec<f32>> = None;
    for k in 0..=(days / every).round() as usize {
        if k > 0 {
            renderer.air.run(gpu, every * 86_400.0);
        }
        let chart = renderer.air.chart(gpu);
        assert!(chart.iter().all(|v| v.is_finite()), "the air has blown up");
        let point = |i: usize| &chart[i * 12..i * 12 + 12];
        let mut sums = [0.0_f64; 12];
        let mut weight = 0.0;
        let mut bands = [[0.0_f64; 2]; 3];
        let mut strongest = 0.0_f32;
        let mut storms = 0.0;
        for i in 0..wide * high {
            let lat = ((i / wide) as f64 + 0.5) / high as f64 * 180.0 - 90.0;
            let area = lat.to_radians().cos();
            let p = point(i);
            for (sum, v) in sums.iter_mut().zip(p) {
                *sum += f64::from(*v) * area;
            }
            weight += area;
            let band = &mut bands[2 - (lat.abs() / 30.001) as usize];
            band[0] += f64::from(p[8]) * area;
            band[1] += area;
            strongest = strongest.max(p[10]);
            storms += if p[10] > 20.0 { area } else { 0.0 };
        }
        // Between the tropics and the poles warmth comes and goes with every storm that passes.
        let warmth: Vec<f32> = (0..wide * high)
            .filter(|i| (high / 7..high / 3).contains(&(i / wide).min(high - 1 - i / wide)))
            .map(|i| point(i)[11])
            .collect();
        let change = last.as_ref().map_or(0.0, |last| {
            let gone = last
                .iter()
                .zip(&warmth)
                .map(|(a, b)| f64::from(a - b).powi(2));
            (gone.sum::<f64>() / warmth.len() as f64).sqrt()
        });
        last = Some(warmth);
        let mean = |k: usize| sums[k] / weight;
        println!(
            "{:5.1}  {:5.1}  {:5.1}   {:7.1}  {:8.1}  {:9.1}   {:4.1}%   {:4.0} {:4.0} {:4.0}   {:.2} °C",
            k as f64 * every,
            mean(8) * 100.0,
            mean(9) * 100.0,
            mean(10),
            mean(7),
            strongest,
            storms / weight * 100.0,
            bands[0][0] / bands[0][1] * 100.0,
            bands[1][0] / bands[1][1] * 100.0,
            bands[2][0] / bands[2][1] * 100.0,
            change,
        );
        if pictures {
            for (name, first) in [("sky", 0), ("wind", 4)] {
                let pixels: Vec<u8> = (0..wide * high)
                    .flat_map(|i| {
                        let p = point(i);
                        [p[first], p[first + 1], p[first + 2], 1.0]
                            .map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
                    })
                    .collect();
                let path = out.join(format!("{name}-{k:03}.png"));
                write_png(&path, CHART, &pixels).expect("write the map");
            }
        }
    }
    println!("{days} days in {:.1} s", started.elapsed().as_secs_f32());
}

/// Fly from orbit to the ground and along it at a fixed 60 Hz step, streaming as the app does.
pub fn flight(gpu: &Gpu, renderer: &mut Renderer, out: &Path, size: [u32; 2], scale: f32) {
    const FRAMES: u32 = 1200;
    let studio = Studio::new(gpu, renderer.output, size);
    let tree = &renderer.tiles.tree;
    let site = (tree.region).unwrap_or_else(|| find(&tree.maps, Site::Coast));
    let sun = sun_for(site, 0.0, [38.0, 70.0]);
    let mut cpu = Vec::new();
    let mut prepared = Vec::new();
    let mut waiting = 0;
    let mut clearance = 9.0e6;
    for frame in 0..FRAMES {
        let t = f64::from(frame) / f64::from(FRAMES);
        // Fall for the first two thirds, then skim the land.
        let fall = (t / 0.66).min(1.0);
        let goal = 9.0e6_f64.powf(1.0 - fall) * 12.0_f64.powf(fall);
        let along = (t - 0.45).max(0.0) * 20_000.0;
        let direction = beside(site, [along * 0.4, along]);
        let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
        clearance += (goal - clearance) * 0.2;
        let pitch = -89.0 + 86.0 * (fall * 1.1).min(1.0).powi(2);
        let camera = Camera::looking(direction, ground + clearance, 20.0, pitch);
        let view = View {
            time: f64::from(frame) / 60.0,
            wind: f64::from(frame) / 60.0,
            snap: frame == 0,
            cut: frame == 0,
            scale,
            show: Show {
                // Seasons cost a little, so let them be there.
                year: [-0.6, 0.6, 0.0],
                ..Show::LAND
            },
            ..still(camera, sun, clearance)
        };
        let started = Instant::now();
        let missing = renderer.stream(gpu, &view.camera, clearance, terra_render::TILES_PER_FRAME);
        renderer.render(gpu, &studio.view, size, &view);
        prepared.push(started.elapsed().as_secs_f32() * 1e3);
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
    // In the window the processor prepares one frame while the card still draws the last.
    let mut drawn: Vec<_> = cpu.iter().zip(&prepared).map(|(a, b)| a - b).collect();
    for (what, times) in [("prepared", &mut prepared), ("then drawn", &mut drawn)] {
        times.sort_by(f32::total_cmp);
        let at = |q: f32| times[((times.len() - 1) as f32 * q) as usize];
        println!(
            "{what}: median {:.2} ms · p95 {:.2} · p99 {:.2}",
            at(0.5),
            at(0.95),
            at(0.99)
        );
    }
    cpu.sort_by(f32::total_cmp);
    let at = |q: f32| cpu[((cpu.len() - 1) as f32 * q) as usize];
    println!(
        "whole frame, one after the other: median {:.2} ms · p95 {:.2} · p99 {:.2} · worst {:.2}; {waiting} frames behind on tiles",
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
                .filter(|s| s.height > STEP_M)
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
            .filter(|s| s.height > STEP_M)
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
            time: f64::from(frame) / HZ,
            wind: f64::from(frame) / HZ,
            snap: frame == 0,
            cut: frame == 0,
            ..still(pilot.camera(), sun, pilot.clearance(ground))
        };
        let tiles = terra_render::TILES_PER_FRAME;
        renderer.stream(gpu, &view.camera, view.clearance, tiles);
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
        (pilot.position.normalize() - site).length() * PLANET_RADIUS_M
    );
}

/// Search the land for torn ground: sudden steps that no slope leads up to. Photographs the worst.
pub fn walls(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    size: [u32; 2],
    [skip, show]: [usize; 2],
) {
    const PLACES: usize = 9_000;
    // Tiles some 5 km across, sampled every 19 m.
    const HALF: f64 = 1.0 / 2048.0;
    let maps = &renderer.tiles.tree.maps;
    let (cells, padded) = (Cells(maps.size), Padded(maps.size));
    // Rivers, coasts and ice are where ground has been torn before.
    let places: Vec<DVec3> = (0..cells.count())
        .filter(|&i| {
            let h = padded.sample(&maps.height, cells.direction(i));
            let river = maps.rivers.bins[i + 1] > maps.rivers.bins[i];
            h > -200.0 && (river || h < 150.0)
        })
        .map(|i| cells.direction(i))
        .collect();
    let stride = (places.len() / PLACES).max(1);
    let mut places: Vec<_> = places.into_iter().step_by(stride).collect();
    // Of a region all of it, with the seams around it and around its middle.
    if let Some(center) = renderer.tiles.tree.region {
        places = (0..48 * 48)
            .map(|k| {
                beside(
                    center,
                    [k % 48, k / 48].map(|c| (f64::from(c) - 23.5) * 2_100.0),
                )
            })
            .collect();
    }
    let started = Instant::now();
    let mut found = renderer.tiles.walls(gpu, &places, HALF);
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let over = |least: f32| found.iter().filter(|f| f.0 > least).count();
    println!(
        "{} places in {:.1} s: steps over 60 m in {}, 30 m in {}, 15 m in {}, 8 m in {}",
        places.len(),
        started.elapsed().as_secs_f32(),
        over(60.0),
        over(30.0),
        over(15.0),
        over(8.0)
    );
    // A tear keeps its height however closely one looks; what is only steep loses it.
    let worst: Vec<_> = found.iter().copied().take_while(|f| f.0 > 12.0).collect();
    let spots: Vec<_> = worst.iter().map(|f| f.1).collect();
    let closer: Vec<_> = [8.0, 64.0, 512.0]
        .iter()
        .map(|zoom| renderer.tiles.walls(gpu, &spots, HALF / zoom))
        .collect();
    let torn = (0..worst.len())
        .filter(|&i| closer[2][i].0 > 0.3 * worst[i].0)
        .count();
    println!(
        "of the {} over 12 m, {torn} are torn, the others steep",
        worst.len()
    );
    let mut list = String::from("step,at 2.4 m,at 0.3 m,at 0.04 m,lon,lat\n");
    for (i, (step, at)) in worst.iter().enumerate() {
        let (lon, lat) = (at.y.atan2(at.x).to_degrees(), at.z.asin().to_degrees());
        let [a, b, c] = [0, 1, 2].map(|k: usize| closer[k][i].0);
        list += &format!("{step:.1},{a:.2},{b:.3},{c:.4},{lon:.6},{lat:.6}\n");
    }
    std::fs::write(out.join("steps.csv"), list).expect("write the steps");
    let mut shown: Vec<DVec3> = Vec::new();
    for (step, at) in found.into_iter().skip(skip) {
        if shown.len() == show {
            break;
        }
        // Not the same wall twice.
        if shown.iter().any(|s| s.dot(at) > 0.999_99) {
            continue;
        }
        shown.push(at);
        // Over whatever stands between.
        let from = beside(at, [0.0, -900.0]);
        let between: Vec<_> = (0..8)
            .map(|k| beside(at, [0.0, -150.0 * f64::from(k)]))
            .collect();
        let heights = renderer.probe(gpu, &between);
        let ground = heights[0].max(0.0);
        let above = heights.into_iter().fold(ground + 300.0, f64::max) + 150.0;
        let camera = Camera::looking(from, above, 0.0, -24.0);
        let mut view = still(camera, sun_for(at, 0.0, [35.0, 110.0]), 450.0);
        view.show.cloud = 0.0;
        renderer.settle(gpu, &view.camera, 450.0);
        let name = format!("{:02}.png", shown.len());
        photograph(gpu, renderer, size, &view, 24, &out.join(name));
        let (lon, lat) = (at.y.atan2(at.x).to_degrees(), at.z.asin().to_degrees());
        println!(
            "{:02}: {step:.0} m at {lon:.2},{lat:.2}, ground {ground:.0} m",
            shown.len()
        );
    }
}

/// The interface with its panel open, over the opening site.
pub fn panel(gpu: &Gpu, renderer: &mut Renderer, id: LandId, size: [u32; 2], out: &Path) {
    let site = opening(&renderer.tiles.tree.maps);
    let clearance = 900.0;
    let ground = renderer.probe(gpu, &[site])[0].max(0.0);
    let camera = Camera::looking(site, ground + clearance, 40.0, -8.0);
    let view = View {
        cut: false,
        ..still(camera, sun_for(site, 40.0, [30.0, 80.0]), clearance)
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

/// Time passing over one place, as the window would show it: a picture after every so many frames.
#[allow(clippy::too_many_arguments)]
pub fn hours(
    gpu: &Gpu,
    renderer: &mut Renderer,
    out: &Path,
    size: [u32; 2],
    shot: &Shot,
    pace: f64,
    frames: u32,
    every: u32,
) {
    let studio = Studio::new(gpu, renderer.output, size);
    let site = find(&renderer.tiles.tree.maps, shot.site);
    let direction = beside(site, shot.offset);
    let ground = renderer.probe(gpu, &[direction])[0].max(0.0);
    let camera = Camera::looking(direction, ground + shot.clearance, shot.heading, shot.pitch);
    renderer.settle(gpu, &camera, shot.clearance);
    let sun = sun_for(direction, shot.heading, shot.sun);
    let mut spent = Vec::new();
    for frame in 0..=frames {
        let gone = f64::from(frame) / 60.0;
        let view = View {
            time: gone,
            wind: 100.0 + gone * pace.min(1200.0),
            snap: frame == 0,
            cut: frame == 0,
            ..still(camera, sun, shot.clearance)
        };
        let started = Instant::now();
        renderer
            .tiles
            .tree
            .blow(pace / 60.0 / pace::YEAR, 1.0 / 60.0);
        renderer.stream(gpu, &camera, shot.clearance, terra_render::TILES_PER_FRAME);
        renderer.render(gpu, &studio.view, size, &view);
        gpu.device
            .poll(PollType::wait_indefinitely())
            .expect("wait for frame");
        spent.push(started.elapsed().as_secs_f32() * 1e3);
        if frame % every == 0 {
            studio.save(gpu, &out.join(format!("{frame:04}.png")));
            renderer.read_timings(gpu);
            report(
                renderer,
                &format!("{frame:4} {:6.1} h", gone * pace / 3_600.0),
            );
        }
    }
    spent.sort_by(f32::total_cmp);
    let at = |q: f32| spent[((spent.len() - 1) as f32 * q) as usize];
    println!(
        "whole frame: median {:.2} ms · p95 {:.2} · p99 {:.2}",
        at(0.5),
        at(0.95),
        at(0.99)
    );
}
