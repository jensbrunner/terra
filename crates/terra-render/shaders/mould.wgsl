// From a field that is over 0 inside a cloud to how deep each place lies within it, packed into the library.
//!include constants
//!include skin

@group(0) @binding(0) var a: texture_3d<f32>;
@group(0) @binding(1) var b: texture_3d<f32>;
@group(0) @binding(2) var hold: sampler;
@group(0) @binding(3) var<uniform> now: vec4f;                  // a jump of cells, or where in the library
@group(0) @binding(4) var x: texture_storage_3d<rgba32float, write>;
@group(0) @binding(5) var packed: texture_storage_3d<rg8unorm, write>;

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

// x: metres below the surface, negative outside; y: heaped or frayed.
@compute @workgroup_size(4, 4, 4)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
    let v = textureLoad(a, id, 0);
    let far = min(length(textureLoad(b, id, 0).xyz - vec3f(id)) * CELL, 6000.0);
    textureStore(x, id, vec4f(select(-far, far, v.x > 0.0), v.z, 0.0, 0.0));
}

// What `volume.wgsl` keeps of a cloud, at half again the size of a cell. a: `measure`
@compute @workgroup_size(4, 4, 4)
fn pack(@builtin(global_invocation_id) id: vec3<u32>) {
    let v = textureSampleLevel(a, hold, (vec3f(id) + 0.5) / LIBRARY_CELLS, 0.0);
    textureStore(packed, id + vec3<u32>(now.xyz), vec4f(clamp(v.x / SKIN, -1.0, 2.0) / 3.0 + 1.0 / 3.0, v.y, 0.0, 0.0));
}

// Halved again and again, cells hold what share of them is cloud. a: the finer level
@compute @workgroup_size(4, 4, 4)
fn coarsen(@builtin(global_invocation_id) id: vec3<u32>) {
    var share = 0.0;
    var sum = vec2f(0.0);
    for (var k = 0u; k < 8u; k++) {
        let v = textureLoad(a, id * 2u + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u), 0).xy;
        share += filled(v.x * 3.0 - 1.0) / 8.0;
        sum += v / 8.0;
    }
    let deep = select(min(sum.x * 3.0 - 1.0, 0.1), 0.1 + 0.5 * share, share > 0.004);
    textureStore(packed, id, vec4f((deep + 1.0) / 3.0, sum.y, 0.0, 0.0));
}
