// Decides once per tile what stands where.
//!include flora
//!include cover

struct Job { tile: Tile, slot: u32, layer: u32, x: u32, y: u32 };
@group(1) @binding(0) var<storage, read> jobs: array<Job>;
@group(1) @binding(1) var<storage, read_write> pool: array<Plant>;

fn mask(p: vec3f, n: vec3f, layer: u32, span: f32) -> vec4f {
    let a = abs(n);
    var uv = p.xy;
    if (a.x > a.y && a.x > a.z) { uv = p.yz; } else if (a.y > a.z) { uv = p.zx; }
    return textureSampleLevel(materials, repeat, uv / span, layer, 0.0);
}

@compute @workgroup_size(64)
fn plant(@builtin(global_invocation_id) id: vec3<u32>) {
    let job = jobs[id.y];
    let t = job.tile;
    let slot = job.slot * PER_GROVE + id.x;
    pool[slot] = Plant(vec3f(0.0), 0u);
    // Grass is dense enough that each quarter of a tile gets its own grove.
    let layer = job.layer & 15u;
    let part = job.layer >> 4u;
    let side = select(64.0, 128.0, layer == 2u);
    let cell = vec2<u32>(id.x % 64u, id.x / 64u) + vec2(part & 1u, part >> 1u) * 64u;
    let key = vec3<i32>(vec3<u32>(job.x * 128u + cell.x, job.y * 128u + cell.y, t.face * 8u + layer));
    let h = hash3(key);
    let k = hash3(key + 7919);
    let uv = (vec2f(cell) + 0.05 + 0.9 * h.xy) / side;
    let angle = (uv * 2.0 - 1.0) * t.half;
    let s = uv * 256.0 + 1.0;
    let b = vec2<i32>(s);
    let f = s - vec2f(b);
    var height = 0.0;
    for (var i = 0; i < 4; i++) {
        let o = vec2(i & 1, i >> 1u);
        let w = mix(1.0 - f, f, vec2f(o));
        height += textureLoad(heights, b + o, t.layer, 0).x * w.x * w.y;
    }
    let data = textureSampleLevel(normals, linear, (s + 0.5) / 259.0, t.layer, 0.0);
    if (height < 0.6 || data.w > -0.6) { return; }
    let q = sphere_offset(t, angle);
    let middle = normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av));
    let up = normalize(middle + q / RADIUS);
    let local = vec3f(data.xy, sqrt(max(0.0, 1.0 - dot(data.xy, data.xy))));
    let n = normalize(tangent_frame(up, t.u) * local);
    let steep = 1.0 - local.z;
    let map = t.uv + angle * t.uv_scale;
    let p = t.origin + q + up * height;
    let wander = stray(up);
    let broad = broad_of(mask(p, n, 2u, 1024.0).a - 0.5, wander);
    let patches = patches_of(mask(p, n, 5u, 512.0).r - 0.5, broad, wander);
    let small = mask(p, n, 2u, 64.0).a - 0.5;
    let c = cover_at(Place(height, steep, data.z, data.w,
        climate_of(textureSampleLevel(land_climate, linear, map, t.face, 0.0)),
        soil_of(textureSampleLevel(land_ground, linear, map, t.face, 0.0)),
        textureSampleLevel(land_height, linear, map, t.face, 0.0).x, broad, patches, small));
    let at = q + up * height;
    let shade = mix(0.75, 1.3, k.x);
    if (layer == 0u) {
        let grassy = c.growth * (1.0 - c.rock) * (1.0 - c.shore) * (1.0 - c.bank);
        let lone = 0.012 * grassy * smoothstep(3.0, 9.0, c.temperature);
        if (h.z > max(c.wooded * 0.93, lone)) { return; }
        let warm = c.temperature + patches * 7.0 + (k.y - 0.5) * 4.0;
        var kind = select(1u, 3u, k.z > 0.72);
        if (warm < 9.0) { kind = 0u; }
        if (c.arid + c.dry * 0.6 + (k.y - 0.5) * 0.3 > 0.55 && warm > 13.0) { kind = 2u; }
        // Trees dwindle toward the cold and at the edge of the wood.
        let vigour = smoothstep(1.0, 9.0, c.temperature) * mix(0.55, 1.0, c.wooded);
        let size = mix(0.45, 1.0, vigour) * mix(0.62, 1.28, k.y * k.y * 0.6 + k.x * 0.4);
        var color = c.leaves * vec3f(1.12, 1.08, 1.0) * shade;
        if (kind == 0u) { color *= vec3f(0.72, 0.80, 0.95); }
        if (kind == 2u) { color = mix(color, vec3f(0.085, 0.088, 0.035), 0.6); }
        pool[slot] = Plant(at - up * 0.35, pack(kind, size, h.x, color));
        return;
    }
    if (layer == 1u) {
        let edge = c.wooded * (1.0 - c.wooded) * 4.0;
        let bushes = (0.012 + 0.12 * edge + 0.09 * c.wooded) * c.growth * (1.0 - c.rock) * (1.0 - c.shore) + 0.012 * c.arid * (1.0 - c.rock);
        let stones = 0.010 + 0.22 * c.scree + 0.05 * c.rock + 0.10 * c.bank + 0.05 * smoothstep(0.2, 0.8, -data.z);
        if (h.z < stones) {
            let size = 0.12 + 1.5 * pow(k.x, 7.0) + 0.30 * k.y * k.y;
            pool[slot] = Plant(at - up * size * 0.22, pack(select(5u, 6u, k.z > 0.6), size, h.x, c.stone * mix(0.6, 0.95, k.y)));
        } else if (h.z < stones + bushes) {
            let color = mix(c.leaves * 1.05, c.turf, 0.35 + 0.4 * c.dry) * shade;
            pool[slot] = Plant(at - up * 0.1, pack(4u, 0.35 + 0.75 * k.y * k.y + 0.2 * k.x, h.x, color));
        }
        return;
    }
    let grassy = c.growth * (1.0 - c.rock) * (1.0 - c.shore) * (1.0 - c.snow) * (1.0 - 0.75 * c.wooded) + 0.5 * c.bank * c.growth;
    let thick = smoothstep(0.06, 0.45, grassy + small * 0.5 + patches * 0.35) * mix(0.45, 1.0, smoothstep(0.1, 0.5, grassy));
    if (h.z > thick) { return; }
    let size = mix(0.55, 1.35, k.y * k.y) * mix(1.0, 0.7, c.cold) * (0.9 + small);
    pool[slot] = Plant(at - up * 0.03, pack(GRASS, size, h.x, c.turf * mix(vec3f(0.9, 1.0, 0.9), vec3f(1.2, 1.1, 0.95), k.x)));
}
