//! The numbers that Rust and the shaders both go by, written once here and handed to the shaders
//! as `//!include constants`.

use terra_world::{PLANET_RADIUS_M, climate, sphere::GUTTER};

use crate::{air, clouds, flora, library, massif, ocean, shadows, tree, wear};

pub fn wgsl() -> String {
    let float = |name, v: f64| format!("const {name}: f32 = {v:?};\n");
    let int = |name, v: usize| format!("const {name}: i32 = {v};\n");
    let count = |name, v: u64| format!("const {name}: u32 = {v}u;\n");
    [
        float("RADIUS", PLANET_RADIUS_M),
        float("QUARTER_PI", std::f64::consts::FRAC_PI_4),
        float("LAPSE", f64::from(climate::LAPSE)),
        int("GUTTER", GUTTER),
        int("MAP_SIZE", terra_world::carve::SIZE),
        int("WORN_SIDE", wear::SIDE),
        int("WORN_KEPT", wear::KEPT),
        int("WORN_LAST", usize::from(wear::LAST)),
        int("AIR_CELLS", air::CELLS),
        count("OCTAVES", tree::OCTAVES as u64),
        float("COARSEST", tree::COARSEST),
        float("MASSIF", massif::SIZE as f64),
        float("MASSIF_CELL", f64::from(massif::CELL_M)),
        float("CLOUD_PERIOD", clouds::PERIOD_M),
        float("CELL", f64::from(library::CELL_M)),
        float("LIBRARY_EDGE", f64::from(library::EDGE_M)),
        float("LIBRARY_CELLS", f64::from(library::CELLS)),
        float("BODY_BASE", f64::from(library::BASE_M)),
        int("AGES", library::AGES.len()),
        int("SORTS", library::SORTS.len()),
        float("THICK", f64::from(library::THICK)),
        float("SPREAD", f64::from(library::SPREAD)),
        float("PLANTED", f64::from(flora::REACH[0][2])),
        count("PER_GROVE", flora::PER_GROVE),
        count("LIST", flora::LIST),
        count("MESHES", u64::from(flora::MESHES)),
        count("CARDS", u64::from(flora::CARDS)),
        count("CASCADES", shadows::CASCADES as u64),
        float("SHADOW_SIZE", f64::from(shadows::SIZE)),
        int("SIDE", ocean::SIDE as usize),
        count("PER_SHEET", ocean::WAVES as u64),
    ]
    .concat()
}
