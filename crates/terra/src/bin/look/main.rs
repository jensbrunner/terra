//! Looking at the planet without a window: the pictures and measurements the work is judged by.

mod check;
mod image;
mod shots;

use std::path::PathBuf;

use terra::{pace, sound};
use terra_render::{Renderer, gpu, massif};
use terra_world::{life, store::LandId};

const HELP: &str = "\
look runs without a window: cargo run --release --bin look -- <command>

look shots           fixed views to build/look/now   [--only a,b] [--at site,east,north,up,heading,pitch,sun,azimuth] [--clear]
                      at a time of year or in an ice age   [--season 0..1 from northern spring] [--chill degrees]
look check           a life, a carved land and the views against those kept  [--keep]
look flight            orbit to ground, with frame times, to build/look/flight
look ages            one place as an ice age comes and goes   [--at …] [--years a,b,c]
look walk            through a wood from trunk to trunk, to build/look/walk, and how close they let one come
look sound           what the planet sounds like in seven places, to build/look/sound
look panel           the interface, to build/look/panel.png
look film            a planet changing, from orbit, to build/look/film   [--ages a,b,c] [--from lon,lat|peak] [--height m] [--pitch down] [--plates] [--still]
look map | massif    debug pictures
look sheet A B ...   lay pictures side by side       [--crop x,y,w,h] [--zoom n] [--columns n]

--seed N  --age MYR   which planet, and how long after it was first seen --size WxH  --scale S   picture size and shading scale
--out PATH            where to write";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return;
    }
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    if args.first().is_some_and(|a| a == "sheet") {
        let paths: Vec<&std::path::Path> = args[1..]
            .iter()
            .take_while(|a| !a.starts_with("--"))
            .map(std::path::Path::new)
            .collect();
        let crop: Vec<u32> = value("--crop")
            .map_or("0,0,0,0", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--crop expects x,y,w,h"))
            .collect();
        let number = |name, default| value(name).map_or(default, |v| v.parse().expect("number"));
        let out = PathBuf::from(value("--out").map_or("build/look/sheet.png", String::as_str));
        image::sheet(
            &paths,
            [crop[0], crop[1], crop[2], crop[3]],
            number("--zoom", 1),
            number("--columns", 2) as usize,
            &out,
        )
        .expect("write sheet");
        return;
    }
    if args.first().is_some_and(|a| a == "massif") {
        massif::picture(std::path::Path::new("build/look/massif.png"));
        return;
    }
    let mut id = LandId::default();
    if let Some(seed) = value("--seed") {
        id.seed = seed.parse().expect("--seed expects an integer");
    }
    if let Some(age) = value("--age") {
        id.age_myr = age.parse().expect("--age expects millions of years");
    }
    if let Some(size) = value("--bake") {
        id.size = size.parse().expect("--bake expects texels per face");
    }
    let scale: Option<f32> = value("--scale").map(|s| s.parse().expect("--scale expects a number"));
    let command = args.first().map_or("", String::as_str);
    if !matches!(
        command,
        "shots" | "check" | "ages" | "flight" | "walk" | "sound" | "panel" | "film" | "map"
    ) {
        println!("{HELP}");
        return;
    }
    let size = value("--size").map_or([1920, 1080], |s| {
        let (w, h) = s.split_once('x').expect("--size expects WIDTHxHEIGHT");
        [w.parse().expect("width"), h.parse().expect("height")]
    });
    let folder = if command == "walk" {
        "build/look/walk"
    } else if command == "flight" {
        "build/look/flight"
    } else {
        "build/look/now"
    };
    let out = PathBuf::from(value("--out").map_or(folder, String::as_str));
    if command == "sound" {
        sound::record(std::path::Path::new("build/look/sound")).expect("write sounds");
        return;
    }
    let gpu = gpu::Gpu::new(&gpu::instance(), None);
    println!("{}", gpu.adapter.get_info().name);
    let mut renderer = Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    // Share of the year since the northern spring, and the cold of an ice age.
    let mut year = [0.0_f32; 3];
    if let Some(season) = value("--season") {
        let [summer, autumn] = pace::year(season.parse().expect("--season expects 0 to 1"));
        (year[0], year[1]) = (summer as f32, autumn as f32);
    }
    if let Some(chill) = value("--chill") {
        year[2] = chill.parse().expect("--chill expects degrees");
    }
    if command == "film" {
        let ages: Vec<f64> = value("--ages")
            .map_or(
                "0,50,100,200,300,400,600,800,1000,1200,1500,1800",
                String::as_str,
            )
            .split(',')
            .map(|n| n.parse().expect("--ages expects millions of years"))
            .collect();
        let life = life::Life::open(id.seed, false);
        let plates = args.iter().any(|a| a == "--plates");
        let out = PathBuf::from(value("--out").map_or("build/look/film", String::as_str));
        let from: Vec<f64> = value("--from")
            .filter(|f| f.as_str() != "peak")
            .map_or("35,20", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--from expects longitude,latitude"))
            .collect();
        let number =
            |name: &str, default: f64| value(name).map_or(default, |v| v.parse().expect("number"));
        let held = shots::Held {
            ages,
            height: number("--height", 10.5e6),
            pitch: number("--pitch", 90.0),
            still: args.iter().any(|a| a == "--still"),
            peak: value("--from").is_some_and(|f| f == "peak"),
            from: [from[0], from[1]],
            plates,
            year,
        };
        shots::film(&gpu, &mut renderer, &life, &out, size, &held);
        return;
    }
    if command == "check" {
        let keep = args.iter().any(|a| a == "--keep");
        let same = check::run(&gpu, &mut renderer, keep).expect("check");
        std::process::exit(i32::from(!same));
    }
    let land = shots::land(
        &gpu,
        &mut renderer,
        id,
        args.iter().any(|a| a == "--rebake"),
    );
    if command == "map" {
        let maps = &renderer.tiles.tree.maps;
        let numbers: Vec<f64> = value("--window")
            .map_or("0,0,360", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--window expects lon,lat,span"))
            .collect();
        let out = PathBuf::from(value("--out").map_or("build/look/map.png", String::as_str));
        image::debug_map(
            maps,
            &out,
            glam::DVec2::new(numbers[0], numbers[1]),
            numbers[2],
            2000,
        )
        .expect("write map");
        return;
    }
    if command == "ages" {
        let years: Vec<f64> = value("--years")
            .map_or("0,30000,60000,80000,100000", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--years expects years"))
            .collect();
        let at = value("--at").map_or("glacier,0,-22000,4000,0,-18,30,100", String::as_str);
        shots::ages(
            &gpu,
            &mut renderer,
            &out,
            size,
            land,
            &shots::Shot::free(at),
            &years,
        );
        return;
    }
    if command == "panel" {
        let path = std::path::Path::new("build/look/panel.png");
        shots::panel(&gpu, &mut renderer, id, size, path);
    } else if command == "walk" {
        shots::walk(&gpu, &mut renderer, &out, size);
    } else if command == "flight" {
        shots::flight(&gpu, &mut renderer, &out, size, scale.unwrap_or(1.0));
    } else {
        let wanted = match value("--at") {
            Some(text) => vec![shots::Shot::free(text)],
            None => shots::Shot::fixed(value("--only").map(String::as_str)),
        };
        shots::run(
            &gpu,
            &mut renderer,
            &out,
            size,
            &wanted,
            scale.unwrap_or(1.0),
            args.iter().any(|a| a == "--clear"),
            year,
        );
    }
}
