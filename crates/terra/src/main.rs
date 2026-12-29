//! Terra: simulate a planet, then explore it from orbit to the ground.

mod app;
mod bake;
mod camera;
mod chronicle;
mod clouds;
mod ear;
mod film;
mod flora;
mod gpu;
mod image;
mod massif;
mod materials;
mod ocean;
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
mod world;

use std::path::PathBuf;

const HELP: &str = "\
terra                 explore (Tab opens the panel)
terra shots           fixed views to build/look/now   [--only a,b] [--at site,east,north,up,heading,pitch,sun,azimuth] [--clear]
terra flight          orbit to ground, with frame times, to build/look/flight
terra walk            through a wood from trunk to trunk, to build/look/walk, and how close they let one come
terra sound           what the planet sounds like in seven places, to build/look/sound
terra panel           the interface, to build/look/panel.png
terra film            a planet's life from orbit, to build/look/film   [--ages a,b,c] [--from lon,lat] [--plates]
terra map | massif    debug pictures
terra sheet A B ...   lay pictures side by side       [--crop x,y,w,h] [--zoom n] [--columns n]

--seed N  --age MYR   which planet, when --size WxH  --scale S   picture size and shading scale
--out PATH            where to write     --frames N  --change SEED   smoke tests of the window";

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
        "shots" | "flight" | "walk" | "sound" | "panel" | "film" | "map"
    ) {
        app::run(app::Options {
            world: id,
            aged: value("--age").is_some(),
            frames: value("--frames").map(|n| n.parse().expect("--frames expects a count")),
            change: value("--change").map(|s| s.parse().expect("--change expects a seed")),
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
    if command == "film" {
        let ages: Vec<f32> = value("--ages")
            .map_or(
                "20,70,130,200,500,1200,2200,3200,4100,4300,4567,4900",
                String::as_str,
            )
            .split(',')
            .map(|n| n.parse().expect("--ages expects millions of years"))
            .collect();
        let last = ages.iter().copied().fold(0.0, f32::max);
        let chronicle = chronicle::Chronicle::open(id.seed, last + 4.0);
        let plates = args.iter().any(|a| a == "--plates");
        let out = PathBuf::from(value("--out").map_or("build/look/film", String::as_str));
        let from: Vec<f64> = value("--from")
            .map_or("35,20", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--from expects longitude,latitude"))
            .collect();
        let reel = shots::Reel {
            ages,
            from: [from[0], from[1]],
            plates,
        };
        shots::film(&gpu, &mut renderer, &chronicle, &out, size, &reel);
        return;
    }
    let chronicle = chronicle::Chronicle::open(id.seed, id.age_myr as f32 + 4.0);
    shots::land(
        &gpu,
        &mut renderer,
        &chronicle,
        id,
        args.iter().any(|a| a == "--rebake"),
    );
    if command == "map" {
        let bake = &renderer.planet.bake;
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
    let now = id.age_myr as f32;
    if command == "panel" {
        let path = std::path::Path::new("build/look/panel.png");
        shots::panel(&gpu, &mut renderer, &chronicle, id, size, path);
    } else if command == "walk" {
        shots::walk(&gpu, &mut renderer, &out, size, now);
    } else if command == "flight" {
        shots::flight(&gpu, &mut renderer, &out, size, scale.unwrap_or(1.0), now);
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
            now,
            args.iter().any(|a| a == "--clear"),
        );
    }
}
