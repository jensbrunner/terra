// Air that rises, cools and turns to cloud, in a box: how a cloud body is grown.
// Two amounts survive both mixing and condensing, so only they are carried: the warmth air would have
// with all its cloud evaporated, and its water, vapour and cloud together. What is cloud follows from them.
//!include noise
//!include constants

@group(0) @binding(0) var a: texture_3d<f32>;            // velocity, m/s
@group(0) @binding(1) var b: texture_3d<f32>;            // x: warmth above the still air, K; y: water, g/kg
@group(0) @binding(2) var c: texture_3d<f32>;            // pressure, or what a step needs besides
@group(0) @binding(3) var around: sampler;               // wraps sideways, not upward
@group(0) @binding(4) var<uniform> now: vec4f;           // x: seconds since the ground began to warm, y: when that ends, z: which cloud
@group(0) @binding(5) var x: texture_storage_3d<rgba32float, write>;
@group(0) @binding(6) var y: texture_storage_3d<rgba32float, write>;
@group(0) @binding(7) var z: texture_storage_3d<r32float, write>;

const STEP: f32 = 2.5;               // seconds
const BASE: f32 = 650.0;             // where the still air first allows cloud, metres above the box

fn size_() -> vec3f { return vec3f(textureDimensions(a)); }
fn middle(id: vec3<u32>) -> vec3f { return vec3f(id) + 0.5; }
fn cell(p: vec3<i32>) -> vec3<i32> {
    let n = vec3<i32>(textureDimensions(a));
    return vec3((p.xy + n.xy) % n.xy, clamp(p.z, 0, n.z - 1));
}

// The still air: well mixed below the clouds, then ever warmer and drier, under a lid.
fn still_warmth(h: f32) -> f32 {
    return 300.0 + 0.0044 * max(h - BASE, 0.0) + 0.009 * max(h - 3250.0, 0.0);
}
fn exner(h: f32) -> f32 { return pow(1.0 - h * 2.2557e-5, 5.25588 * 0.2857); }
// Vapour air can hold, g/kg.
fn holds(kelvin: f32, h: f32) -> f32 {
    let t = kelvin - 273.15;
    let e = 6.112 * exp(17.67 * t / (t + 243.5));
    return 622.0 * e / (1000.0 * pow(1.0 - h * 2.2557e-5, 5.25588) - e);
}
// Clouds that stood here before have left the air moist about the middle; `at` is metres from it.
fn still_water(h: f32, at: vec2f) -> f32 {
    let wide = at / vec2f(1350.0, 1100.0);
    let damp = 0.15 * exp(-pow(dot(wide, wide), 2.0)) * (1.0 - smoothstep(BASE + 200.0, BASE + 1500.0, h));
    let dry = mix(0.80, 0.62, clamp((h - BASE) / 2600.0, 0.0, 1.0)) + damp;
    return min(15.9, holds(still_warmth(h) * exner(h), h) * dry + 3.0 * (1.0 - smoothstep(BASE - 100.0, BASE + 300.0, h)));
}

// Cloud water, g/kg, and the warmth its condensing adds, K.
fn cloud_in(warm: f32, water: f32, h: f32) -> vec2f {
    let e = exner(h);
    let heat = 2.49 / e;
    var q = 0.0;
    for (var i = 0; i < 4; i++) {
        let t = (still_warmth(h) + warm + heat * q) * e;
        let s = holds(t, h);
        let slope = 1.0 + s * 17.67 * 243.5 / pow(t - 273.15 + 243.5, 2.0) * 2.49;
        q = max(q + (water - s - q) / slope, 0.0);
    }
    return vec2f(q, heat * q);
}

fn from_middle(id: vec3<u32>) -> vec2f { return (vec2f(id.xy) + 0.5 - size_().xy * 0.5) * CELL; }

@compute @workgroup_size(4, 4, 4)
fn rest(@builtin(global_invocation_id) id: vec3<u32>) {
    let h = (f32(id.z) + 0.5) * CELL;
    textureStore(x, id, vec4f(0.0));
    textureStore(y, id, vec4f(0.0, still_water(h, from_middle(id)), 0.0, 0.0));
    textureStore(z, id, vec4f(0.0));
}

// Where the air here came from.
@compute @workgroup_size(4, 4, 4)
fn carry(@builtin(global_invocation_id) id: vec3<u32>) {
    let v = textureLoad(a, id, 0).xyz;
    let from_ = (middle(id) - v * STEP / CELL) / size_();
    textureStore(x, id, textureSampleLevel(a, around, from_, 0.0));
    textureStore(y, id, textureSampleLevel(b, around, from_, 0.0));
}

struct Range { low: vec4f, high: vec4f };
fn range_a(p: vec3f) -> Range {
    let o = vec3<i32>(floor(p - 0.5));
    var r = Range(vec4f(1e9), vec4f(-1e9));
    for (var k = 0; k < 8; k++) {
        let v = textureLoad(a, cell(o + vec3(k & 1, (k >> 1u) & 1, k >> 2u)), 0);
        r.low = min(r.low, v);
        r.high = max(r.high, v);
    }
    return r;
}

// Carrying blurs. Carrying the result back shows by how much; half of that is put right.
// a: what was carried, b: the result, c: the velocity it was carried by.
@compute @workgroup_size(4, 4, 4)
fn sharpen(@builtin(global_invocation_id) id: vec3<u32>) {
    let v = textureLoad(c, id, 0).xyz * STEP / CELL;
    let there = textureLoad(b, id, 0);
    let back = textureSampleLevel(b, around, (middle(id) + v) / size_(), 0.0);
    let r = range_a(middle(id) - v);
    textureStore(x, id, clamp(there + (textureLoad(a, id, 0) - back) * 0.5, r.low, r.high));
}

fn curl(p: vec3<i32>) -> vec3f {
    let l = textureLoad(a, cell(p - vec3(1, 0, 0)), 0).xyz;
    let r = textureLoad(a, cell(p + vec3(1, 0, 0)), 0).xyz;
    let f = textureLoad(a, cell(p - vec3(0, 1, 0)), 0).xyz;
    let k = textureLoad(a, cell(p + vec3(0, 1, 0)), 0).xyz;
    let d = textureLoad(a, cell(p - vec3(0, 0, 1)), 0).xyz;
    let u = textureLoad(a, cell(p + vec3(0, 0, 1)), 0).xyz;
    return 0.5 * vec3f(k.z - f.z - u.y + d.y, u.x - d.x - r.z + l.z, r.y - l.y - k.x + f.x);
}

@compute @workgroup_size(4, 4, 4)
fn push(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec3<i32>(id);
    let n = size_();
    let h = (f32(id.z) + 0.5) * CELL;
    var v = textureLoad(a, id, 0).xyz;
    var s = textureLoad(b, id, 0);
    let q = cloud_in(s.x, s.y, h);
    let still = still_water(h, from_middle(id));
    let lift = 9.81 * ((s.x + q.y) / 300.0 + 0.00061 * (s.y - q.x - still) - 0.001 * q.x);
    v.z += lift * STEP;
    // Small eddies the grid would lose are spun up again.
    let w = curl(p);
    let g = 0.5 * vec3f(
        length(curl(p + vec3(1, 0, 0))) - length(curl(p - vec3(1, 0, 0))),
        length(curl(p + vec3(0, 1, 0))) - length(curl(p - vec3(0, 1, 0))),
        length(curl(p + vec3(0, 0, 1))) - length(curl(p - vec3(0, 0, 1))));
    v += cross(g / (length(g) + 1e-4), w) * 0.03 * STEP;
    // Warm, moist air wells up over one broad patch, in blobs that come, wander and go.
    let at = from_middle(id);
    let broad = at / vec2f(1200.0, 950.0);
    let ragged = 1.0 + 0.8 * noise(vec3f(at / 700.0, now.z * 13.3), 9);
    var warm = exp(-pow(dot(broad, broad) * ragged, 1.3)) * f32(now.x < now.y);
    warm *= 1.0 - smoothstep(120.0, 330.0, h);
    let blob = 0.65 + 1.0 * noise(vec3f(at / 560.0, now.x / 330.0 + now.z * 31.7), 5) + 0.5 * noise(vec3f(at / 190.0, h / 190.0 + now.x / 70.0), 7);
    let heat = clamp(blob, 0.35, 1.3);
    let pull = 1.0 - exp(-STEP / 45.0);
    s.x += (mix(0.15, 0.95, heat) - s.x) * warm * pull;
    s.y += (still + mix(0.6, 1.4, heat) - s.y) * warm * pull;
    // Far from the cloud all goes back to rest.
    let edge = max(abs(at.x), abs(at.y)) / (n.x * CELL * 0.5);
    let calm = max(smoothstep(0.86, 1.0, edge), smoothstep(0.90, 1.0, h / (n.z * CELL))) * 0.06;
    v *= 1.0 - calm;
    s = mix(s, vec4f(0.0, still, 0.0, 0.0), calm);
    if (id.z == 0u || h > (n.z - 1.0) * CELL) { v.z = 0.0; }
    textureStore(x, id, vec4f(v, 0.0));
    textureStore(y, id, s);
}

@compute @workgroup_size(4, 4, 4)
fn gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec3<i32>(id);
    let d = textureLoad(a, cell(p + vec3(1, 0, 0)), 0).x - textureLoad(a, cell(p - vec3(1, 0, 0)), 0).x
        + textureLoad(a, cell(p + vec3(0, 1, 0)), 0).y - textureLoad(a, cell(p - vec3(0, 1, 0)), 0).y
        + textureLoad(a, cell(p + vec3(0, 0, 1)), 0).z - textureLoad(a, cell(p - vec3(0, 0, 1)), 0).z;
    textureStore(z, id, vec4f(d * 0.5));
}

fn beside(p: vec3<i32>) -> f32 {
    return textureLoad(c, cell(p + vec3(1, 0, 0)), 0).x + textureLoad(c, cell(p - vec3(1, 0, 0)), 0).x
        + textureLoad(c, cell(p + vec3(0, 1, 0)), 0).x + textureLoad(c, cell(p - vec3(0, 1, 0)), 0).x
        + textureLoad(c, cell(p + vec3(0, 0, 1)), 0).x + textureLoad(c, cell(p - vec3(0, 0, 1)), 0).x;
}

// Air does not pile up. a: what piles up, c: pressure.
@compute @workgroup_size(4, 4, 4)
fn press(@builtin(global_invocation_id) id: vec3<u32>) {
    textureStore(z, id, vec4f((beside(vec3<i32>(id)) - textureLoad(a, id, 0).x) / 6.0));
}

@compute @workgroup_size(4, 4, 4)
fn relieve(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec3<i32>(id);
    let g = 0.5 * vec3f(
        textureLoad(c, cell(p + vec3(1, 0, 0)), 0).x - textureLoad(c, cell(p - vec3(1, 0, 0)), 0).x,
        textureLoad(c, cell(p + vec3(0, 1, 0)), 0).x - textureLoad(c, cell(p - vec3(0, 1, 0)), 0).x,
        textureLoad(c, cell(p + vec3(0, 0, 1)), 0).x - textureLoad(c, cell(p - vec3(0, 0, 1)), 0).x);
    textureStore(x, id, vec4f(textureLoad(a, id, 0).xyz - g, 0.0));
}

// What the mould takes over. x: over 0 in cloud, y: how dense, z: 1 where it heaps up, 0 where it frays.
@compute @workgroup_size(4, 4, 4)
fn yield_(@builtin(global_invocation_id) id: vec3<u32>) {
    let h = (f32(id.z) + 0.5) * CELL;
    let s = textureLoad(b, id, 0);
    let q = cloud_in(s.x, s.y, h).x;
    let rising = textureLoad(a, id, 0).z;
    textureStore(x, id, vec4f(q - 0.04, sqrt(clamp(q / 1.0, 0.04, 1.0)), smoothstep(-1.5, 1.5, rising), 0.0));
}
