// The light in the volumes of `volume.wgsl`: what each place sees of sun and sky, and the light that
// wanders on through cloud. Also how far rays may leap through clear air.
//!include volume

@group(1) @binding(0) var<uniform> volumes: Volumes;
@group(1) @binding(1) var thin: texture_3d<f32>;
@group(1) @binding(2) var a: texture_3d<f32>;
@group(1) @binding(3) var b: texture_3d<f32>;
@group(1) @binding(4) var out: texture_storage_3d<rgba16float, write>;
@group(1) @binding(5) var far: texture_storage_3d<r32float, write>;
@group(1) @binding(6) var<uniform> turn: vec4<u32>;       // x: which box, y: first row of cells, or an axis

const DARK: f32 = 0.03;              // of THICK: cells with less count as clear

// ---- Leaping. Cells count bricks to the nearest one with cloud, in the largest of the three directions.

const FAR: i32 = 9;

@compute @workgroup_size(4, 4, 4)
fn spread(@builtin(global_invocation_id) step: vec3<u32>) {
    let v = volumes.boxes[turn.x];
    let low = i32(v.first / BRICK);
    let top = low + i32(v.tall / BRICK);
    let id = step + vec3(0u, 0u, u32(low));
    var near = f32(FAR);
    for (var k = -FAR; k <= FAR; k++) {
        var p = vec3<i32>(id);
        if (turn.y == 0u) { p.x = (p.x + k) & 127; } else if (turn.y == 1u) { p.y = (p.y + k) & 127; } else { p.z += k; }
        if (p.z < low || p.z >= top) { continue; }
        var there = textureLoad(a, p, 0).x;
        // The first round starts from full or not.
        if (turn.y == 0u) { there = select(f32(FAR), 0.0, there > 0.5); }
        near = min(near, max(there, abs(f32(k))));
    }
    textureStore(far, id, vec4f(near));
}

// ---- Light.

fn thick(d: vec2f, h: f32, b: u32) -> f32 {
    let layer = clamp((h - FLOOR) / high(b) * GLOW_LAYERS, 0.5, GLOW_LAYERS - 0.5) + f32(b) * GLOW_LAYERS;
    return textureSampleLevel(thin, repeat, vec3f(wrapped(d, b), layer / (f32(LAST + 1u) * GLOW_LAYERS)), 0.0).x;
}

// Cloud from a place on, metres times extinction. Strides grow, and with them the box that is asked.
fn depth_to(d: vec2f, h: f32, toward: vec3f, own: u32, count: i32, grow: f32) -> f32 {
    let cell = volumes.boxes[own].cell * 2.0;
    var b = own;
    var stride = cell * 0.75;
    var t = cell * 0.4;
    var sum = 0.0;
    for (var i = 0; i < count; i++) {
        let s = t + stride * 0.5;
        let q = d + toward.xy * s;
        // The planet falls away below a level ray.
        let up = h + toward.z * s + s * s * (1.0 - toward.z * toward.z) / (2.0 * RADIUS);
        if (up > FLOOR + high(LAST) || up < FLOOR) { break; }
        while (b < LAST && (stride > volumes.boxes[b].cell * 5.0 || up > FLOOR + high(b) || any(abs(q) > vec2f(wide(b) * 0.47)))) { b++; }
        sum += thick(q, up, b) * stride;
        t += stride;
        stride *= grow;
    }
    return sum;
}

// The shade on the ground: the share of sunlight left at the floor of the boxes, from the voxels themselves. Not
// the cloud on the way, which between two cells leaps from none to plenty and gave shadows edges like knives.
// a: the voxels
@compute @workgroup_size(8, 8, 1)
fn shade(@builtin(global_invocation_id) step: vec3<u32>) {
    let id = vec2(step.x, step.y + turn.y);
    let own = turn.x;
    let from_ = from_eye(id, 512.0, own);
    let mu = max(dot(frame.sun, frame.up), 0.06);
    let sun = vec3f(dot(frame.sun, volumes.east), dot(frame.sun, volumes.north), mu);
    // Clouds are lower than the boxes: where the sun is low, only their lower part counts.
    let v = volumes.boxes[own];
    let stride = min(high(own) / mu / 56.0, max(420.0, v.cell * 1.5));
    var sum = 0.0;
    var b = own;
    for (var i = 0; i < 56; i++) {
        let t = (f32(i) + 0.5) * stride;
        let d = from_ + sun.xy * t;
        let h = FLOOR + sun.z * t + t * t * (1.0 - mu * mu) / (2.0 * RADIUS);
        while (b < LAST && (h > FLOOR + high(b) || any(abs(d) > vec2f(wide(b) * 0.47)))) { b++; }
        if (h > FLOOR + high(b) || any(abs(d) > vec2f(wide(b) * 0.5))) { break; }
        let w = volumes.boxes[b];
        let layer = clamp((h - FLOOR) / w.rise, 0.5, w.tall - 0.5) + w.first;
        let deep = textureSampleLevel(a, repeat, vec3f(wrapped(d, b), layer / LAYERS), 0.0).x * 3.0 - 1.0;
        sum += filled(deep) * stride;
        if (sum > 1500.0) { break; }
    }
    textureStore(far, vec3(id, own), vec4f(exp(-sum * THICK * SPREAD)));
}

fn place_of(id: vec3<u32>, b: u32) -> vec3f {
    return vec3f(from_eye(id.xy, 256.0, b), FLOOR + (f32(id.z) + 0.5) / GLOW_LAYERS * high(b));
}

// x: cloud toward the sun, y: share of the sky that is seen, z: extinction here.
@compute @workgroup_size(8, 8, 1)
fn reach(@builtin(global_invocation_id) step: vec3<u32>) {
    let id = vec3(step.x, step.y + turn.y, step.z);
    let own = turn.x;
    let p = place_of(id, own);
    let sun = vec3f(dot(frame.sun, volumes.east), dot(frame.sun, volumes.north), dot(frame.sun, frame.up));
    let tau = depth_to(p.xy, p.z, sun, own, 22, 1.28);
    var open = exp(-depth_to(p.xy, p.z, vec3f(0.0, 0.0, 1.0), own, 9, 1.5) * SPREAD);
    for (var k = 0; k < 4; k++) {
        let c = f32(k) * 1.5708 + 0.6;
        open += exp(-depth_to(p.xy, p.z, vec3f(cos(c) * 0.8, sin(c) * 0.8, 0.6), own, 9, 1.5) * SPREAD);
    }
    let layer = vec3(id.xy, id.z + own * 32u);
    textureStore(out, layer, vec4f(min(tau, 6.0e4), open / 5.0, textureLoad(thin, layer, 0).x, 0.0));
}

fn beside(id: vec3<u32>, o: vec3<i32>) -> vec3<i32> {
    return vec3((vec2<i32>(id.xy) + o.xy) & vec2(255), i32(id.z) + o.z);
}

// Light scattered many times wanders like heat. x: from the sun, y: from the sky, each per unit of what
// falls in. a: `reach`, b: the last round.
@compute @workgroup_size(4, 4, 4)
fn wander(@builtin(global_invocation_id) id: vec3<u32>) {
    let layer = vec3(id.xy, id.z + turn.x * 32u);
    let r = textureLoad(a, layer, 0);
    let s = r.z * SPREAD;
    if (r.z < THICK * DARK) { textureStore(out, layer, vec4f(0.0)); return; }
    let size = vec3f(vec2f(volumes.boxes[turn.x].cell * 2.0), high(turn.x) / GLOW_LAYERS);
    let ease = 1.0 / (3.0 * s);
    let leave = 0.5 / (size * (1.0 + size / (4.0 * ease)));
    var sum = vec2f(0.0);
    var all_ = 0.0;
    for (var k = 0u; k < 6u; k++) {
        let axis = k >> 1u;
        var o = vec3(0);
        o[axis] = select(-1, 1, (k & 1u) == 1u);
        let q = beside(id, o);
        var c = leave[axis];
        if (q.z >= 0 && q.z < 32) {
            let there = vec3(q.xy, q.z + i32(turn.x) * 32);
            let other = textureLoad(a, there, 0).z;
            if (other >= THICK * DARK) {
                c = 2.0 / (3.0 * (s + other * SPREAD) * size[axis] * size[axis]);
                sum += c * textureLoad(b, there, 0).xy;
            }
        }
        all_ += c;
    }
    let falls = s * vec2f(exp(-r.x * SPREAD), r.y * 4.0);
    textureStore(out, layer, vec4f((sum + falls) / all_, 0.0, 0.0));
}

// Clear cells take over what their cloudy neighbours have, so that the skin does not darken.
@compute @workgroup_size(4, 4, 4)
fn spill(@builtin(global_invocation_id) id: vec3<u32>) {
    let layer = vec3(id.xy, id.z + turn.x * 32u);
    let r = textureLoad(a, layer, 0);
    var v = textureLoad(b, layer, 0).xy;
    if (r.z < THICK * DARK) {
        // Most of the sky has no cloud near.
        var any_ = 0.0;
        for (var k = 0u; k < 8u; k++) {
            let o = vec3f(vec3(k & 1u, (k >> 1u) & 1u, k >> 2u));
            let p = vec3f(vec2f(id.xy) + o.xy, clamp(f32(id.z) + o.z, 0.5, 31.5) + f32(turn.x) * 32.0);
            any_ += textureSampleLevel(thin, repeat, p / vec3f(256.0, 256.0, f32(LAST + 1u) * GLOW_LAYERS), 0.0).x;
        }
        if (any_ < THICK * DARK / 8.0) { textureStore(out, layer, vec4f(r.x, r.y, 0.0, 0.0)); return; }
        var sum = vec3f(0.0);
        for (var k = 0; k < 27; k++) {
            let q = beside(id, vec3(k % 3, (k / 3) % 3, k / 9) - 1);
            let there = vec3(q.xy, clamp(q.z, 0, 31) + i32(turn.x) * 32);
            sum += vec3f(textureLoad(b, there, 0).xy, 1.0) * f32(textureLoad(a, there, 0).z >= THICK * DARK);
        }
        v = sum.xy / max(sum.z, 1.0);
    }
    textureStore(out, layer, vec4f(r.x, r.y, v));
}
