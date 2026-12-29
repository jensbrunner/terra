//!include geometry
//!include noise

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) at: vec3f,          // camera-relative
    @location(1) sample: vec2f,      // texel in the tile maps
    @location(2) angle: vec2f,
    @location(3) @interpolate(flat) tile: u32,
    @location(4) height: f32,
    @location(5) morph: f32,
};

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) tile: u32) -> Vertex {
    let p = vertex_position(i, tile);
    let g = vec2f(p.grid);
    return Vertex(frame.clip_from_view * vec4f(p.at, 1.0), p.at, g * 2.0 + 1.5,
        (g / 64.0 - 1.0) * tiles[tile].half, tile, p.height, p.morph);
}

struct Gbuffer { @location(0) albedo: vec4f, @location(1) normal: vec4f };

const ROCK: u32 = 0u;
const SCREE: u32 = 1u;
const SOIL: u32 = 2u;
const GRASS: u32 = 3u;
const SAND: u32 = 4u;
const SNOW: u32 = 5u;
const CANOPY: u32 = 6u;

// One projection axis per pixel, chosen at random by facing; temporal accumulation blends them.
struct Projection { uv: vec2f, dx: vec2f, dy: vec2f, u: vec3f, v: vec3f };

fn project(p: vec3f, n: vec3f, dither: f32) -> Projection {
    let dx = dpdx(p);
    let dy = dpdy(p);
    let w = pow(abs(n), vec3f(6.0));
    let pick = dither * (w.x + w.y + w.z);
    if (pick < w.x) { return Projection(p.yz, dx.yz, dy.yz, vec3f(0, 1, 0), vec3f(0, 0, 1)); }
    if (pick < w.x + w.y) { return Projection(p.zx, dx.zx, dy.zx, vec3f(0, 0, 1), vec3f(1, 0, 0)); }
    return Projection(p.xy, dx.xy, dy.xy, vec3f(1, 0, 0), vec3f(0, 1, 0));
}

struct Texel { height: f32, tone: f32, bump: vec3f };

fn sample_at(j: Projection, layer: u32, span: f32) -> Texel {
    let s = 1.0 / span;
    let v = textureSampleGrad(materials, repeat, j.uv * s, layer, j.dx * s, j.dy * s);
    let n = v.yz * 2.0 - 1.0;
    return Texel(v.x, v.w, j.u * n.x + j.v * n.y);
}

// The same texture at whichever of 4, 32 and 256 m spans suits the pixel, so detail never runs out.
fn fractal(j: Projection, layer: u32) -> Texel {
    let footprint = max(length(j.dx), length(j.dy));
    let k = clamp(log2(footprint * 220.0 / 4.0) / 3.0, 0.0, 2.0);
    let low = floor(min(k, 1.999));
    let a = sample_at(j, layer, 4.0 * exp2(low * 3.0));
    let b = sample_at(j, layer, 4.0 * exp2(low * 3.0 + 3.0));
    let f = smoothstep(0.2, 0.8, k - low);
    // The coarser span always contributes broad variation.
    return Texel(mix(a.height, b.height, f), mix(a.tone + (b.tone - 0.5) * 0.5, b.tone, f), mix(a.bump + b.bump * 0.35, b.bump, f));
}

@fragment
fn fragment(in: Vertex) -> Gbuffer {
    let t = tiles[in.tile];
    let size = vec2f(textureDimensions(normals));
    let q = sphere_offset(t, in.angle);
    let up = normalize(frame.up * (RADIUS + frame.altitude) + in.at);
    var data = textureSampleLevel(normals, linear, in.sample / size, t.layer, 0.0);
    if (in.morph > 0.0) {
        var wide = vec4f(0.0);
        for (var k = 0; k < 4; k++) {
            let o = vec2f(f32(k & 1), f32(k >> 1u)) * 2.0 - 1.0;
            wide += textureSampleLevel(normals, linear, (in.sample + o) / size, t.layer, 0.0) * 0.25;
        }
        data = mix(data, wide, in.morph);
    }
    let local = vec3f(data.xy, sqrt(max(0.0, 1.0 - dot(data.xy, data.xy))));
    let n = normalize(tangent_frame(up, t.u) * local);
    let crease = data.z;
    let water = data.w;
    if (water > 0.0) { return Gbuffer(vec4f(0.0), vec4f(n, -water)); }

    let uv = t.uv + in.angle * t.uv_scale;
    let climate = textureSampleLevel(bake_climate, linear, uv, t.face, 0.0);
    let life = textureSampleLevel(bake_ground, linear, uv, t.face, 0.0);
    let base = textureSampleLevel(bake_height, linear, uv, t.face, 0.0).x;
    let temperature = climate.x - 0.0062 * (in.height - max(base, 0.0));
    let wet = climate.y;
    let steep = 1.0 - dot(n, up);

    let p = t.origin + q + up * in.height;
    let dither = interleaved(in.position.xy, frame.frame);
    let j = project(p, n, dither);
    // Unrelated layers reused as slow, seamless masks.
    let broad = sample_at(j, SOIL, 1024.0).tone - 0.5;
    let patches = sample_at(j, SNOW, 512.0).height - 0.5 + broad * 0.7;
    let small = sample_at(j, SOIL, 64.0).tone - 0.5;

    // How much of each cover the place wants.
    let bare = steep + small * 0.10 + broad * 0.06 + crease * 0.02;
    let arid = 1.0 - smoothstep(0.2, 0.9, wet);
    let cold = smoothstep(4.0, -4.0, temperature + patches * 4.0);
    let rock = smoothstep(mix(mix(0.25, 0.16, arid), 0.13, cold), mix(mix(0.36, 0.28, arid), 0.24, cold), bare);
    let scree = smoothstep(0.12, 0.24, bare) * (1.0 - rock) * max(max(cold, arid * 0.6), 0.18);
    let growth = clamp((life.x + life.y) * 1.3 + patches * 0.5 - crease * 0.10, 0.0, 1.0)
        * smoothstep(-6.0, 1.0, temperature) * (1.0 - scree);
    let wooded = smoothstep(0.30, 0.55, life.x * 1.05 + patches * 1.1 - crease * 0.12 + small * 0.25)
        * smoothstep(1.5, 5.5, temperature + small * 6.0) * (1.0 - smoothstep(0.24, 0.36, steep + small * 0.10));
    // Seen from among the trees there is no canopy, only the forest floor.
    let distance = length(in.at);
    let canopy = wooded * smoothstep(120.0, 700.0, distance);
    let litter = wooded - canopy;
    let shore = (1.0 - smoothstep(2.0, 6.0, in.height + small * 5.0)) * (1.0 - rock);
    let bank = smoothstep(-0.9, -0.1, water) * (1.0 - rock);
    let firn = smoothstep(60.0, 300.0, life.z);
    let snow = clamp(max(smoothstep(-2.0, -6.0, temperature + patches * 5.0 + crease * 1.5), firn)
        * (1.0 - smoothstep(0.20, 0.38, steep + small * 0.12)), 0.0, 1.0);

    // Colours, linear.
    let warm = smoothstep(0.35, 0.75, life.w + broad * 0.6);
    let stone = mix(vec3f(0.17, 0.165, 0.16), vec3f(0.29, 0.225, 0.165), warm);
    let dry = 1.0 - smoothstep(0.25, 1.1, wet + patches * 0.4);
    let earth = mix(vec3f(0.115, 0.080, 0.050), mix(vec3f(0.33, 0.215, 0.125), vec3f(0.42, 0.335, 0.215), warm), dry);
    let floor_color = mix(earth, vec3f(0.055, 0.044, 0.026), litter * 0.8);
    let lush = mix(vec3f(0.062, 0.078, 0.028), vec3f(0.100, 0.092, 0.046), smoothstep(9.0, 1.0, temperature));
    let turf = mix(lush, vec3f(0.235, 0.185, 0.085), clamp(dry + patches * 0.5, 0.0, 1.0));
    let leaves = mix(vec3f(0.024, 0.040, 0.018), vec3f(0.048, 0.072, 0.020), smoothstep(6.0, 17.0, temperature + patches * 8.0));

    var albedo = vec3f(0.0);
    var bump = vec3f(0.0);
    var total = 0.0;
    var top = 0.0;
    let grassy = (1.0 - 0.6 * litter) * growth * (1.0 - rock) * (1.0 - shore);
    let weights = array<f32, 7>(rock, scree, 0.35 + 0.65 * (1.0 - grassy), grassy * 1.2, max(shore, max(bank, dry * dry * (1.0 - grassy) * 0.7)) * 1.6, snow * 4.0, canopy * 2.5);
    let colors = array<vec3f, 7>(stone, stone * 0.95, floor_color, turf, mix(vec3f(0.40, 0.33, 0.22), earth, 0.35 * dry), vec3f(0.80, 0.84, 0.88), leaves);
    var tint = 0.0;
    for (var m = 0u; m < 7u; m++) {
        if (weights[m] < 0.02) { continue; }
        var s: Texel;
        if (m == CANOPY) {
            // Two spans that never line up hide the repeat.
            s = sample_at(j, CANOPY, 128.0);
            let far = sample_at(j, CANOPY, 512.0);
            s.tone = mix(s.tone, far.tone, 0.35) + small * 0.35;
            s.bump = s.bump * 0.7 + far.bump * 0.3;
        } else { s = fractal(j, m); }
        // Taller texels win the boundary, so stones poke through soil.
        let w = weights[m] * exp2((s.height - 0.5) * 5.0);
        let contrast = select(select(1.5, 0.35, m == SNOW), 1.9, m == CANOPY);
        albedo += colors[m] * max(1.0 + (s.tone - 0.5) * contrast, 0.12) * w;
        bump += s.bump * select(select(0.7, 0.25, m == SNOW || m == SAND || m == GRASS), 1.5, m == CANOPY) * w;
        total += w;
        if (w > top) { top = w; tint = f32(m); }
    }
    albedo /= total;
    bump /= total;
    if (in.height < 0.0) {
        albedo = mix(vec3f(0.34, 0.29, 0.20), vec3f(0.09, 0.10, 0.09), smoothstep(0.0, -60.0, in.height)) * (0.8 + small);
    }
    // Layered rock shows its beds on cliffs.
    let warp = broad * 160.0 + small * 14.0;
    let bed_noise = sample_at(Projection(vec2f(in.height + warp, 0.0), vec2f(dpdx(in.height), 0.0), vec2f(dpdy(in.height), 0.0), j.u, j.v), ROCK, 256.0).tone - 0.5;
    albedo *= 1.0 + bed_noise * 0.9 * rock * (1.0 - snow);
    let shaded = normalize(n + bump - n * dot(bump, n));
    let hollow = clamp(0.35 + 0.65 * smoothstep(-1.1, 0.3, crease), 0.02, 1.0);
    return Gbuffer(vec4f(albedo, hollow), vec4f(shaded, 0.9));
}
