// Sorts every planted thing into the draws that need it: the eye, then the shadow cascades.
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
    let chance = select(hash3(vec3<i32>(vec3<u32>(id.x, plant.look, 5u))).x, turn_of(plant.look) / 6.2831853, kind < BUSH);
    // Each fades out over the last few metres of its own limit.
    let limit = k.range * mix(0.55, 1.0, chance);
    if (distance > limit * 1.04) { return; }
    let left = 1.0 - smoothstep(limit, limit * 1.04, distance);
    var fade = left;
    if (kind == GRASS) {
        let thick = mix(1.0, 0.22, smoothstep(12.0, 60.0, distance));
        fade *= smoothstep(0.0, 0.06, thick - chance + 0.06);
        if (fade <= 0.0) { return; }
    }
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
        // Fine mesh, plain mesh, card: while one gives way to the next both are drawn, each in the
        // other's gaps.
        let close = k.close * mix(0.8, 1.0, chance);
        let near = k.near * mix(0.8, 1.0, chance);
        let fine = 1.0 - smoothstep(close, close * 1.2, distance);
        let plain = select(1.0 - smoothstep(near, near * 1.2, distance), 1.0, kind >= CARDS);
        if (fade < 1.0) {
            // Leaving altogether; nothing else changes that far out.
            show(select(MESHES + kind, 2u * MESHES + kind, plain <= 0.0), named(id.xy, fade, false));
            return;
        }
        if (fine > 0.0) { show(kind, named(id.xy, fine, false)); }
        if (fine < 1.0 && plain > 0.0) { show(MESHES + kind, named(id.xy, select(plain, fine, fine > 0.0), fine > 0.0)); }
        if (plain < 1.0) { show(2u * MESHES + kind, named(id.xy, plain, true)); }
        return;
    }
    if (kind == GRASS || (kind == FERN && distance > 40.0) || (kind == LOG && distance > 90.0)) { return; }
    let cascade = id.z - 1u;
    let texel = frame.shadow_texel[cascade].x;
    if (r < texel * 0.9) { return; }
    let p = frame.shadow_clip[cascade] * vec4f(c, 1.0);
    if (any(abs(p.xy) > vec2f(1.0 + r / (texel * SHADOW_SIZE * 0.5)))) { return; }
    if (cascade > 0u) {
        // What lies wholly inside the next finer cascade throws its shadow there.
        let finer = frame.shadow_texel[cascade - 1u].x;
        let q = frame.shadow_clip[cascade - 1u] * vec4f(c, 1.0);
        if (r >= finer * 0.9 && all(abs(q.xy) < vec2f(0.87 - r / (finer * SHADOW_SIZE * 0.5)))) { return; }
    }
    // Only near shadows show single leaves.
    let flat_ = kind < CARDS && distance > 70.0;
    show(2u * MESHES + CARDS + cascade * (SHADED + CARDS) + select(0u, SHADED, flat_) + kind, named(id.xy, left, false));
}
