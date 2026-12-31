// Photographs each plant from 64 directions into an atlas, once at startup.
//!include flora
@group(1) @binding(0) var<storage, read> kinds: array<Kind>;
@group(1) @binding(1) var<storage, read> vertices: array<Corner>;
@group(1) @binding(2) var leaf: texture_2d_array<f32>;
struct Draw { list: u32, kind: u32, cascade: u32, spare: u32 };
@group(2) @binding(0) var<uniform> draw: Draw;
struct Corner { at: vec3f, u: f32, normal: vec3f, v: f32, skin: f32, open: f32, sway: f32, luck: f32 };

struct Bit {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) uv: vec2f,
    @location(2) @interpolate(flat) skin: u32,
    @location(3) open: f32,
    @location(4) luck: f32,
};
struct Shot { @location(0) color: vec4f, @location(1) normal: vec4f };

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Bit {
    let v = vertices[i];
    let k = kinds[draw.kind];
    let cell = vec2f(f32(n % 8u), f32(n / 8u));
    let l = lens(cell);
    let p = (v.at - vec3f(0.0, k.height * 0.5, 0.0)) / k.reach;
    let q = vec2f(dot(p, l.right), dot(p, l.up)) * 0.995;
    let uv = (cell + vec2f(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5)) / VIEWS;
    return Bit(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, dot(p, l.d) * 0.5 + 0.5, 1.0), v.normal, vec2f(v.u, v.v), u32(v.skin), v.open, v.luck);
}

@fragment
fn fragment(in: Bit) -> Shot {
    let bark = textureSample(materials, repeat, in.uv, BARK_LAYER).a;
    var t = textureSample(leaf, repeat, in.uv, min(in.skin, 2u));
    if (in.skin >= 3u) { t.r = bark; }
    if (in.skin < 3u && t.g < 0.42) { discard; }
    // The paint spans 0.25 to 1.5 of the leaf colour; luck shifts it as `varied` does.
    let tone = select(t.r, ((0.25 + 1.25 * t.r) * mix(0.80, 1.22, in.luck) - 0.25) / 1.25, in.skin < 3u);
    return Shot(vec4f(tone, select(0.0, 1.0, in.skin < 3u), in.open, 1.0), vec4f(normalize(in.normal) * 0.5 + 0.5, 1.0));
}
