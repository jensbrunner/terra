//!include geometry
//!include noise
//!include cover
//!include crowns

struct Vertex {
    @builtin(position) @invariant position: vec4f,
    @location(0) at: vec3f,          // camera-relative
    @location(1) sample: vec2f,      // texel in the tile maps
    @location(2) angle: vec2f,
    @location(3) @interpolate(flat) tile: u32,
    @location(4) height: f32,
    @location(5) morph: f32,
};

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) tile: u32) -> Vertex {
    let p = vertex_position(i, tile, true);
    let g = vec2f(p.grid);
    return Vertex(frame.clip_from_view * vec4f(p.at, 1.0), p.at, g * 2.0 + 1.5,
        (g / 64.0 - 1.0) * tiles[tile].half, tile, p.height, p.morph);
}

struct Gbuffer { @location(0) albedo: vec4f, @location(1) normal: vec4f };

const ROCK: u32 = 0u;
const SOIL: u32 = 2u;
const GRASS: u32 = 3u;
const SAND: u32 = 4u;
const SNOW: u32 = 5u;
const CANOPY: u32 = 6u;
const LITTER: u32 = 7u;
const CANOPY_SHADE: f32 = 0.50;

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
    // Loose stones as wide as houses would be too much of a good thing.
    let k = clamp(log2(footprint * 220.0 / 4.0) / 3.0, 0.0, select(2.0, 0.85, layer == 1u));
    let low = floor(min(k, 1.999));
    let f = smoothstep(0.2, 0.8, k - low);
    let b = sample_at(j, layer, 4.0 * exp2(low * 3.0 + 3.0));
    if (f >= 1.0) { return b; }
    let a = sample_at(j, layer, 4.0 * exp2(low * 3.0));
    // The coarser span always contributes broad variation.
    return Texel(mix(a.height, b.height, f), mix(a.tone + (b.tone - 0.5) * 0.5, b.tone, f), mix(a.bump + b.bump * 0.35, b.bump, f));
}

// The ground's depth alone, ahead of everything, so that nothing hidden is ever painted.
@vertex
fn depth_only(@builtin(vertex_index) i: u32, @builtin(instance_index) tile: u32) -> @builtin(position) @invariant vec4f {
    return frame.clip_from_view * vec4f(vertex_position(i, tile, true).at, 1.0);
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
    // Between coarse samples water blends into land by way of "bank"; no bank is that wide.
    let bank = mix(water, -1.0, smoothstep(8.0, 40.0, t.texel));

    let uv = t.uv + in.angle * t.uv_scale;
    let nature = nature_at(uv, t.face);
    var climate = nature.climate;
    climate.warmth -= chill_at(up);
    let soil = nature.soil;
    let base = nature.base;
    let steep = 1.0 - dot(n, up);

    let p = t.origin + q + up * in.height;
    let dither = interleaved(in.position.xy, frame.frame);
    let j = project(p, n, dither);
    // Unrelated layers reused as slow, seamless masks.
    let wander = stray(up);
    let broad = broad_of(sample_at(j, SOIL, 1024.0).tone - 0.5, wander);
    let patches = patches_of(sample_at(j, SNOW, 512.0).height - 0.5, broad, wander);
    let small = sample_at(j, SOIL, 64.0).tone - 0.5;

    let here = Place(in.height, steep, crease, bank, climate, soil, base, broad, patches, small);
    let annual = cover_at(here);
    var c = cover_now(annual, here, up);
    // Beaches are narrower than the samples of far tiles; whole river valleys would turn to sand.
    c.shore *= 1.0 - 0.9 * smoothstep(60.0, 400.0, t.texel);
    let rock = c.rock;
    // Rubble a glacier carries shows through its snow.
    let laid = smoothstep(0.25, 0.65, clamp(crease - 3.0, 0.0, 1.0) * c.iced + small * 0.5);
    let snow = c.snow * (1.0 - 0.95 * laid) * (1.0 - 0.75 * c.iced * smoothstep(-13.0, -5.0, c.temperature) * smoothstep(-0.25, 0.10, patches + small * 0.5));
    // Seen from among the trees there is no canopy, only the forest floor.
    let distance = length(in.at);
    // Trees are planted, then painted one by one, then too small to tell apart.
    let blend = smoothstep(3.0, 7.5, distance / frame.focal);
    let canopy = c.wooded * blend * smoothstep(1700.0, 3000.0, distance);
    if (distance > PLANTED * 0.55 && blend < 1.0 && dither >= blend && in.height > 0.0) {
        let sunk = c.wooded * smoothstep(WOOD_NEAR, 2900.0, distance);
        let crown = crown_at(t, in.angle, q, up, n, normalize(-in.at), distance, annual, patches, sunk);
        if (crown.found) {
            return Gbuffer(vec4f(crown.color * mix(1.0, 0.45, crown.deep), mix(1.0, 0.4, crown.deep)), vec4f(crown.normal, 2.0));
        }
    }
    let litter = c.wooded - canopy;
    // From further off the undergrowth closes over the soil.
    let under = mix(vec3f(0.055, 0.044, 0.026), c.leaves * 0.8, smoothstep(30.0, 250.0, distance) * 0.8);
    let floor_color = mix(c.earth, under, litter * 0.9);
    let strewn = litter * (1.0 - rock) * (1.0 - snow) * mix(0.6, 1.0, smoothstep(-0.2, 0.2, small));

    // Sand has its ripples across the wind everywhere, whichever way the ground faces.
    let sand = c.sand * (1.0 - snow);
    var js = j;
    if (abs(j.v.z) < 0.5) { js = Projection(j.uv.yx, j.dx.yx, j.dy.yx, j.v, j.u); }
    let sliding = sand * smoothstep(0.075, 0.125, steep);
    var albedo = vec3f(0.0);
    var bump = vec3f(0.0);
    var total = 0.0;
    let grassy = (1.0 - 0.6 * litter) * c.growth * (1.0 - rock) * (1.0 - c.shore);
    // Waters among mountains lie in shingle, not in sand.
    let shingle = c.bank * smoothstep(0.15, 0.40, climate.relief + small * 0.3);
    let weights = array<f32, 8>(rock, max(max(c.scree, laid * 3.0), shingle * 2.4), (mix(0.35, 0.12, smoothstep(15.0, 120.0, distance)) + 0.65 * (1.0 - grassy)) * (1.0 - sand), grassy * 1.2, max(max(c.shore, sand), max(c.bank * (1.0 - shingle), c.dry * c.dry * (1.0 - grassy) * 0.7)) * 1.6, max(snow, c.iced * (1.0 - laid)) * 4.0 * (1.0 - 0.85 * canopy), canopy * 2.5, strewn * 1.5);
    // Where snow has melted off a glacier its ice is grey-blue, and streaked with rubble.
    let grimy = smoothstep(0.05, 0.35, patches + small * 0.6);
    let bare_ice = mix(vec3f(0.44, 0.54, 0.62), vec3f(0.30, 0.31, 0.31), grimy * 0.6);
    // Crowns shade each other, so a wood seen from above is darker than its leaves.
    let colors = array<vec3f, 8>(c.stone, mix(c.stone * 0.95, vec3f(0.150, 0.142, 0.135), c.iced), floor_color, c.turf, mix(vec3f(0.40, 0.33, 0.22), c.earth, max(0.35 * c.dry, sand)), mix(bare_ice, vec3f(0.80, 0.84, 0.88), snow), c.leaves * CANOPY_SHADE, mix(vec3f(0.092, 0.062, 0.036), under, smoothstep(30.0, 250.0, distance)));
    // Up close one thing lies on another; further off they mix within a pixel.
    let crisp = mix(16.0, 5.0, smoothstep(10.0, 80.0, distance));
    var open_ = 0.0;
    for (var m = 0u; m < 8u; m++) {
        if (weights[m] < 0.05) { continue; }
        var s: Texel;
        if (m == CANOPY) {
            // Two spans that never line up hide the repeat.
            s = sample_at(j, CANOPY, 128.0);
            let far = sample_at(j, CANOPY, 512.0);
            s.tone = mix(s.tone, far.tone, 0.35) + small * 0.35;
            s.bump = s.bump * 0.7 + far.bump * 0.3;
        } else if (m == SAND && sand > 0.0) {
            s = sample_at(js, m, 4.0);
            // Only the ripples underfoot; from further off sand is smooth, with faint swells.
            let fine = 1.0 - smoothstep(0.012, 0.060, max(length(js.dx), length(js.dy)));
            let wide = sample_at(js, SOIL, 256.0);
            s = Texel(mix(0.5, s.height, fine), mix(0.5, s.tone, fine) + (wide.tone - 0.5) * 0.30, s.bump * fine * 1.1 + wide.bump * 0.12);
            // Slip faces have no ripples but the tracks of small avalanches, straight down.
            if (sliding > 0.0) {
                let shrink = vec2f(1.0 / 8.0, 1.0 / 128.0);
                let v = textureSampleGrad(materials, repeat, js.uv * shrink, SOIL, js.dx * shrink, js.dy * shrink);
                let run = Texel(0.5, 0.5 + (v.w - 0.5) * 0.35, js.u * (v.y * 2.0 - 1.0) * 0.9);
                s = Texel(mix(s.height, run.height, sliding), mix(s.tone, run.tone, sliding), mix(s.bump, run.bump, sliding));
            }
        } else if (m == 1u) {
            s = fractal(Projection(j.uv * 2.0, j.dx * 2.0, j.dy * 2.0, j.u, j.v), m);
        } else { s = fractal(j, m); }
        // Taller texels win the boundary, so stones poke through soil.
        let w = weights[m] * exp2((s.height - 0.5) * crisp);
        let contrast = select(select(select(1.8, 0.75, m == SAND), 0.35, m == SNOW), 2.7, m == CANOPY);
        // Hollows are darker and redder than what stands up into the light.
        let hue = select(mix(vec3f(1.05, 0.97, 0.88), vec3f(0.95, 1.02, 1.06), smoothstep(0.25, 0.75, s.tone)), vec3f(1.0), m == SNOW || m == CANOPY);
        albedo += colors[m] * hue * max(1.0 + (s.tone - 0.5) * contrast, 0.12) * w;
        bump += s.bump * select(select(select(0.8, 1.25, m == ROCK), 0.30, m == SNOW || m == SAND), 1.5, m == CANOPY) * w;
        // Cracks and the gaps between stones see little of the sky.
        open_ += select(1.0, mix(0.35, 1.0, smoothstep(0.16, 0.50, s.height)), m == ROCK || m == 1u) * w;
        total += w;
    }
    albedo /= total;
    // Painted trees throw no shadow, so the floor between them is dark by itself.
    albedo *= 1.0 - 0.72 * litter * smoothstep(1700.0, 3000.0, distance);
    bump /= total;
    open_ /= total;
    if (in.height < 0.0) {
        albedo = mix(vec3f(0.34, 0.29, 0.20), vec3f(0.09, 0.10, 0.09), smoothstep(0.0, -60.0 * mix(1.0, 4.0, smoothstep(15e3, 200e3, frame.altitude)), in.height)) * (0.8 + small);
    }
    // Layered rock shows its beds on cliffs.
    let run = vec2f(dot(dpdx(p), BEDDING), dot(dpdy(p), BEDDING));
    var bed_noise = 0.0;
    if (rock > 0.02) {
        let beds = dot(p, BEDDING) + folded(fract(up * (RADIUS / COARSEST) / 1024.0) * 1024.0) * BEDDINGS + small * 12.0;
        bed_noise = sample_at(Projection(vec2f(beds, 0.0), vec2f(run.x, 0.0), vec2f(run.y, 0.0), j.u, j.v), ROCK, 1024.0).tone - 0.5; }
    // The beds differ in colour too: rust, grey and a dark violet.
    let bed = mix(vec3f(1.0), mix(vec3f(0.80, 0.80, 0.86), vec3f(1.20, 1.06, 0.90), smoothstep(-0.22, 0.22, bed_noise + broad * 0.3)), mix(0.45, 1.0, c.arid));
    albedo *= mix(vec3f(1.0), bed * (1.0 + bed_noise * mix(0.35, 0.8, c.arid)), rock * (1.0 - snow));
    // Slopes averaged over kilometres are too gentle to see; `globe.wgsl` makes up for them as well.
    let proud = mix(1.0, 3.5, smoothstep(1200.0, 8000.0, t.texel));
    let raised = normalize(up * dot(n, up) + (n - up * dot(n, up)) * proud);
    let shaded = normalize(raised + (bump - n * dot(bump, n)) * (1.0 - smoothstep(60e3, 250e3, distance)));
    let hollow = clamp(0.35 + 0.65 * smoothstep(-1.1, 0.3, min(crease, 1.0)), 0.02, 1.0);
    // Lit like the trees it stands for. From space a forest is one dark, matt surface.
    let space = smoothstep(60e3, 250e3, distance);
    let leafy = select(0.9, 2.0, canopy * (1.0 - space) > dither * 0.98 + 0.01);
    return Gbuffer(vec4f(albedo, max(hollow * open_ * (1.0 - 0.5 * litter), 0.02)), vec4f(shaded, leafy));
}
