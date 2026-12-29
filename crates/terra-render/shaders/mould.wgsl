// From a field that is over 0 inside a cloud to what drawing needs: how far the surface is, and the light within.
//!include constants

@group(0) @binding(0) var a: texture_3d<f32>;
@group(0) @binding(1) var b: texture_3d<f32>;
@group(0) @binding(2) var hold: sampler;
@group(0) @binding(3) var<uniform> now: vec4f;                  // the sun in the box, or a jump of cells
@group(0) @binding(4) var x: texture_storage_3d<rgba32float, write>;
@group(0) @binding(5) var y: texture_storage_3d<rgba16float, write>;

fn field(p: vec3<i32>) -> f32 {
    return textureLoad(a, clamp(p, vec3(0), vec3<i32>(textureDimensions(a)) - 1), 0).x;
}

// A grown field is rough from cell to cell.
@compute @workgroup_size(4, 4, 4)
fn calm(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec3f(textureDimensions(a));
    var sum = vec4f(0.0);
    for (var k = 0; k < 8; k++) {
        let o = vec3f(f32(k & 1), f32((k >> 1u) & 1), f32(k >> 2u)) - 0.5;
        sum += textureSampleLevel(a, hold, (vec3f(id) + 0.5 + o) / n, 0.0);
    }
    textureStore(x, id, sum / 8.0);
}

// Cells the surface runs through, with the point of it that is nearest.
@compute @workgroup_size(4, 4, 4)
fn seed(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec3<i32>(id);
    let v = field(p);
    let l = vec3f(field(p - vec3(1, 0, 0)), field(p - vec3(0, 1, 0)), field(p - vec3(0, 0, 1)));
    let h = vec3f(field(p + vec3(1, 0, 0)), field(p + vec3(0, 1, 0)), field(p + vec3(0, 0, 1)));
    let other = min(min(min(l.x, l.y), l.z), min(min(h.x, h.y), h.z)) * v < 0.0
        || max(max(max(l.x, l.y), l.z), max(max(h.x, h.y), h.z)) * v < 0.0;
    let g = (h - l) * 0.5;
    let shift = clamp(-v * g / max(dot(g, g), 1e-12), vec3f(-1.0), vec3f(1.0));
    textureStore(x, id, select(vec4f(-1e6), vec4f(vec3f(id) + shift, 1.0), other));
}

// b: the nearest point known. Everyone asks 26 others, `now.x` cells off.
@compute @workgroup_size(4, 4, 4)
fn flood(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec3<i32>(textureDimensions(b));
    var best = textureLoad(b, id, 0);
    var near = length(best.xyz - vec3f(id));
    for (var k = 0; k < 27; k++) {
        let q = vec3<i32>(id) + (vec3(k % 3, (k / 3) % 3, k / 9) - 1) * i32(now.x);
        if (any(q < vec3(0)) || any(q >= n)) { continue; }
        let s = textureLoad(b, q, 0);
        let d = length(s.xyz - vec3f(id));
        if (s.w > 0.0 && d < near) { near = d; best = s; }
    }
    textureStore(x, id, best);
}

// x: metres to the surface, negative inside; y: density; z: heaped or frayed.
@compute @workgroup_size(4, 4, 4)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
    let v = textureLoad(a, id, 0);
    let far = min(length(textureLoad(b, id, 0).xyz - vec3f(id)) * CELL, 6000.0);
    textureStore(y, id, vec4f(select(far, -far, v.x > 0.0), v.y, v.z, 0.0));
}

// ---- Light, on a grid of its own, coarser than the body.

// Extinction per metre, as the eroded cloud has it on average within a cell. a: the body.
@compute @workgroup_size(4, 4, 4)
fn thin(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec3f(textureDimensions(a));
    var sum = 0.0;
    for (var k = 0; k < 27; k++) {
        let o = (vec3f(vec3(k % 3, (k / 3) % 3, k / 9)) + 0.5) / 3.0;
        let v = textureSampleLevel(a, hold, (vec3f(id) + o) * GLOW_CELL / (n * CELL), 0.0);
        sum += THICK * v.y * smoothstep(20.0, -110.0, v.x);
    }
    textureStore(x, id, vec4f(sum / 27.0));
}

// a: `thin`
fn thick(p: vec3f) -> f32 {
    return textureSampleLevel(a, hold, p / (vec3f(textureDimensions(a)) * GLOW_CELL), 0.0).x;
}

fn depth_to(p: vec3f, toward: vec3f) -> f32 {
    let edge = vec3f(textureDimensions(a)) * GLOW_CELL;
    var sum = 0.0;
    var t = 24.0;
    for (var i = 0; i < 56; i++) {
        let stride = 24.0 + t * 0.045;
        let q = p + toward * (t + stride * 0.5);
        if (any(q < vec3f(0.0)) || any(q > edge)) { break; }
        sum += thick(q) * stride;
        t += stride;
    }
    return sum;
}

// x: cloud toward the sun, y: share of the sky that is seen, z: extinction here
@compute @workgroup_size(4, 4, 4)
fn reach(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3f(id) + 0.5) * GLOW_CELL;
    let sun = depth_to(p, now.xyz);
    var open = exp(-depth_to(p, vec3f(0.0, 0.0, 1.0)) * SPREAD);
    for (var k = 0; k < 4; k++) {
        let c = f32(k) * 1.5708 + 0.6;
        open += exp(-depth_to(p, vec3f(cos(c) * 0.8, sin(c) * 0.8, 0.6)) * SPREAD);
    }
    textureStore(x, id, vec4f(sun, open / 5.0, thick(p), 0.0));
}

// Light that has been scattered many times wanders like heat. x: from the sun, y: from the sky, each per
// unit of what falls in. a: `reach`, b: the last round.
@compute @workgroup_size(4, 4, 4)
fn wander(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec3<i32>(textureDimensions(a));
    let h = GLOW_CELL;
    let r = textureLoad(a, id, 0);
    let s = r.z * SPREAD;
    if (s < THICK * SPREAD * 0.03) { textureStore(x, id, vec4f(0.0)); return; }
    let ease = 1.0 / (3.0 * s);
    let leave = h * 0.5 / (1.0 + h / (4.0 * ease));
    var sum = vec2f(0.0);
    var sum_c = 0.0;
    for (var k = 0; k < 6; k++) {
        var o = vec3(0);
        o[k / 2] = select(-1, 1, (k & 1) == 1);
        let q = vec3<i32>(id) + o;
        var c = leave;
        if (all(q >= vec3(0)) && all(q < n)) {
            let other = textureLoad(a, q, 0).z * SPREAD;
            if (other >= THICK * SPREAD * 0.03) {
                c = 2.0 / (3.0 * (s + other));
                sum += c * textureLoad(b, q, 0).xy;
            }
        }
        sum_c += c;
    }
    let falls = s * vec2f(exp(-r.x * SPREAD), r.y * 4.0) * h * h;
    textureStore(x, id, vec4f((sum + falls) / sum_c, 0.0, 0.0));
}

// Clear cells take over what their cloudy neighbours have, so that the skin does not darken.
@compute @workgroup_size(4, 4, 4)
fn spill(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = vec3<i32>(textureDimensions(a));
    let r = textureLoad(a, id, 0);
    var v = textureLoad(b, id, 0).xy;
    if (r.z < THICK * 0.03) {
        var sum = vec3f(0.0);
        for (var k = 0; k < 27; k++) {
            let q = clamp(vec3<i32>(id) + vec3(k % 3, (k / 3) % 3, k / 9) - 1, vec3(0), n - 1);
            let w = f32(textureLoad(a, q, 0).z >= THICK * 0.03);
            sum += vec3f(textureLoad(b, q, 0).xy, 1.0) * w;
        }
        v = select(vec2f(0.0), sum.xy / max(sum.z, 1.0), sum.z > 0.0);
    }
    textureStore(y, id, vec4f(r.x, r.y, v));
}
