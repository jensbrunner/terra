// Procedural, tileable surface textures.
// r: height, gb: normal xy, a: tone (0.5 is neutral). One layer per material.
//!include noise

@group(0) @binding(0) var out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(1) var<storage, read_write> field: array<vec2f>;
@group(0) @binding(2) var source: texture_2d_array<f32>;

struct Which { layer: vec4<u32> };
@group(0) @binding(3) var<uniform> which: Which;

const SIZE: i32 = 2048;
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

// The same with cells of unequal sides.
fn grain2(uv: vec2f, n: vec2<i32>, seed: i32) -> f32 {
    let p = uv * vec2f(n);
    let c = vec2<i32>(floor(p));
    let f = p - floor(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var v = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let g = hash3(vec3(((c + o) % n + n) % n, seed)).xy * 2.0 - 1.0;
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

// The same with cells of unequal sides. `near` and `second` are measured in cells.
fn plates(uv: vec2f, n: vec2<i32>, seed: i32) -> Cells {
    let p = uv * vec2f(n);
    let c = vec2<i32>(floor(p));
    var r = Cells(9.0, 9.0, 0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = c + vec2(x, y);
            let h = hash3(vec3(((o % n) + n) % n, seed));
            let d = length(p - vec2f(o) - 0.05 - h.xy * 0.9);
            if (d < r.near) { r.second = r.near; r.near = d; r.id = h.z; }
            else if (d < r.second) { r.second = d; }
        }
    }
    return r;
}

// Things lying on each other: blades, needles, twigs or leaves. x: height, y: shade, z: how far
// along the topmost one, w: how far across it, -1..1. `shape` is half length and half width in cells.
fn strewn(uv: vec2f, n: i32, seed: i32, shape: vec2f, amount: f32) -> vec4f {
    let p = uv * f32(n);
    let c = vec2<i32>(floor(p));
    var best = vec4f(0.0, 0.5, 0.5, 1.0);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let o = c + vec2(x, y);
            let h = hash3(vec3(wrap(o, n), seed));
            let k = hash3(vec3(wrap(o, n), seed + 501));
            if (k.x > amount) { continue; }
            let turn = h.z * 6.2831853;
            let d = p - vec2f(o) - h.xy;
            let long = shape.x * mix(0.6, 1.0, k.y);
            let t = (d.x * cos(turn) + d.y * sin(turn)) / long;
            if (abs(t) > 1.0) { continue; }
            let s = d.y * cos(turn) - d.x * sin(turn) - (k.z - 0.5) * 0.5 * t * t * long;
            // Widest before the middle, pointed at the far end.
            let half = shape.y * mix(0.7, 1.2, k.z) * sqrt(max(1.0 - t * t, 0.0)) * (1.0 - 0.45 * t);
            let across = s / max(half, 1e-4);
            if (abs(across) > 1.0) { continue; }
            let v = 0.25 + 0.60 * fract(k.y * 7.7 + h.z * 3.1) + 0.12 * t + 0.10 * (1.0 - across * across);
            if (v > best.x) { best = vec4f(v, fract(h.x * 13.7 + k.z), t * 0.5 + 0.5, across); }
        }
    }
    return best;
}

// A surface broken into flat faces, each tilted its own way. x: height, y: distance from the nearest
// edge, z: a random number of the face.
fn facets(uv: vec2f, n: vec2<i32>, seed: i32) -> vec3f {
    let p = uv * vec2f(n);
    let c = vec2<i32>(floor(p));
    var near = vec2f(9.0);
    var best = vec2f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = c + vec2(x, y);
            let h = hash3(vec3(((o % n) + n) % n, seed));
            let r = p - vec2f(o) - 0.05 - h.xy * 0.9;
            let d = length(r);
            if (d < near.x) {
                near = vec2f(d, near.x);
                best = vec2f(dot(r, fract(h.yz * 23.7) * 2.0 - 1.0) + h.z * 0.8 - 0.4, fract(h.z * 9.1));
            } else if (d < near.y) { near.y = d; }
        }
    }
    return vec3f(best.x, near.y - near.x, best.y);
}

fn stain_of(uv: vec2f) -> f32 { return fbm(uv + 0.61, 5, 3, 34); }

fn material(layer: u32, uv: vec2f) -> vec2f {
    let warp = vec2f(fbm(uv, 4, 4, 91), fbm(uv, 4, 4, 57)) * 0.06;
    switch layer {
        case 0u: {                                       // rock: ribs and fractures
            let w = uv + warp * 1.6;
            // Fractures run in two crossing directions and vary in depth.
            let q = vec2f(w.x * 3.0 + w.y, w.y * 2.0 - w.x);
            let ribs = 1.0 - abs(fbm(q, 4, 6, 5)) * 2.4;
            let grit = fbm(uv, 64, 5, 71);
            // Faces of four sizes, the smaller chipped out of the larger.
            let a = facets(vec2f(w.x + w.y * 2.0, w.y - w.x) + warp, vec2(4, 5), 29);
            let b = facets(vec2f(w.x + w.y, w.y * 2.0 - w.x) + warp, vec2(9, 8), 30);
            let d = facets(uv + warp * 0.6, vec2(41, 27), 31);
            let e = facets(uv, vec2(97, 83), 32);
            let crack = smoothstep(0.0, 0.045, a.y + 0.03 * grit) * mix(0.6, 1.0, smoothstep(0.0, 0.05, b.y));
            // Broken edges are rough, and faces are pitted.
            let pits = smoothstep(0.05, 0.22, fbm(uv + 0.23, 30, 5, 33));
            let h = 0.36 + ribs * 0.12 + a.x * 0.19 + b.x * 0.14 + d.x * 0.066 + e.x * 0.026 + grit * 0.12 - pits * 0.035 + (crack - 1.0) * 0.07 * (0.6 + 2.0 * abs(stain_of(uv)));
            let stain = fbm(uv + warp, 4, 7, 23);
            let lichen = smoothstep(0.10, 0.17, fbm(uv + 0.37, 13, 7, 27)) * smoothstep(-0.15, 0.2, fbm(uv + 0.11, 4, 3, 28));
            let tone = 0.30 + 0.24 * smoothstep(0.1, 0.8, h) + 0.42 * stain + 0.20 * grit + 0.14 * (b.z - 0.5) + 0.14 * (d.z - 0.5);
            return vec2f(h, tone * mix(0.62, 1.0, crack) - pits * 0.07 + lichen * 0.14);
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
            let gravel = domes(uv + warp * 0.1, 210, 25);
            let crumbs = fbm(uv, 90, 5, 35);
            let stones = smoothstep(0.62, 0.70, pebbles.x) * smoothstep(-0.02, 0.10, fbm(uv, 6, 3, 37));
            let h = 0.42 + clods * 0.50 + crumbs * 0.22 + gravel.x * 0.05 + stones * pebbles.x * 0.16;
            return vec2f(h, 0.46 + clods * 0.42 + crumbs * 0.34 + (gravel.y - 0.5) * 0.16 + stones * (0.06 + 0.30 * pebbles.y));
        }
        case 3u: {                                       // grass: tufts and combed blades
            let clump = fbm(uv + warp, 9, 5, 41);
            let a = strewn(uv + warp * 0.3, 74, 43, vec2f(1.7, 0.085), 1.0);
            let b = strewn(uv, 105, 47, vec2f(1.8, 0.10), 1.0);
            let top = select(vec4f(b.x * 0.75, b.yzw), a, a.x > b.x * 0.75);
            let thatch = fbm(uv, 120, 3, 49);
            let h = 0.22 + clump * 0.35 + top.x * 0.55;
            // Deep between the blades it is dark; a few have dried.
            let dried = step(0.90, top.y) * 0.16;
            return vec2f(h, 0.16 + clump * 0.35 + top.x * 0.36 + (top.y - 0.5) * 0.20 + top.z * 0.12 + thatch * 0.16 + dried);
        }
        case 4u: {                                       // sand: wind ripples
            // Crests bend, fork and die out where the ground is calm.
            let w = uv.y * 34.0 + fbm(uv, 3, 3, 77) * 5.0 + fbm(uv, 9, 2, 78) * 1.6 + fbm(uv, 25, 2, 82) * 0.5;
            let ramp = fract(w);
            let ripple = smoothstep(0.0, 0.68, ramp) * (1.0 - smoothstep(0.68, 1.0, ramp));
            let calm = mix(0.35, 1.0, smoothstep(-0.22, 0.10, fbm(uv + 0.5, 4, 3, 81)));
            let grains = grain(uv, 512, 83) + grain(uv, 341, 85) * 0.8;
            let shells = domes(uv, 60, 84);
            let grit = smoothstep(0.80, 0.86, shells.x) * 0.3;
            return vec2f(0.40 + ripple * 0.12 * calm + fbm(uv, 40, 4, 79) * 0.03 + grains * 0.007 + grit * 0.06,
                0.47 + 0.10 * (ripple - 0.5) * calm + fbm(uv, 12, 5, 80) * 0.22 + grains * 0.17 + grit * (shells.y - 0.5));
        }
        case 5u: {                                       // snow
            let drift = fbm(uv + warp, 5, 5, 87);
            return vec2f(0.5 + drift * 0.35, 0.5 + drift * 0.12 + grain(uv, 256, 89) * 0.04);
        }
        case 7u: {                                       // litter: fallen leaves, needles and twigs
            let big = strewn(uv, 46, 101, vec2f(0.95, 0.46), 0.85);
            let small = strewn(uv + 0.31, 70, 103, vec2f(0.95, 0.42), 0.9);
            let twig = strewn(uv + warp * 0.2, 17, 105, vec2f(1.6, 0.030), 0.55);
            let mould = fbm(uv, 60, 5, 107);
            var top = select(vec4f(small.x * 0.8, small.yzw), big, big.x > small.x * 0.8);
            let rib = 1.0 - smoothstep(0.03, 0.12, abs(top.w));
            let veins = 0.5 + 0.5 * sin((top.z * 9.0 - abs(top.w) * 1.6) * 6.2831853);
            var h = 0.15 + top.x * 0.55 + abs(top.w) * 0.06 + mould * 0.15;
            var tone = 0.14 + top.x * 0.30 + (top.y - 0.5) * 0.44 + rib * 0.07 + veins * 0.03 + mould * 0.25;
            if (twig.x > 0.40) { h = 0.55 + twig.x * 0.35; tone = 0.26 + 0.22 * twig.y + 0.12 * (1.0 - twig.w * twig.w); }
            return vec2f(h, tone);
        }
        case 8u: {                                       // bark: upright plates and deep furrows
            // Furrows follow the zero lines of upright noise: they wander, meet and part again.
            let w = uv + vec2f(fbm(uv, 4, 4, 111) * 0.030, fbm(uv, 7, 3, 115) * 0.05);
            let rough = fbm(uv, 40, 5, 121);
            let a = abs(grain2(w, vec2(13, 2), 117)) + rough * 0.05;
            let b = abs(grain2(w + vec2f(0.37, 0.11), vec2(27, 5), 119)) + rough * 0.07;
            let split = abs(grain2(w + vec2f(rough * 0.02, 0.23), vec2(13, 19), 131)) + rough * 0.08;
            let ridge = 1.0 - exp(-max(a, 0.0) * 9.0);
            let minor = 1.0 - exp(-max(b, 0.0) * 11.0);
            let step_ = smoothstep(0.0, 0.07, split);
            // Fibres run upward, and the ridges are stacks of flakes.
            let fibre = grain2(w, vec2(240, 26), 123) * 0.6 + grain2(w, vec2(120, 18), 125) * 0.6;
            let flakes = fbm(w, 22, 5, 127);
            let layered = floor((flakes + 0.5) * 9.0) / 9.0 - 0.5;
            let h = 0.04 + ridge * (0.34 + 0.36 * minor) * mix(0.82, 1.0, step_) + ridge * layered * 0.30 + rough * 0.06 + fibre * 0.035;
            let tone = 0.12 + 0.46 * ridge * mix(0.62, 1.0, minor) + 0.05 * step_ + flakes * 0.42 + rough * 0.18 + fibre * 0.12;
            return vec2f(h, tone);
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
    field[id.y * u32(SIZE) + id.x] = clamp(material(which.layer.x, uv), vec2f(0.0), vec2f(1.0));
}

@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<i32>(id.xy);
    let load = vec4(wrap(at + vec2(1, 0), SIZE), wrap(at - vec2(1, 0), SIZE));
    let load_y = vec4(wrap(at + vec2(0, 1), SIZE), wrap(at - vec2(0, 1), SIZE));
    let here = field[id.y * u32(SIZE) + id.x];
    let dx = field[u32(load.y * SIZE + load.x)].x - field[u32(load.w * SIZE + load.z)].x;
    let dy = field[u32(load_y.y * SIZE + load_y.x)].x - field[u32(load_y.w * SIZE + load_y.z)].x;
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
