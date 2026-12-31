// Decides once per tile what stands where.
//!include flora
//!include planting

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
    // Stones stand in the shallows too.
    let wading = data.w > -0.6;
    if (height < 0.6 || (wading && (layer != 1u || data.w > 0.9))) { return; }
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
    let nature = nature_at(map, t.face);
    let c = cover_at(Place(height, steep, data.z, data.w, nature.climate, nature.soil, nature.base, broad, patches, small));
    let at = q + up * height;
    let shade = mix(0.75, 1.3, k.x);
    if (layer == 0u) {
        if (h.z > tree_odds(c)) { return; }
        let kind = tree_kind(c, patches, k);
        pool[slot] = Plant(at - up * 0.35, pack(kind, tree_size(c, k), h.x, tree_color(c, kind, k)));
        return;
    }
    if (layer == 1u) {
        let edge = c.wooded * (1.0 - c.wooded) * 4.0;
        let bushes = (0.012 + 0.12 * edge + 0.09 * c.wooded) * c.growth * (1.0 - c.rock) * (1.0 - c.shore) + 0.012 * c.arid * (1.0 - c.rock);
        // Mountains shed blocks: they lie in fields below the faces, and along the water.
        let shed = smoothstep(0.22, 0.6, nature.climate.relief) * smoothstep(0.02, 0.30, patches + small * 0.9) * (1.0 - 0.6 * c.wooded) * (1.0 - c.iced);
        let washed = smoothstep(-0.98, -0.75, data.w) * smoothstep(-0.20, 0.15, small + patches * 0.4) * (1.0 - 0.8 * c.arid);
        let stones = 0.010 + 0.22 * c.scree + 0.05 * c.rock + 0.05 * c.bank + 0.05 * smoothstep(0.2, 0.8, -data.z) + 0.10 * shed + 0.34 * washed;
        if (wading && h.z >= stones) { return; }
        if (c.sand > 0.5) {
            // Scrub holds on between the dunes, in thickets, never on a slope that slides.
            let thicket = smoothstep(0.02, 0.22, patches + small * 0.6);
            let odds = (0.005 + 0.085 * thicket) * (1.0 - smoothstep(0.35, 0.75, heap_at(data.z))) * (1.0 - smoothstep(0.03, 0.07, steep));
            if (h.z < odds) {
                let color = mix(vec3f(0.060, 0.058, 0.026), vec3f(0.125, 0.092, 0.045), k.z);
                pool[slot] = Plant(at - up * 0.12, pack(BUSH, 0.35 + 1.1 * k.y * k.y, h.x, color * shade));
            }
            return;
        }
        if (h.z < stones) {
            let grey = c.stone * mix(0.6, 1.0, k.y);
            let sunk = up * max(data.w, 0.0);
            // One in some twenty is a block one has to walk around.
            if (k.z > 1.0 - 0.09 * max(shed, 0.4 * washed) - 0.02 * c.scree) {
                let size = 0.22 + 1.0 * pow(k.x, 2.5);
                pool[slot] = Plant(at - sunk - up * size * 0.45, pack(SLAB, size, h.x, grey));
                return;
            }
            let size = 0.12 + 1.1 * pow(k.x, 6.0) + 0.34 * k.y * k.y;
            pool[slot] = Plant(at - sunk - up * size * 0.22, pack(BOULDER, size, h.x, grey));
        } else if (h.z < stones + bushes) {
            let color = mix(c.leaves * 1.05, c.turf, 0.35 + 0.4 * c.dry) * shade;
            pool[slot] = Plant(at - up * 0.1, pack(BUSH, 0.35 + 0.75 * k.y * k.y + 0.2 * k.x, h.x, color));
        } else if (h.z > 1.0 - 0.11 * c.wooded * (1.0 - c.rock) * (1.0 - smoothstep(0.05, 0.13, steep))) {
            // Fallen trunks and, far more often, branches. On a slope they lie across it.
            let trunk = h.z > 1.0 - 0.022 * c.wooded;
            let size = select(0.13 + 0.22 * k.y, 0.6 + 0.6 * k.y, trunk);
            let axes = stand(up, 0.0);
            let level = cross(up, n);
            let turn = fract(select(atan2(dot(level, axes[2]), dot(level, axes[0])) / 6.2831853 + 1.0 + (h.x - 0.5) * 0.08, h.x, steep < 0.004 || !trunk));
            pool[slot] = Plant(at - up * 0.05 * size, pack(LOG, size, turn, mix(vec3f(0.30, 0.21, 0.12), vec3f(0.20, 0.17, 0.14), k.x)));
        }
        return;
    }
    // Ferns fill the shade in drifts.
    let shady = smoothstep(0.35, 0.8, c.wooded) * (1.0 - c.rock) * (1.0 - c.snow) * (1.0 - c.scree) * (1.0 - smoothstep(0.25, 0.7, c.dry));
    let drifts = smoothstep(-0.06, 0.12, mask(p, n, 2u, 41.0).a - 0.5 + mask(p, n, 5u, 90.0).r - 0.5 - patches * 0.2);
    if (h.z < shady * (0.003 + 0.060 * drifts)) {
        let green = mix(c.leaves * vec3f(1.5, 1.6, 1.0), c.turf, 0.35) * mix(0.8, 1.25, k.x);
        pool[slot] = Plant(at - up * 0.03, pack(FERN, 0.55 + 0.75 * k.y * mix(0.6, 1.0, drifts), h.x, green));
        return;
    }
    let grassy = c.growth * (1.0 - c.rock) * (1.0 - c.shore) * (1.0 - c.snow) * (1.0 - 0.75 * c.wooded) + 0.5 * c.bank * c.growth;
    let thick = smoothstep(0.06, 0.45, grassy + small * 0.5 + patches * 0.35) * mix(0.45, 1.0, smoothstep(0.1, 0.5, grassy));
    if (h.z > thick || c.sand > 0.5) { return; }
    let size = mix(0.55, 1.35, k.y * k.y) * mix(1.0, 0.7, c.cold) * (0.9 + small);
    // Flowers stand in drifts of a kind or two.
    let drift = mask(p, n, 5u, 37.0).r - 0.5;
    let bloom = smoothstep(-0.05, 0.14, mask(p, n, 2u, 23.0).a - 0.5 + patches * 0.2) * c.growth * (1.0 - 0.8 * c.wooded) * (1.0 - c.dry) * (1.0 - c.shore) * (1.0 - c.shore);
    // Hay stands above the rest where it is let.
    if (fract(h.z * 91.0 + k.z) < c.hay * 0.62) {
        let gold = mix(vec3f(0.270, 0.196, 0.078), vec3f(0.400, 0.290, 0.125), k.x) * mix(vec3f(0.80, 1.0, 0.75), vec3f(1.0), smoothstep(-0.1, 0.1, small));
        let tall = pack(HAY, mix(0.62, 1.12, k.y) * mix(0.8, 1.0, c.hay), h.x, gold);
        // Mostly violet, some yellow and white, each in its own drift.
        let kinds_ = array<u32, 4>(5u, 5u, 3u, 2u);
        let bears = fract(h.x * 57.0 + k.x) < smoothstep(-0.08, 0.10, mask(p, n, 2u, 23.0).a - 0.5) * 0.45;
        pool[slot] = Plant(at - up * 0.03, (tall & ~(7u << 10u)) | select(0u, kinds_[u32(fract(drift * 2.0 + 1.0) * 3.99)], bears) << 10u);
        return;
    }
    let sort = 1u + u32(fract(drift * 3.0 + k.z * 0.35 + 1.0) * 6.99);
    let look = pack(GRASS, size, h.x, c.turf * mix(vec3f(0.9, 1.0, 0.9), vec3f(1.2, 1.1, 0.95), k.x));
    pool[slot] = Plant(at - up * 0.03, (look & ~(7u << 10u)) | select(0u, sort, fract(h.x * 57.0 + k.x) < bloom * 0.85) << 10u);
}
