// Sorts every planted thing into the draws that need it: the eye, then three shadow cascades.
//!include flora
@group(1) @binding(0) var<storage, read> groves: array<Grove>;
@group(1) @binding(1) var<storage, read> pool: array<Plant>;
@group(1) @binding(2) var<storage, read> kinds: array<Kind>;
@group(1) @binding(3) var<storage, read_write> visible: array<u32>;
@group(1) @binding(4) var<storage, read_write> draws: array<atomic<u32>>;

fn show(list: u32, id: u32) {
    let i = atomicAdd(&draws[list * 5u + 1u], 1u);
    if (i >= LIST) {
        atomicSub(&draws[list * 5u + 1u], 1u);
        return;
    }
    visible[list * LIST + i] = id;
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let grove = groves[id.y];
    let plant = pool[grove.slot * PER_GROVE + id.x];
    if (plant.look == 0u) { return; }
    let kind = kind_of(plant.look);
    let size = size_of(plant.look);
    let k = kinds[kind];
    let foot = grove.center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    let c = foot + up * k.height * size * 0.5;
    let r = k.reach * size;
    let distance = length(c);
    // Thin out toward the limit instead of ending at a line.
    // Trees use a number that crowns.wgsl knows too, so a painted twin starts where each one ends.
    let chance = select(hash3(vec3<i32>(vec3<u32>(id.x, plant.look, 5u))).x, turn_of(plant.look) / 6.2831853, kind < 4u);
    if (distance > k.range * mix(0.55, 1.0, chance)) { return; }
    if (kind == GRASS && chance > mix(1.0, 0.25, smoothstep(12.0, 50.0, distance))) { return; }
    let name = id.y << 12u | id.x;
    let m = frame.clip_from_view;
    if (id.z == 0u) {
        let row_x = vec4f(m[0].x, m[1].x, m[2].x, m[3].x);
        let row_y = vec4f(m[0].y, m[1].y, m[2].y, m[3].y);
        let row_w = vec4f(m[0].w, m[1].w, m[2].w, m[3].w);
        let p = vec4f(c, 1.0);
        for (var i = 0; i < 4; i++) {
            let row = select(row_y, row_x, i < 2);
            let plane = row_w + row * select(-1.0, 1.0, (i & 1) == 0);
            if (dot(plane, p) < -r * length(plane.xyz)) { return; }
        }
        if (kind < CARDS && distance > k.near * mix(0.85, 1.0, chance)) { show(MESHES + kind, name); } else { show(kind, name); }
        return;
    }
    if (kind == GRASS) { return; }
    let cascade = id.z - 1u;
    if (r < frame.shadow_texel[cascade] * 1.2) { return; }
    let p = frame.shadow_clip[cascade] * vec4f(c, 1.0);
    if (any(abs(p.xy) > vec2f(1.0 + r / (frame.shadow_texel[cascade] * 1024.0)))) { return; }
    show(MESHES + CARDS + cascade * 7u + kind, name);
}
