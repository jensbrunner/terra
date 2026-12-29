//! Terra: simulate a planet, then explore it from orbit to the ground.

mod app;
mod bake;
mod camera;
mod check;
mod clock;
mod clouds;
mod constants;
mod ear;
mod film;
mod flora;
mod gpu;
mod ice;
mod image;
mod journey;
mod land;
mod life;
mod massif;
mod materials;
mod ocean;
mod pace;
mod pilot;
mod planet;
mod plants;
mod render;
mod rivers;
#[cfg(test)]
mod shader_check;
mod shots;
mod sound;
mod ui;
mod worker;
mod world;

use std::path::PathBuf;

const HELP: &str = "\
terra                 explore (Tab opens the panel)
terra shots           fixed views to build/look/now   [--only a,b] [--at site,east,north,up,heading,pitch,sun,azimuth] [--clear]
                      at a time of year or in an ice age   [--season 0..1 from northern spring] [--chill degrees]
terra check         a life, a carved land and the views against those kept  [--keep]
terra flight          orbit to ground, with frame times, to build/look/flight
terra ages            one place as an ice age comes and goes   [--at …] [--years a,b,c]
terra walk            through a wood from trunk to trunk, to build/look/walk, and how close they let one come
terra sound           what the planet sounds like in seven places, to build/look/sound
terra panel           the interface, to build/look/panel.png
terra film            a planet changing, from orbit, to build/look/film   [--ages a,b,c] [--from lon,lat|peak] [--height m] [--pitch down] [--plates] [--still]
terra map | massif    debug pictures
terra sheet A B ...   lay pictures side by side       [--crop x,y,w,h] [--zoom n] [--columns n]

--seed N  --age MYR   which planet, and how long after it was first seen --size WxH  --scale S   picture size and shading scale
--out PATH            where to write     --frames N  --change SEED  --pace 0..1  --toggle FRAME  --height M  --keep   smoke tests of the window";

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
    let mut id = world::WorldId::default();
    if let Some(seed) = value("--seed") {
        id.seed = seed.parse().expect("--seed expects an integer");
    } else if args.is_empty()
        && let Some(seed) = life::last_watched()
    {
        id.seed = seed;
    }
    if let Some(age) = value("--age") {
        id.age_myr = age.parse().expect("--age expects millions of years");
    }
    if let Some(size) = value("--bake") {
        id.size = size.parse().expect("--bake expects texels per face");
    }
    let scale = value("--scale").map(|s| s.parse().expect("--scale expects a number"));
    let command = args.first().map_or("", String::as_str);
    if !matches!(
        command,
        "shots" | "check" | "ages" | "flight" | "walk" | "sound" | "panel" | "film" | "map"
    ) {
        app::run(app::Options {
            world: id,
            frames: value("--frames").map(|n| n.parse().expect("--frames expects a count")),
            change: value("--change").map(|s| s.parse().expect("--change expects a seed")),
            hand: value("--pace").map(|p| p.parse().expect("--pace expects 0 to 1")),
            toggle: value("--toggle").map(|n| n.parse().expect("--toggle expects a frame")),
            keep: args.iter().any(|a| a == "--keep"),
            height: value("--height").map(|m| m.parse().expect("--height expects metres")),
            scale,
        });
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
    let mut renderer = render::Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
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
        let reel = shots::Reel {
            ages,
            height: number("--height", 10.5e6),
            pitch: number("--pitch", 90.0),
            still: args.iter().any(|a| a == "--still"),
            peak: value("--from").is_some_and(|f| f == "peak"),
            from: [from[0], from[1]],
            plates,
            year,
        };
        shots::film(&gpu, &mut renderer, &life, &out, size, &reel);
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
        let bake = &renderer.tiles.planet.bake;
        let numbers: Vec<f64> = value("--window")
            .map_or("0,0,360", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--window expects lon,lat,span"))
            .collect();
        let out = PathBuf::from(value("--out").map_or("build/look/map.png", String::as_str));
        image::debug_map(
            bake,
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
