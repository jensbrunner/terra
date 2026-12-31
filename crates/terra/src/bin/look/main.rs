//! Looking at the planet without a window: the pictures and measurements the work is judged by.

mod check;
mod image;
mod land;
mod shots;

use std::{fmt::Debug, path::PathBuf, str::FromStr};

use glam::DVec2;
use terra::{pace, sound};
use terra_render::{Renderer, gpu, massif};
use terra_world::{life::Life, region, store::LandId};

const HELP: &str = "\
look runs without a window: cargo run --release --bin look -- <command>

look shots           fixed views to build/look/now   [--only a,b] [--at site,east,north,up,heading,pitch,sun,azimuth] [--clear]
                      at a time of year or in an ice age   [--season 0..1 from northern spring] [--chill degrees]
look clouds          a sky from all sides and what it costs, to build/look/clouds   [--only a,b]
look weather         weeks of weather as flat maps and numbers, to build/look/weather   [--days n] [--every days] [--plain: no pictures]
look hours           time passing over one place, to build/look/hours   [--at …] [--pace seconds a second] [--frames n] [--every n]
look check           a life, a carved land and the views against those kept  [--keep]
look flight            orbit to ground, with frame times, to build/look/flight
look ages            one place as an ice age comes and goes   [--at …] [--years a,b,c]
look walk            through a wood from trunk to trunk, to build/look/walk, and how close they let one come
look walls           search the land for torn ground, and photograph the worst, to build/look/walls   [--show n] [--skip n]
look sound           what the planet sounds like in seven places, to build/look/sound
look panel           the interface, to build/look/panel.png
look film            a planet changing, from orbit, to build/look/film   [--ages a,b,c] [--from lon,lat|peak] [--height m] [--pitch down] [--plates] [--still]
look land            the living land over time: cost, health and steadiness, to build/look/land   [--until myr] [--every moments]
look map | massif | meander   debug pictures             [--window lon,lat,span]
look region          wear down the country around a site by running water, with a map of it: a trial   [--site forest] [--draft cells]
look sheet A B ...   lay pictures side by side       [--crop x,y,w,h] [--zoom n] [--columns n]

--seed N  --age MYR   which planet, and how long after it was first seen --size WxH  --scale S   picture size and shading scale
--region NAME         with the region `look region` made around that site laid over the land
--out PATH            where to write";

struct Args(Vec<String>);

impl Args {
    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }

    /// What follows `name`.
    fn value(&self, name: &str) -> Option<&str> {
        let at = self.0.iter().position(|a| a == name)?;
        self.0.get(at + 1).map(String::as_str)
    }

    fn number<T: FromStr<Err: Debug>>(&self, name: &str, default: T) -> T {
        self.value(name).map_or(default, |v| parse(name, v))
    }

    /// The comma-separated numbers after `name`, or after its `default`.
    fn list<T: FromStr<Err: Debug>>(&self, name: &str, default: &str) -> Vec<T> {
        let text = self.value(name).unwrap_or(default);
        text.split(',').map(|v| parse(name, v)).collect()
    }

    fn out(&self, default: &str) -> PathBuf {
        PathBuf::from(self.value("--out").unwrap_or(default))
    }
}

fn parse<T: FromStr<Err: Debug>>(name: &str, text: &str) -> T {
    text.parse()
        .unwrap_or_else(|e| panic!("{name} cannot take {text}: {e:?}"))
}

fn main() {
    let args = Args(std::env::args().skip(1).collect());
    let command = args.0.first().map_or("", String::as_str);
    if args.has("--help") || args.has("-h") {
        println!("{HELP}");
        return;
    }
    match command {
        "sheet" => return sheet(&args),
        "meander" => return image::meander("build/look/meander.png".as_ref()),
        "massif" => return massif::pictures("build/look".as_ref()),
        "sound" => return sound::record("build/look/sound".as_ref()).expect("write sounds"),
        "shots" | "weather" | "hours" | "clouds" | "walls" | "check" | "ages" | "flight"
        | "region" | "walk" | "panel" | "film" | "map" | "land" => {}
        _ => return println!("{HELP}"),
    }
    let mut id = LandId::default();
    id.seed = args.number("--seed", id.seed);
    id.age_myr = args.number("--age", id.age_myr);
    id.size = args.number("--bake", id.size);
    let size = args.value("--size").map_or([1920, 1080], |s| {
        let (w, h) = s.split_once('x').expect("--size expects WIDTHxHEIGHT");
        [parse("--size", w), parse("--size", h)]
    });
    // Share of the year since the northern spring, and the cold of an ice age.
    let mut year = [0.0, 0.0, args.number("--chill", 0.0_f32)];
    if args.has("--season") {
        let [summer, autumn] = pace::year(args.number("--season", 0.0));
        (year[0], year[1]) = (summer as f32, autumn as f32);
    }
    let gpu = gpu::Gpu::new(&gpu::instance(), None);
    println!("{}", gpu.adapter.get_info().name);
    let renderer = &mut Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.await_clouds();
    match command {
        "film" => return film(&args, &gpu, renderer, id.seed, size, year),
        "land" => {
            let out = args.out("build/look/land");
            let (until, every) = (args.number("--until", 100.0), args.number("--every", 5));
            return land::run(&gpu, renderer, id.seed, until, every, &out).expect("write maps");
        }
        "check" => {
            let same = check::run(&gpu, renderer, args.has("--keep")).expect("check");
            std::process::exit(i32::from(!same));
        }
        _ => {}
    }
    if let Some(name) = args.value("--region") {
        let region = region::Region::read(&region::Region::path(name))
            .unwrap_or_else(|e| panic!("no region {name} yet ({e}): look region --site {name}"));
        renderer.lay(&gpu, Some(&region));
    }
    let land = shots::land(&gpu, renderer, id, args.has("--rebake"));
    match command {
        "region" => {
            let site = args.value("--site").unwrap_or("forest");
            let side = args.number("--draft", region::SIDE);
            shots::region(renderer, site, side, id.seed);
        }
        "map" => {
            let window: Vec<f64> = args.list("--window", "0,0,360");
            image::debug_map(
                &renderer.tiles.tree.maps,
                &args.out("build/look/map.png"),
                DVec2::new(window[0], window[1]),
                window[2],
                2000,
            )
            .expect("write map");
        }
        "ages" => {
            let years = args.list("--years", "0,30000,60000,80000,100000");
            let at = args
                .value("--at")
                .unwrap_or("glacier,0,-22000,4000,0,-18,30,100");
            let shot = shots::Shot::free(at);
            let out = args.out("build/look/now");
            shots::ages(&gpu, renderer, &out, size, land, &shot, &years);
        }
        "clouds" => {
            let out = args.out("build/look/clouds");
            shots::clouds(&gpu, renderer, &out, size, args.value("--only"));
        }
        "hours" => {
            let at = args.value("--at").unwrap_or("temperate,0,0,3000,0,0,40,60");
            shots::hours(
                &gpu,
                renderer,
                &args.out("build/look/hours"),
                size,
                &shots::Shot::free(at),
                args.number("--pace", 3_600.0),
                args.number("--frames", 600),
                args.number("--every", 120),
            );
        }
        "weather" => {
            let out = args.out("build/look/weather");
            let (days, every) = (args.number("--days", 8.0), args.number("--every", 0.5));
            shots::weather(&gpu, renderer, &out, days, every, !args.has("--plain"));
        }
        "panel" => shots::panel(&gpu, renderer, id, size, "build/look/panel.png".as_ref()),
        "walls" => {
            let out = args.out("build/look/walls");
            let which = [args.number("--skip", 0), args.number("--show", 6)];
            shots::walls(&gpu, renderer, &out, size, which);
        }
        "walk" => shots::walk(&gpu, renderer, &args.out("build/look/walk"), size),
        "flight" => {
            let out = args.out("build/look/flight");
            shots::flight(&gpu, renderer, &out, size, args.number("--scale", 1.0));
        }
        _ => {
            let wanted = match args.value("--at") {
                Some(text) => shots::Shot::several(text),
                None => shots::Shot::fixed(args.value("--only")),
            };
            shots::run(
                &gpu,
                renderer,
                &args.out("build/look/now"),
                size,
                &wanted,
                args.number("--scale", 1.0),
                args.has("--clear"),
                year,
            );
        }
    }
}

fn sheet(args: &Args) {
    let paths: Vec<&std::path::Path> = args.0[1..]
        .iter()
        .take_while(|a| !a.starts_with("--"))
        .map(std::path::Path::new)
        .collect();
    let crop: Vec<u32> = args.list("--crop", "0,0,0,0");
    image::sheet(
        &paths,
        [crop[0], crop[1], crop[2], crop[3]],
        args.number("--zoom", 1),
        args.number("--columns", 2),
        &args.out("build/look/sheet.png"),
    )
    .expect("write sheet");
}

fn film(
    args: &Args,
    gpu: &gpu::Gpu,
    renderer: &mut Renderer,
    seed: i32,
    size: [u32; 2],
    year: [f32; 3],
) {
    let peak = args.value("--from") == Some("peak");
    let from: Vec<f64> = if peak {
        vec![0.0, 0.0]
    } else {
        args.list("--from", "35,20")
    };
    let held = shots::Held {
        ages: args.list("--ages", "0,50,100,200,300,400,600,800,1000,1200,1500,1800"),
        height: args.number("--height", 10.5e6),
        pitch: args.number("--pitch", 90.0),
        still: args.has("--still"),
        peak,
        from: [from[0], from[1]],
        plates: args.has("--plates"),
        year,
    };
    let life = Life::open(seed, false);
    shots::film(
        gpu,
        renderer,
        &life,
        &args.out("build/look/film"),
        size,
        &held,
    );
}
