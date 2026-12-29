// The open sea: sums of travelling waves painted into three repeating height maps every frame.
// Also paints, once, the lace that foam and sunlight draw on water.
//!include noise

struct Wave { k: vec2f, amplitude: f32, speed: f32, phase: f32, a: f32, b: f32, c: f32 };
const PER_SHEET: u32 = 40u;

@group(0) @binding(0) var<storage, read> waves: array<Wave>;
@group(0) @binding(1) var<uniform> clock: vec4f;             // time; edge of each sheet, metres
@group(0) @binding(2) var sheet_out: texture_storage_2d_array<rgba16float, write>;

// x: height, yz: slope, w: how far the surface is squeezed together (below 0 it folds over).
@compute @workgroup_size(8, 8)
fn sheet(@builtin(global_invocation_id) id: vec3<u32>) {
    let span = clock[id.z + 1u];
    let x = vec2f(id.xy) / 256.0 * span;
    let first = id.z * PER_SHEET;
    // Water moves in circles: find the point that is carried to this texel.
    var p = x;
    for (var pass_ = 0; pass_ < 2; pass_++) {
        var shift = vec2f(0.0);
        for (var i = first; i < first + PER_SHEET; i++) {
            let w = waves[i];
            shift += normalize(w.k) * w.amplitude * sin(dot(w.k, p) - w.speed * clock.x + w.phase);
        }
        p = x + shift;
    }
    var height = 0.0;
    var rise = vec2f(0.0);
    var xx = 1.0; var yy = 1.0; var xy = 0.0;
    for (var i = first; i < first + PER_SHEET; i++) {
        let w = waves[i];
        let angle = dot(w.k, p) - w.speed * clock.x + w.phase;
        let c = cos(angle) * w.amplitude;
        let s = sin(angle) * w.amplitude;
        let u = normalize(w.k);
        height += c;
        rise -= w.k * s;
        xx -= u.x * w.k.x * c;
        yy -= u.y * w.k.y * c;
        xy -= u.x * w.k.y * c;
    }
    let fold = xx * yy - xy * xy;
    let slope = vec2f(yy * rise.x - xy * rise.y, xx * rise.y - xy * rise.x) / max(fold, 0.25);
    textureStore(sheet_out, id.xy, id.z, vec4f(height, slope, fold));
}

@group(1) @binding(0) var finer: texture_2d_array<f32>;
@group(1) @binding(1) var coarser: texture_storage_2d_array<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec4f(0.0);
    for (var k = 0u; k < 4u; k++) { sum += textureLoad(finer, id.xy * 2u + vec2(k & 1u, k >> 1u), id.z, 0); }
    textureStore(coarser, id.xy, id.z, sum * 0.25);
}

// Distances to the nearest and second nearest of scattered points, in a repeating plane.
fn cells(p: vec2f, n: i32, seed: i32) -> vec2f {
    let q = p * f32(n);
    let c = vec2<i32>(floor(q));
    var near = vec2f(9.0);
    for (var k = 0; k < 25; k++) {
        let o = vec2(k % 5, k / 5) - 2;
        let h = hash3(vec3(((c + o) % n + n) % n, seed)).xy;
        let d = length(vec2f(c + o) + 0.1 + 0.8 * h - q);
        if (d < near.x) { near = vec2f(d, near.x); } else if (d < near.y) { near.y = d; }
    }
    return near;
}

fn swell(p: vec2f, n: i32, seed: i32) -> f32 {
    let q = p * f32(n);
    let c = vec2<i32>(floor(q));
    let f = q - floor(q);
    let u = f * f * (3.0 - 2.0 * f);
    var v = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let w = mix(1.0 - u, u, vec2f(o));
        v += hash3(vec3(((c + o) % n + n) % n, seed)).x * w.x * w.y;
    }
    return v;
}

@group(2) @binding(0) var lace_out: texture_storage_2d_array<rgba16float, write>;

// x: order in which foam opens into holes (1 lasts longest), y: net of focused light, zw: slow noise.
@compute @workgroup_size(8, 8)
fn lace(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec2f(id.xy) + 0.5) / 512.0;
    let bend = vec2f(swell(p, 9, 3), swell(p, 9, 4)) * 0.05 + vec2f(swell(p, 31, 5), swell(p, 31, 6)) * 0.018;
    let q = p + bend;
    var strands = 0.0;
    var weight = 0.0;
    var a = 1.0;
    var n = 7;
    for (var o = 0; o < 4; o++) {
        let c = cells(q, n, 11 + o);
        strands += (1.0 - smoothstep(0.0, 0.55, c.y - c.x)) * a;
        weight += a;
        a *= 0.72;
        n = n * 2 + 1;
    }
    let bubbles = 1.0 - cells(p, 120, 41).x;
    let foam = clamp(strands / weight * 1.15 + (bubbles - 0.5) * 0.22 + (swell(p, 17, 8) - 0.5) * 0.25, 0.0, 1.0);
    let one = cells(q, 10, 21);
    let two = cells(p + bend.yx * 1.6, 13, 22);
    let net = pow(1.0 - smoothstep(0.0, 0.42, one.y - one.x), 2.0) * 0.6 + pow(1.0 - smoothstep(0.0, 0.42, two.y - two.x), 2.0) * 0.6;
    let slow = swell(p, 4, 31) * 0.55 + swell(p, 9, 32) * 0.3 + swell(p, 21, 33) * 0.15;
    let other = swell(p, 5, 34) * 0.55 + swell(p, 11, 35) * 0.3 + swell(p, 25, 36) * 0.15;
    textureStore(lace_out, id.xy, id.z, vec4f(foam, net, slow, other));
}
