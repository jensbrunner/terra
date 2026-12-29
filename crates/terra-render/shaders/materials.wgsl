// Procedural, tileable surface textures.
// r: height, gb: normal xy, a: tone (0.5 is neutral). One layer per material.
//!include noise

@group(0) @binding(0) var out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(1) var<storage, read_write> field: array<vec2f>;
@group(0) @binding(2) var source: texture_2d_array<f32>;

const SIZE: i32 = 1024;
const LAYERS: u32 = 7u;

fn wrap(c: vec2<i32>, n: i32) -> vec2<i32> { return ((c % n) + n) % n; }

// Periodic gradient noise with `n` cells across the texture.
fn grain(uv: vec2f, n: i32, seed: i32) -> f32 {
    let p = uv * f32(n);
    let c = vec2<i32>(floor(p));
    let f = p - floor(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var v = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let g = hash3(vec3(wrap(c + o, n), seed)).xy * 2.0 - 1.0;
        let w = mix(1.0 - u, u, vec2f(o));
        v += dot(g, f - vec2f(o)) * w.x * w.y;
    }
    return v * 1.4;
}

fn fbm(uv: vec2f, n: i32, octaves: i32, seed: i32) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var m = n;
    for (var i = 0; i < octaves; i++) {
        s += grain(uv, m, seed + i * 17) * a;
        a *= 0.5;
        m *= 2;
    }
    return s;
}

struct Cells { near: f32, second: f32, id: f32 };
fn worley(uv: vec2f, n: i32, seed: i32) -> Cells {
    let p = uv * f32(n);
    let c = vec2<i32>(floor(p));
    var r = Cells(9.0, 9.0, 0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = vec2(x, y);
            let h = hash3(vec3(wrap(c + o, n), seed));
            let d = length(p - vec2f(c + o) - 0.1 - h.xy * 0.8);
            if (d < r.near) { r.second = r.near; r.near = d; r.id = h.z; }
            else if (d < r.second) { r.second = d; }
        }
    }
    return r;
}

// Domes of varied size, like stones or tree crowns. x: height, y: shade.
fn domes(uv: vec2f, n: i32, seed: i32) -> vec2f {
    let p = uv * f32(n);
    let c = vec2<i32>(floor(p));
    var best = vec2f(0.0, 0.5);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = vec2(x, y);
            let h = hash3(vec3(wrap(c + o, n), seed));
            let r = 0.42 + 0.38 * h.z;
            let d = length(p - vec2f(c + o) - h.xy) / r;
            let v = sqrt(max(0.0, 1.0 - d * d)) * r * 1.25;
            if (v > best.x) { best = vec2f(v, fract(h.z * 7.13)); }
        }
    }
    return best;
}

fn material(layer: u32, uv: vec2f) -> vec2f {
    let warp = vec2f(fbm(uv, 4, 4, 91), fbm(uv, 4, 4, 57)) * 0.06;
    switch layer {
        case 0u: {                                       // rock: ribs and fractures
            let w = uv + warp * 1.6;
            // Fractures run in two crossing directions and vary in depth.
            let q = vec2f(w.x * 3.0 + w.y, w.y * 2.0 - w.x);
            let ribs = 1.0 - abs(fbm(q, 4, 8, 5)) * 2.4;
            let cross_ribs = 1.0 - abs(fbm(vec2f(w.y, w.x) + warp, 5, 8, 15)) * 2.4;
            let blocks = worley(vec2f(w.x * 2.0 + w.y, w.y * 3.0 - w.x) + warp * 2.0, 6, 3);
            let grit = fbm(uv, 48, 5, 71);
            let h = 0.10 + min(ribs, cross_ribs + 0.25) * 0.42 + blocks.id * 0.20 + grit * 0.30;
            let stain = fbm(uv + warp, 4, 7, 23);
            return vec2f(h, 0.24 + 0.32 * smoothstep(0.1, 0.8, h) + 0.45 * stain + 0.18 * grit);
        }
        case 1u: {                                       // scree
            let big = domes(uv + warp * 0.2, 14, 5);
            let small = domes(uv, 38, 9);
            let tiny = domes(uv, 90, 13);
            let h = max(big.x, max(small.x * 0.55, tiny.x * 0.25));
            let tone = select(select(tiny.y, small.y, small.x * 0.55 > tiny.x * 0.25), big.y, big.x >= max(small.x * 0.55, tiny.x * 0.25));
            return vec2f(h * 0.7 + fbm(uv, 64, 4, 3) * 0.08, 0.28 + 0.30 * tone + 0.25 * h);
        }
        case 2u: {                                       // soil
            let pebbles = domes(uv, 70, 21);
            let clods = fbm(uv + warp, 10, 7, 33);
            let h = 0.45 + clods * 0.55 + pebbles.x * 0.10;
            return vec2f(h, 0.5 + clods * 0.5 + (pebbles.y - 0.5) * 0.12);
        }
        case 3u: {                                       // grass: tufts and combed blades
            let clump = fbm(uv + warp, 9, 5, 41);
            let lean = uv + vec2f(fbm(uv, 7, 3, 61), fbm(uv, 7, 3, 67)) * 0.05;
            let blades = abs(grain(vec2f(lean.x, lean.y * 0.25 + 0.0), 256, 43)) + abs(grain(vec2f(lean.y, lean.x), 128, 47)) * 0.7;
            let h = 0.5 + clump * 0.5 + blades * 0.30;
            return vec2f(h, 0.36 + clump * 0.5 + blades * 0.42);
        }
        case 4u: {                                       // sand: wind ripples
            let w = uv.y * 22.0 + fbm(uv, 3, 4, 77) * 5.0;
            let ripple = 0.5 + 0.5 * sin(w * 6.2831853);
            return vec2f(0.4 + ripple * ripple * 0.12 + fbm(uv, 64, 4, 79) * 0.07, 0.5 + 0.10 * (ripple - 0.5) + fbm(uv, 100, 3, 83) * 0.22);
        }
        case 5u: {                                       // snow
            let drift = fbm(uv + warp, 5, 5, 87);
            return vec2f(0.5 + drift * 0.35, 0.5 + drift * 0.12 + grain(uv, 256, 89) * 0.04);
        }
        default: {                                       // forest canopy
            let a = domes(uv + warp * 0.1, 11, 93);
            let b = domes(uv, 17, 95);
            let h = max(a.x, b.x * 0.8);
            let leaves = fbm(uv, 48, 4, 97);
            let tone = select(b.y, a.y, a.x > b.x * 0.8);
            return vec2f(h * 0.8 + leaves * 0.12, 0.10 + 0.52 * smoothstep(0.05, 0.75, h) * (0.65 + 0.6 * tone) + leaves * 0.22);
        }
    }
}

@compute @workgroup_size(8, 8)
fn paint(@builtin(global_invocation_id) id: vec3<u32>) {
    let uv = (vec2f(id.xy) + 0.5) / f32(SIZE);
    field[(id.z * u32(SIZE) + id.y) * u32(SIZE) + id.x] = material(id.z, uv);
}

@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<i32>(id.xy);
    let load = vec4(wrap(at + vec2(1, 0), SIZE), wrap(at - vec2(1, 0), SIZE));
    let load_y = vec4(wrap(at + vec2(0, 1), SIZE), wrap(at - vec2(0, 1), SIZE));
    let base = id.z * u32(SIZE) * u32(SIZE);
    let here = field[base + id.y * u32(SIZE) + id.x];
    let dx = field[base + u32(load.y * SIZE + load.x)].x - field[base + u32(load.w * SIZE + load.z)].x;
    let dy = field[base + u32(load_y.y * SIZE + load_y.x)].x - field[base + u32(load_y.w * SIZE + load_y.z)].x;
    // Heights span about a tenth of the texture's width.
    let n = normalize(vec3f(-dx, -dy, 2.0 / (0.09 * f32(SIZE))));
    textureStore(out, at, id.z, vec4f(here.x, n.xy * 0.5 + 0.5, here.y));
}

@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<i32>(id.xy) * 2;
    var sum = vec4f(0.0);
    for (var k = 0; k < 4; k++) {
        sum += textureLoad(source, at + vec2(k & 1, k >> 1u), id.z, 0);
    }
    textureStore(out, id.xy, id.z, sum * 0.25);
}
