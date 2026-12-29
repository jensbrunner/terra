//! The numbers that Rust and the shaders both go by, written once here and handed to the shaders
//! as `//!include constants`.

use terra_core::{PLANET_RADIUS_M, climate, sphere::GUTTER};

use crate::{clouds, flora, massif, ocean, planet};

pub fn wgsl() -> String {
    let float = |name, v: f64| format!("const {name}: f32 = {v:?};\n");
    let int = |name, v: usize| format!("const {name}: i32 = {v};\n");
    let count = |name, v: u64| format!("const {name}: u32 = {v}u;\n");
    [
        float("RADIUS", PLANET_RADIUS_M),
        float("QUARTER_PI", std::f64::consts::FRAC_PI_4),
        float("LAPSE", f64::from(climate::LAPSE)),
        int("GUTTER", GUTTER),
        count("OCTAVES", planet::OCTAVES as u64),
        float("COARSEST", planet::COARSEST),
        float("MASSIF", massif::SIZE as f64),
        float("MASSIF_CELL", f64::from(massif::CELL_M)),
        float("CLOUD_PERIOD", clouds::PERIOD_M),
        float("PLANTED", flora::LAYERS[0].1),
        count("PER_GROVE", flora::PER_GROVE),
        count("LIST", flora::LIST),
        count("MESHES", u64::from(flora::MESHES)),
        count("CARDS", u64::from(flora::CARDS)),
        int("SIDE", ocean::SIDE as usize),
        count("PER_SHEET", ocean::WAVES as u64),
    ]
    .concat()
}
