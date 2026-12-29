// Fills one tile's height, normal and attribute layers.
//!include terrain

@group(1) @binding(0) var heights_out: texture_storage_2d_array<rg32float, write>;
@group(1) @binding(1) var<storage, read_write> scratch: array<vec4f>;
@group(1) @binding(2) var normals_out: texture_storage_2d_array<rgba16float, write>;

fn slot(job: u32, c: vec2<i32>) -> u32 {
    return job * 259u * 259u + u32(c.y) * 259u + u32(c.x);
}

fn angle(job: u32, c: vec2<i32>) -> vec2f {
    return (vec2f(c - 1) / 256.0 * 2.0 - 1.0) * patches[job].half;
}

@compute @workgroup_size(8, 8)
fn heights(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (any(c >= vec2(259))) { return; }
    let s = surface(id.z, angle(id.z, c));
    scratch[slot(id.z, c)] = vec4f(s.height, s.parent, s.crease, s.water);
    textureStore(heights_out, c, patches[id.z].layer, vec4f(s.height, s.parent, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn normals(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (any(c >= vec2(259))) { return; }
    let p = id.z;
    let up = patch_up(p);
    let lo = max(c - 1, vec2(0));
    let hi = min(c + 1, vec2(258));
    let ex = sphere_offset(p, angle(id.z, vec2(hi.x, c.y))) - sphere_offset(p, angle(id.z, vec2(lo.x, c.y)));
    let ey = sphere_offset(p, angle(id.z, vec2(c.x, hi.y))) - sphere_offset(p, angle(id.z, vec2(c.x, lo.y)));
    let hx = scratch[slot(id.z, vec2(hi.x, c.y))].x - scratch[slot(id.z, vec2(lo.x, c.y))].x;
    let hy = scratch[slot(id.z, vec2(c.x, hi.y))].x - scratch[slot(id.z, vec2(c.x, lo.y))].x;
    let radial = normalize(up + sphere_offset(p, angle(id.z, c)) / RADIUS);
    let n = normalize(cross(ex + radial * hx, ey + radial * hy));
    let local = n * tangent_frame(radial, patches[p].u);
    textureStore(normals_out, c, patches[p].layer, vec4f(local.xy, scratch[slot(id.z, c)].zw));
}

@group(1) @binding(3) var<storage, read_write> bounds: array<vec2f>;

// Height range of each tile, for culling and level selection on the CPU.
@compute @workgroup_size(1)
fn reduce(@builtin(global_invocation_id) id: vec3<u32>) {
    var lo = 1e9;
    var hi = -1e9;
    for (var y = 1; y <= 257; y += 8) {
        for (var x = 1; x <= 257; x += 8) {
            let h = scratch[slot(id.x, vec2(x, y))].x;
            lo = min(lo, h);
            hi = max(hi, h);
        }
    }
    let slack = (hi - lo) * 0.1 + patches[id.x].spacing * 4.0;
    bounds[id.x] = vec2f(lo - slack, hi + slack);
}

// The worst step in each tile: how much the ground jumps between two samples beyond what it does on
// either side of them, metres, and where. Slopes, however steep, count for little; torn ground shows.
@compute @workgroup_size(1)
fn walls(@builtin(global_invocation_id) id: vec3<u32>) {
    var worst = vec2f(0.0);
    for (var y = 2; y < 256; y++) {
        for (var x = 2; x < 256; x++) {
            for (var k = 0; k < 2; k++) {
                let step = select(vec2(1, 0), vec2(0, 1), k == 1);
                let c = vec2(x, y);
                let a = scratch[slot(id.x, c - step)].x;
                let b = scratch[slot(id.x, c)].x;
                let d = scratch[slot(id.x, c + step)].x;
                let e = scratch[slot(id.x, c + step * 2)].x;
                let jump = abs(d - b) - 1.5 * max(abs(b - a), abs(e - d));
                if (jump > worst.x) { worst = vec2f(jump, f32(y * 259 + x)); }
            }
        }
    }
    bounds[id.x] = worst;
}
