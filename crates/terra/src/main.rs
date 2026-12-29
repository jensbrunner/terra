//! Terra: simulate a planet, then explore it from orbit to the ground.

mod app;
mod bake;
mod camera;
mod clouds;
mod cube;
mod flora;
mod gpu;
mod image;
mod massif;
mod materials;
mod noise;
mod ocean;
mod pilot;
mod planet;
mod plants;
mod render;
mod rivers;
#[cfg(test)]
mod shader_check;
mod shots;
mod ui;
mod world;

use std::path::PathBuf;

const HELP: &str = "\
terra                 explore (Tab opens the panel)
terra shots           fixed views to build/look/now   [--only a,b] [--at site,east,north,up,heading,pitch,sun,azimuth]
terra flight          orbit to ground, with frame times, to build/look/flight
terra panel           the interface, to build/look/panel.png
terra map | massif    debug pictures
terra sheet A B ...   lay pictures side by side       [--crop x,y,w,h] [--zoom n] [--columns n]

--seed N  --age MYR   which world        --size WxH  --scale S   picture size and shading scale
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
    let bake = world::load(id, args.iter().any(|a| a == "--rebake"), &|step| {
        println!("{step}")
    })
    .expect("load world");
    if args.first().is_some_and(|a| a == "map") {
        let numbers: Vec<f64> = value("--window")
            .map_or("0,0,360", String::as_str)
            .split(',')
            .map(|n| n.parse().expect("--window expects lon,lat,span"))
            .collect();
        let out = PathBuf::from(value("--out").map_or("build/look/map.png", String::as_str));
        image::debug_map(
            &bake,
            &out,
            glam::DVec2::new(numbers[0], numbers[1]),
            numbers[2],
            2000,
        )
        .expect("write map");
        return;
    }
    let scale = value("--scale").map(|s| s.parse().expect("--scale expects a number"));
    let command = args.first().map_or("", String::as_str);
    if !matches!(command, "shots" | "flight" | "panel") {
        app::run(
            bake,
            app::Options {
                world: id,
                frames: value("--frames").map(|n| n.parse().expect("--frames expects a count")),
                change: value("--change").map(|s| s.parse().expect("--change expects a seed")),
                scale,
            },
        );
        return;
    }
    let size = value("--size").map_or([1920, 1080], |s| {
        let (w, h) = s.split_once('x').expect("--size expects WIDTHxHEIGHT");
        [w.parse().expect("width"), h.parse().expect("height")]
    });
    let folder = if command == "flight" {
        "build/look/flight"
    } else {
        "build/look/now"
    };
    let out = PathBuf::from(value("--out").map_or(folder, String::as_str));
    if command == "panel" {
        let gpu = gpu::Gpu::new(&gpu::instance(), None);
        let mut renderer = render::Renderer::new(&gpu, bake, wgpu::TextureFormat::Rgba8UnormSrgb);
        shots::panel(
            &gpu,
            &mut renderer,
            id,
            size,
            std::path::Path::new("build/look/panel.png"),
        );
        return;
    }
    let gpu = gpu::Gpu::new(&gpu::instance(), None);
    println!("{}", gpu.adapter.get_info().name);
    let mut renderer = render::Renderer::new(&gpu, bake, wgpu::TextureFormat::Rgba8UnormSrgb);
    if command == "flight" {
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
        );
    }
}
