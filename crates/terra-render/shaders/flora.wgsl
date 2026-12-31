//!include constants
// Plants and stones: records shared by planting, culling and drawing.
//!include scene
//!include noise

// The kinds, in the order of `plants::models`. Trees come first: see planting.wgsl. The first CARDS
// kinds also exist as impostors.
const THORN: u32 = 2u;
const BEECH: u32 = 3u;
const BUSH: u32 = 6u;
const FERN: u32 = 7u;
const LOG: u32 = 8u;                 // small ones are fallen branches
const BOULDER: u32 = 9u;
const SLAB: u32 = 10u;               // great angular blocks
const HAY: u32 = 11u;                // tall grass in seed
const GRASS: u32 = 12u;
const SHADED: u32 = MESHES - 2u;     // kinds that throw a shadow: all but the last two
const BARK_LAYER: u32 = 8u;           // of the materials
const VIEWS: f32 = 8.0;              // impostor views along each side of the atlas

struct Kind {
    height: f32, reach: f32,         // model height, radius of its bounding ball
    close: f32, near: f32,           // fine mesh until `close`, plain mesh until `near`, metres
    range: f32,                      // nothing beyond
};

// Offset from the tile centre in metres; w packs kind, size, turn and colour.
struct Plant { at: vec3f, look: u32 };
struct Grove { center: vec3f, slot: u32 };

// An entry of a draw list: candidate (12 bits), grove (11), and which share of its pixels it draws (8).
// Two entries of one plant with the same share, one of them `rest`, fill each other's gaps.
fn named(id: vec2<u32>, share: f32, rest: bool) -> u32 {
    return u32(clamp(share, 0.0, 1.0) * 255.0 + 0.5) << 24u | select(0u, 1u << 23u, rest) | id.y << 12u | id.x;
}
struct Name { spot: u32, grove: u32, share: f32 };
fn name_of(entry: u32) -> Name {
    let share = f32(entry >> 24u) / 255.0;
    return Name(entry & 4095u, (entry >> 12u) & 2047u, select(share, share - 1.0, (entry & (1u << 23u)) != 0u));
}
// Whether a pixel belongs to the share; negative shares are the rest of another.
fn mine(share: f32, dither: f32) -> bool {
    if (share < 0.0) { return dither >= share + 1.0; }
    return dither < share || share >= 1.0;
}

fn pack(kind: u32, size: f32, turn: f32, color: vec3f) -> u32 {
    // Colour keeps its square root, which spends bits where eyes see them.
    let c = vec3<u32>(sqrt(clamp(color, vec3f(0.0), vec3f(1.0))) * vec3f(31.0, 63.0, 31.0) + 0.5);
    return kind | u32(clamp(size / 2.0, 0.0, 1.0) * 63.0) << 4u | u32(turn * 63.99) << 10u
        | c.x << 16u | c.y << 21u | c.z << 27u;
}
fn kind_of(look: u32) -> u32 { return look & 15u; }
fn size_of(look: u32) -> f32 { return f32((look >> 4u) & 63u) / 63.0 * 2.0; }
fn turn_of(look: u32) -> f32 { return f32((look >> 10u) & 63u) / 64.0 * 6.2831853; }
// Which flower a tuft of grass bears, 0 for none; kept in the low bits of its turn.
fn bloom_of(look: u32) -> u32 { return (look >> 10u) & 7u; }
fn color_of(look: u32) -> vec3f {
    let c = vec3f(f32((look >> 16u) & 31u) / 31.0, f32((look >> 21u) & 63u) / 63.0, f32(look >> 27u) / 31.0);
    return c * c;
}

// Model axes in the world: x and z on the ground, y up.
fn stand(up: vec3f, turn: f32) -> mat3x3f {
    let x = normalize(cross(up, select(vec3f(1, 0, 0), vec3f(0, 0, 1), abs(up.z) < 0.8)));
    let z = cross(x, up);
    let c = cos(turn);
    let s = sin(turn);
    return mat3x3f(x * c + z * s, up, z * c - x * s);
}

// Hemisphere of directions to a square and back, for choosing impostor views.
fn hemi(d: vec3f) -> vec2f {
    let e = vec3f(d.x, max(d.y, 0.0), d.z);
    let p = e.xz / max(abs(e.x) + e.y + abs(e.z), 1e-5);
    return vec2f(p.x + p.y, p.x - p.y) * 0.5 + 0.5;
}
fn unhemi(uv: vec2f) -> vec3f {
    let e = uv * 2.0 - 1.0;
    let p = vec2f(e.x + e.y, e.x - e.y) * 0.5;
    return normalize(vec3f(p.x, 1.0 - abs(p.x) - abs(p.y), p.y));
}
struct Lens { d: vec3f, right: vec3f, up: vec3f };
fn lens(cell: vec2f) -> Lens {
    let d = unhemi(cell / (VIEWS - 1.0));
    let r = normalize(cross(select(vec3f(0, 1, 0), vec3f(1, 0, 0), d.y > 0.999), d));
    return Lens(d, r, cross(d, r));
}
