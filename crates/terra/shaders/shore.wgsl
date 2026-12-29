// A small chart of the sea floor around the camera, with the distance to the waterline.
//!include terrain

const SIDE: i32 = 257;

@group(1) @binding(0) var<storage, read_write> bed: array<f32>;
@group(1) @binding(1) var<storage, read_write> seeds: array<vec2f>;   // two generations, one after the other
@group(1) @binding(2) var chart: texture_storage_2d_array<rgba16float, write>;
@group(2) @binding(0) var<uniform> pace: vec4<i32>;                   // jump, generation read, layer

fn cell(c: vec2<i32>) -> i32 { return c.y * SIDE + c.x; }
fn inside(c: vec2<i32>) -> bool { return all(c >= vec2(0)) && all(c < vec2(SIDE)); }

@compute @workgroup_size(8, 8)
fn sound(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (!inside(c)) { return; }
    let s = surface(0u, (vec2f(c) / 128.0 - 1.0) * patches[0].half);
    bed[cell(c)] = s.height - max(s.water, 0.0);
}

// Points where the ground crosses sea level, between neighbouring samples.
@compute @workgroup_size(8, 8)
fn waterline(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (!inside(c)) { return; }
    var best = vec2f(-1e6);
    let h = bed[cell(c)];
    for (var k = 0; k < 2; k++) {
        let o = vec2(1 - k, k);
        if (!inside(c + o)) { continue; }
        let g = bed[cell(c + o)];
        if ((h < 0.0) != (g < 0.0)) { best = vec2f(c) + vec2f(o) * (h / (h - g)); }
    }
    seeds[cell(c)] = best;
}

@compute @workgroup_size(8, 8)
fn flood(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (!inside(c)) { return; }
    let from_ = pace.y * SIDE * SIDE;
    let to = (1 - pace.y) * SIDE * SIDE;
    var best = vec2f(-1e6);
    var least = 1e30;
    for (var k = 0; k < 9; k++) {
        let o = c + (vec2(k % 3, k / 3) - 1) * pace.x;
        if (!inside(o)) { continue; }
        let s = seeds[from_ + cell(o)];
        let d = s - vec2f(c);
        if (dot(d, d) < least) { least = dot(d, d); best = s; }
    }
    seeds[to + cell(c)] = best;
}

fn offing(c: vec2<i32>) -> f32 {
    let q = clamp(c, vec2(0), vec2(SIDE - 1));
    let d = min(length(seeds[pace.y * SIDE * SIDE + cell(q)] - vec2f(q)), 400.0);
    return select(d, -d, bed[cell(q)] >= 0.0);
}

// x: ground height, y: metres offshore (negative on land), z: open water nearby, metres.
@compute @workgroup_size(8, 8)
fn draw(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (!inside(c)) { return; }
    var sum = 0.0;
    for (var k = 0; k < 25; k++) { sum += offing(c + vec2(k % 5, k / 5) - 2); }
    let spacing = patches[0].spacing;
    var open = 0.0;
    let stride = max(i32(24.0 / spacing), 1);
    for (var k = 0; k < 121; k++) { open = max(open, offing(c + (vec2(k % 11, k / 11) - 5) * stride)); }
    textureStore(chart, c, pace.z, vec4f(clamp(bed[cell(c)], -2000.0, 2000.0), sum / 25.0 * spacing, open * spacing, 0.0));
}
