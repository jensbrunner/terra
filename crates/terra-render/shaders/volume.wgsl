// The clouds around the eye, stored: four nested boxes that slide along with it, one above the other in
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
    map: vec2f, fade: f32,           // 1 where the boxes have nothing to show
    clock: f32,                      // seconds the clouds have lived
    boxes: array<Box, 4>,
};

const FLOOR: f32 = 1200.0;           // of the boxes, metres above the sea
const LAYERS: f32 = 256.0;           // of all boxes together
const LAST: u32 = 3u;                // the widest box
const GLOW_LAYERS: f32 = 32.0;       // of each box in the grids of light

const BRICK: f32 = 4.0;              // voxels along an edge of the cells that tell rays where it is clear

fn wide(b: u32) -> f32 { return volumes.boxes[b].cell * 512.0; }
fn high(b: u32) -> f32 { return volumes.boxes[b].rise * volumes.boxes[b].tall; }

// Metres from the eye on the map, for the middle of cell `i` of `n` along an edge.
fn from_eye(i: vec2<u32>, n: f32, b: u32) -> vec2f {
    let at = (vec2f(i) + 0.5) / n - volumes.boxes[b].eye;
    return (at - round(at)) * wide(b);
}

// How far within its edge a box ends, as a share of its width, spread pixel by pixel.
fn seam(b: u32, dither: f32) -> f32 { return select(0.004, 0.004 + 0.06 * dither, b < LAST); }

// The finest box that knows this place, one more than LAST for none. `dither` spreads the seams.
fn box_of(d: vec2f, h: f32, dither: f32) -> u32 {
    for (var b = 0u; b <= LAST; b++) {
        let v = volumes.boxes[b];
        let inside = min(d - v.low, v.high - d);
        if (min(inside.x, inside.y) > wide(b) * seam(b, dither) && h < FLOOR + high(b) * (1.0 - 0.08 * dither)) { return b; }
    }
    return LAST + 1u;
}

// The share of the sky that far clouds have taken over from single ones. In between, these shrink and those
// swell, so that none is cut.
const NEAR: f32 = 190000.0;          // metres from the eye
const FAR_OFF: f32 = 228000.0;
fn handed(d: vec2f) -> f32 { return max(volumes.fade, smoothstep(NEAR, FAR_OFF, length(d))); }

fn wrapped(d: vec2f, b: u32) -> vec2f { return volumes.boxes[b].eye + d / wide(b); }
