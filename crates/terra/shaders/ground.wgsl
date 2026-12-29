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

fn tiled(p: vec3f, wave: f32, seed: i32) -> f32 {
    // `p` repeats every 1024 m; wrap the lattice so the noise does too.
    let q = p / wave;
    let cell = vec3<i32>(floor(q));
    let n = i32(1024.0 / wave);
    let f = fract(q);
    let u = f * f * (3.0 - 2.0 * f);
    var v = 0.0;
    for (var k = 0; k < 8; k++) {
        let o = vec3(k & 1, (k >> 1u) & 1, k >> 2u);
        let c = ((cell + o) % n + n) % n;
        let w = mix(1.0 - u, u, vec3f(o));
        v += hash3(c + seed).x * w.x * w.y * w.z;
    }
    return v;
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
    let n = normalize(data.xyz);
    let steep = 1.0 - dot(n, up);
    let crease = data.w;
    let uv = t.uv + in.angle * t.uv_scale;
    let climate = textureSampleLevel(bake_climate, linear, uv, t.face, 0.0);
    let life = textureSampleLevel(bake_ground, linear, uv, t.face, 0.0);
    let base = textureSampleLevel(bake_height, linear, uv, t.face, 0.0).x;
    let temperature = climate.x - 0.0062 * (in.height - max(base, 0.0));

    // Material weights.
    let p = t.origin + q + up * in.height;
    let distance = length(in.at);
    let mottled = tiled(p, 64.0, 3) * 0.6 + tiled(p, 16.0, 5) * 0.4;
    let fine = tiled(p, 2.0, 9) * 0.5 + tiled(p, 0.5, 11) * 0.5;
    let detail = mix(fine, 0.5, smoothstep(60.0, 600.0, distance));
    let patchy = mix(mottled, 0.5, smoothstep(4000.0, 30000.0, distance));
    let wet = climate.y;
    let cover = clamp(life.x + life.y, 0.0, 1.0);
    let rock = smoothstep(0.16, 0.34, steep + (patchy - 0.5) * 0.12 - crease * 0.03 + smoothstep(-2.0, -9.0, temperature) * 0.12);
    let trees = clamp(life.x * 1.25 - crease * -0.25 + (patchy - 0.5) * 0.5, 0.0, 1.0)
        * smoothstep(-3.0, 3.0, temperature) * (1.0 - smoothstep(0.22, 0.4, steep));
    let grass = clamp(cover * 1.2 + 0.15 * -crease, 0.0, 1.0) * smoothstep(-7.0, 1.0, temperature);

    let sand = mix(vec3f(0.42, 0.30, 0.18), vec3f(0.30, 0.20, 0.13), life.w);
    let dirt = mix(sand, vec3f(0.17, 0.12, 0.08), smoothstep(0.2, 0.9, wet));
    let stone = mix(vec3f(0.22, 0.20, 0.18), vec3f(0.30, 0.25, 0.20), life.w) * (0.75 + 0.5 * patchy);
    let meadow = mix(vec3f(0.17, 0.15, 0.055), vec3f(0.062, 0.096, 0.026), smoothstep(0.35, 1.2, wet));
    let forest = mix(vec3f(0.036, 0.058, 0.018), vec3f(0.018, 0.036, 0.016), smoothstep(14.0, 2.0, temperature));
    var albedo = mix(dirt, meadow * (0.8 + 0.4 * patchy), grass);
    albedo = mix(albedo, forest, trees * 0.9);
    albedo = mix(albedo, stone, rock);
    let beach = (1.0 - smoothstep(1.5, 6.0 + 4.0 * patchy, in.height)) * (1.0 - rock);
    albedo = mix(albedo, vec3f(0.46, 0.38, 0.26), beach);
    albedo *= 0.7 + 0.6 * detail;
    let snow_line = smoothstep(-1.0, -4.5, temperature + (patchy - 0.5) * 3.0 + crease * 1.2);
    let snow = max(snow_line * (1.0 - smoothstep(0.30, 0.5, steep)), smoothstep(5.0, 60.0, life.z) * (1.0 - smoothstep(0.35, 0.6, steep)));
    albedo = mix(albedo, vec3f(0.82, 0.86, 0.90), snow);
    if (in.height < 0.0) { albedo = mix(vec3f(0.36, 0.31, 0.22), vec3f(0.10, 0.11, 0.10), smoothstep(0.0, -120.0, in.height)); }
    let hollow = clamp(1.0 + min(crease, 0.0) * 0.45, 0.0, 1.0);
    return Gbuffer(vec4f(albedo, hollow), vec4f(n, mix(0.9, 0.6, snow)));
}
