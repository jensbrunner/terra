// The clouds around the eye, stored: three nested boxes that slide along with it, one above the other in
// each texture. They lie on a flat map that moves with the wind; height is height above the sea.
//!include scene
//!include constants
//!include skin

struct Box {
    cell: f32, rise: f32,            // metres across and up one voxel
    first: f32, tall: f32,           // its lowest layer in the texture, and how many it has
    eye: vec2f,                      // where the eye is in it, 0..1; it wraps
    low: vec2f, high: vec2f,         // what of it is filled, metres from the eye
    spare: vec2f,
};
struct Volumes {
    east: vec3f, rounds: u32,
    north: vec3f, axis: f32,         // the eye along `up`, metres from the planet's centre
    up: vec3f, altitude: f32,
    map: vec2f, bodies: u32, slice: u32,
    boxes: array<Box, 3>,
};

const FLOOR: f32 = 1200.0;           // of the boxes, metres above the sea
const LAYERS: f32 = 224.0;           // of all boxes together
const GLOW_LAYERS: f32 = 32.0;       // of each box in the grids of light

const BRICK: f32 = 4.0;              // voxels along an edge of the cells that tell rays where it is clear

fn wide(b: u32) -> f32 { return volumes.boxes[b].cell * 512.0; }
fn high(b: u32) -> f32 { return volumes.boxes[b].rise * volumes.boxes[b].tall; }

// Metres from the eye on the map, for the middle of cell `i` of `n` along an edge.
fn from_eye(i: vec2<u32>, n: f32, b: u32) -> vec2f {
    let at = (vec2f(i) + 0.5) / n - volumes.boxes[b].eye;
    return (at - round(at)) * wide(b);
}

// How far within its edge a box ends, as a share of its width. Spread pixel by pixel between two boxes, which hold
// the same clouds; in waves around the last, where others follow.
fn seam(d: vec2f, b: u32, dither: f32) -> f32 {
    if (b < 2u) { return 0.004 + 0.06 * dither; }
    return 0.035 + 0.015 * (sin(d.x / 2900.0) + sin(d.y / 2300.0 + d.x / 7000.0));
}

// The finest box that knows this place, 3 for none. `dither` spreads the seams.
fn box_of(d: vec2f, h: f32, dither: f32) -> u32 {
    for (var b = 0u; b < 3u; b++) {
        let v = volumes.boxes[b];
        let inside = min(d - v.low, v.high - d);
        if (min(inside.x, inside.y) > wide(b) * seam(d, b, dither) && h < FLOOR + high(b) * (1.0 - 0.08 * dither)) { return b; }
    }
    return 3u;
}

fn wrapped(d: vec2f, b: u32) -> vec2f { return volumes.boxes[b].eye + d / wide(b); }
