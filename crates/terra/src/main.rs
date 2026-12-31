//! Terra: simulate a planet, then explore it from orbit to the ground.

use terra::app;
use terra_world::{life, region::Region, store::LandId};

const HELP: &str = "\
terra                 explore (Tab opens the panel)
--seed N  --age MYR   which planet, and how long after it was first seen
--scale S             shading scale
--region NAME         start over country worn down by water, made before with `look region --site NAME`: a trial
--frames N  --change SEED  --pace 0..1  --toggle FRAME  --height M  --keep   smoke tests of the window

Pictures and measurements are made by the second program: cargo run --release --bin look -- --help";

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
    let mut id = LandId::default();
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
    app::run(app::Options {
        world: id,
        frames: value("--frames").map(|n| n.parse().expect("--frames expects a count")),
        change: value("--change").map(|s| s.parse().expect("--change expects a seed")),
        hand: value("--pace").map(|p| p.parse().expect("--pace expects 0 to 1")),
        toggle: value("--toggle").map(|n| n.parse().expect("--toggle expects a frame")),
        keep: args.iter().any(|a| a == "--keep"),
        height: value("--height").map(|m| m.parse().expect("--height expects metres")),
        region: value("--region").map(|name| {
            Region::read(&Region::path(name))
                .unwrap_or_else(|e| panic!("no region {name} yet ({e}); make it with look region"))
        }),
        scale: value("--scale").map(|s| s.parse().expect("--scale expects a number")),
    });
}
