// Plants and stones: records shared by planting, culling and drawing.
//!include scene
//!include noise

const PER_GROVE: u32 = 4096u;
const LIST: u32 = 131072u;           // most instances one draw can show
const MESHES: u32 = 8u;
const CARDS: u32 = 5u;               // the first kinds also exist as impostors
const GRASS: u32 = 7u;
const VIEWS: f32 = 8.0;              // impostor views along each side of the atlas

struct Kind {
    height: f32, reach: f32,         // model height, radius of its bounding ball
    near: f32, range: f32,           // mesh until `near`, nothing beyond `range`, metres
};

// Offset from the tile centre in metres; w packs kind, size, turn and colour.
struct Plant { at: vec3f, look: u32 };
struct Grove { center: vec3f, slot: u32 };

fn pack(kind: u32, size: f32, turn: f32, color: vec3f) -> u32 {
    // Colour keeps its square root, which spends bits where eyes see them.
    let c = vec3<u32>(sqrt(clamp(color, vec3f(0.0), vec3f(1.0))) * vec3f(31.0, 63.0, 31.0) + 0.5);
    return kind | u32(clamp(size / 2.0, 0.0, 1.0) * 63.0) << 4u | u32(turn * 63.99) << 10u
        | c.x << 16u | c.y << 21u | c.z << 27u;
}
fn kind_of(look: u32) -> u32 { return look & 15u; }
fn size_of(look: u32) -> f32 { return f32((look >> 4u) & 63u) / 63.0 * 2.0; }
fn turn_of(look: u32) -> f32 { return f32((look >> 10u) & 63u) / 64.0 * 6.2831853; }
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
