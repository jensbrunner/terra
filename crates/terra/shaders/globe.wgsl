// The planet while time moves: one sphere, coloured straight from the maps `epoch.wgsl` paints.
//!include scene
//!include noise
//!include cover

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

struct Out {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @builtin(frag_depth) depth: f32,
};

fn height_of(d: vec3f) -> f32 {
    let at = face_uv(d);
    return textureSampleLevel(bake_height, linear, at.uv, at.face, 0.0).x;
}

fn soft(p: vec3f, seed: i32) -> f32 {
    let c = floor(p);
    return noised(vec3<i32>(c) + seed * 57, p - c).x;
}

// Rafts of dark crust drifting on lava: 0 in the open cracks, 1 in the middle of a raft.
fn rafts(d: vec3f, now: f32) -> f32 {
    var s = 1.0;
    var scale = 5.0;
    let flow = now * 0.02;
    var q = d + 0.10 * vec3f(soft(d * 3.0 + flow, 1), soft(d * 3.0 - flow, 2), soft(d * 3.0 + flow, 3));
    for (var i = 0; i < 5; i++) {
        let v = abs(soft(q * scale + flow * vec3f(0.3, -0.2, 0.25), 10 + i));
        s = min(s, v * (2.2 + f32(i) * 0.9));
        scale *= 2.1;
        q = q.yzx;
    }
    return clamp(s, 0.0, 1.0);
}

@fragment
fn fragment(in: Screen) -> Out {
    let steady = (in.position.xy - frame.jitter) / frame.size;
    let ray = view_ray(steady);
    let mu = dot(ray, frame.up);
    let altitude = frame.altitude * 0.001;
    let flat_ = hit_level(altitude, mu, 0.0).x;
    if (flat_ <= 0.0) { discard; }
    var d = normalize(frame.up * (GROUND_KM + altitude) + ray * flat_);
    let level = hit_level(altitude, mu, height_of(d) * 0.001).x;
    if (level <= 0.0) { discard; }
    d = normalize(frame.up * (GROUND_KM + altitude) + ray * level);
    let at = face_uv(d);
    let h = textureSampleLevel(bake_height, linear, at.uv, at.face, 0.0).x;
    let climate = textureSampleLevel(bake_climate, linear, at.uv, at.face, 0.0);
    let life = textureSampleLevel(bake_ground, linear, at.uv, at.face, 0.0);

    let e = max(10000.0, level * 1000.0 / frame.focal) / RADIUS;
    let x = normalize(select(cross(vec3f(0.0, 0.0, 1.0), d), vec3f(0.0, 1.0, 0.0), abs(d.z) > 0.9999));
    let y = cross(d, x);
    let hx = vec2f(height_of(normalize(d - x * e)), height_of(normalize(d + x * e)));
    let hy = vec2f(height_of(normalize(d - y * e)), height_of(normalize(d + y * e)));
    let slope = vec2f(hx.y - hx.x, hy.y - hy.x) / (2.0 * e * RADIUS);
    // Land this coarse has lost its steep sides; make up for them, or ranges look like stains.
    let tilt = slope * 4.5;
    let n = normalize(d - x * tilt.x - y * tilt.y);
    let hollow = (hx.x + hx.y + hy.x + hy.y) * 0.25 - h;

    let now = frame.era.y;
    let wander = stray(d);
    let broad = soft(d * 40.0, 5) * 0.4 + wander.y;
    let small = soft(d * 700.0, 6) * 0.5;
    let patches = soft(d * 160.0, 7) * 0.30 + soft(d * 90.0, 8) * 0.25 + broad * 0.4;
    let steep = clamp(length(slope) * 2.6, 0.0, 0.5);
    let c = cover_at(Place(h, steep, clamp(hollow * 0.0025, -1.0, 1.0), -1.0, climate, life, h, broad, patches * 0.35, small * 0.3));

    // Before there was oxygen in the air, rock was grey; then iron rusted, and the land turned red.
    let rust = smoothstep(2150.0, 2500.0, now);
    let bare = 1.0 - smoothstep(4050.0, 4250.0, now);
    // Every rock has its own colour; basins are pale with dust and salt, high ground is dark and bare.
    let kindred = smoothstep(0.25, 0.75, life.w + broad * 0.5);
    let dust = smoothstep(900.0, 100.0, h + patches * 700.0) * smoothstep(1.1, 0.25, climate.y);
    var old = mix(vec3f(0.062, 0.060, 0.060), vec3f(0.150, 0.128, 0.108), kindred);
    old = mix(old, vec3f(0.20, 0.185, 0.16), dust * 0.6);
    var red = mix(vec3f(0.165, 0.070, 0.040), vec3f(0.330, 0.165, 0.085), kindred);
    red = mix(red, vec3f(0.44, 0.31, 0.19), dust * 0.75);
    let raw = mix(old, red, rust) * (1.0 + broad * 0.35 + patches * 0.5) * mix(1.0, 0.72, smoothstep(800.0, 3500.0, h));
    var earth = mix(c.earth, raw, bare * 0.8);
    var stone = mix(c.stone, raw * vec3f(0.85, 0.9, 1.0), bare * 0.6);
    // Scattered trees darken grassland long before it becomes a wood.
    let park = mix(c.turf, c.leaves * 0.9, clamp(life.x * 1.1 + patches * 0.3, 0.0, 0.8) * (1.0 - c.wooded));
    var albedo = mix(earth, park, clamp(c.growth * 1.35, 0.0, 0.95));
    albedo = mix(albedo, stone, max(c.rock, c.scree * 0.7));
    albedo = mix(albedo, c.leaves * 0.62, c.wooded * (1.0 - c.rock));
    albedo = mix(albedo, vec3f(0.40, 0.33, 0.22), c.shore * 0.35);
    albedo = mix(albedo, vec3f(0.80, 0.84, 0.88), c.snow);
    if (h < 0.0) {
        albedo = mix(vec3f(0.30, 0.26, 0.18), vec3f(0.09, 0.10, 0.09), smoothstep(0.0, -60.0, h));
    }
    var kind = 0.9;
    let molten = frame.era.z;
    if (molten > 0.0) {
        let raft = rafts(d, now);
        // Crust thickens from the middle of each raft; last to close are the cracks between them.
        let open = 1.0 - smoothstep(molten * 0.55 - 0.04, molten * 0.55 + 0.10, raft);
        let glow = max(open * (0.55 + 0.45 * smoothstep(0.35, 0.0, raft)), molten * molten * 0.25);
        albedo = mix(albedo, vec3f(0.035, 0.031, 0.030) * (1.0 + 0.8 * broad), smoothstep(0.0, 0.25, molten));
        kind = 3.0 + glow;
    }
    let shade = clamp(1.0 - max(hollow, 0.0) * 0.0011, 0.35, 1.0);
    var out: Out;
    out.albedo = vec4f(albedo, shade);
    out.normal = vec4f(n, kind);
    let clip = frame.clip_from_view * vec4f(ray * level * 1000.0, 1.0);
    out.depth = clip.z / clip.w;
    return out;
}
