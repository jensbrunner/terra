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
    return textureSampleLevel(land_height, linear, at.uv, at.face, 0.0).x;
}

// Water of the rivers around a point, log2 of km² of rain. The cells are 10 km wide and a river runs from corner
// to corner of them, so the strongest of a few places nearby counts, or it would break into dashes.
fn flow_at(d: vec3f, x: vec3f, y: vec3f) -> f32 {
    var most = 0.0;
    for (var k = 0; k < 8; k++) {
        let way = array(vec2f(1.0, 0.0), vec2f(0.7, 0.7), vec2f(0.0, 1.0), vec2f(-0.7, 0.7),
            vec2f(-1.0, 0.0), vec2f(-0.7, -0.7), vec2f(0.0, -1.0), vec2f(0.7, -0.7))[k] * 4500.0 / RADIUS;
        let at = face_uv(normalize(d + x * way.x + y * way.y));
        most = max(most, textureSampleLevel(land_climate, linear, at.uv, at.face, 0.0).z);
    }
    return most;
}

fn soft(p: vec3f, seed: i32) -> f32 {
    let c = floor(p);
    return noised(vec3<i32>(c) + seed * 57, p - c).x;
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
    let h = textureSampleLevel(land_height, linear, at.uv, at.face, 0.0).x;
    var climate = climate_of(textureSampleLevel(land_climate, linear, at.uv, at.face, 0.0));
    climate.warmth -= chill_at(d);
    let soil = soil_of(textureSampleLevel(land_ground, linear, at.uv, at.face, 0.0));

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

    // What is smaller than a pixel would show as a grid.
    let wander = stray(d) * (1.0 - smoothstep(300.0, 1200.0, level * 1000.0 / frame.focal));
    let broad = soft(d * 40.0, 5) * 0.4 + wander.y;
    let small = soft(d * 700.0, 6) * 0.5;
    let patches = soft(d * 160.0, 7) * 0.30 + soft(d * 90.0, 8) * 0.25 + broad * 0.4;
    let steep = clamp(length(slope) * 2.6, 0.0, 0.5);
    let here = Place(h, steep, select(clamp(hollow * 0.0025, -1.0, 1.0), 3.0, h > 0.0 && soil.ice > 120.0), -1.0, climate, soil, h, broad, patches * 0.35, small * 0.3);
    let c = cover_now(cover_at(here), here, d);

    // Rivers, drawn wider than they are, with their green banks. On these maps they stand where the
    // mark of the ice will.
    let flow = flow_at(normalize(d + (x * soft(d * 260.0, 31) + y * soft(d * 260.0, 47)) * 0.0011), x, y);
    let river = smoothstep(14.0, 16.5, flow) * step(1.0, h) * smoothstep(-6.0, 0.0, climate.warmth);
    let banks = smoothstep(11.5, 14.5, flow) * step(1.0, h) * smoothstep(0.0, 8.0, climate.warmth);
    // Scattered trees darken grassland long before it becomes a wood.
    let park = mix(c.turf, c.leaves * 0.9, clamp(soil.trees * 1.1 + patches * 0.3, 0.0, 0.8) * (1.0 - c.wooded));
    var albedo = mix(c.earth, park, clamp(c.growth * 1.35, 0.0, 0.95));
    albedo = mix(albedo, c.stone, max(c.rock, c.scree * 0.7));
    albedo = mix(albedo, c.leaves * 0.62, c.wooded * (1.0 - c.rock));
    albedo = mix(albedo, vec3f(0.40, 0.33, 0.22), c.shore * 0.35);
    albedo = mix(albedo, vec3f(0.80, 0.84, 0.88), max(c.snow, c.iced * 0.8) * (1.0 - 0.55 * c.wooded));
    if (h < 0.0) {
        albedo = mix(vec3f(0.30, 0.26, 0.18), vec3f(0.09, 0.10, 0.09), smoothstep(0.0, -240.0, h));
    }
    albedo = mix(albedo, c.turf * 0.8, banks * 0.45 * (1.0 - c.wooded));
    albedo = mix(albedo, vec3f(0.035, 0.075, 0.09), river * 0.8);
    let shade = clamp(1.0 - max(hollow, 0.0) * 0.0011, 0.35, 1.0);
    var out: Out;
    out.albedo = vec4f(albedo, shade);
    out.normal = vec4f(n, 0.9);
    let clip = frame.clip_from_view * vec4f(ray * level * 1000.0, 1.0);
    out.depth = clip.z / clip.w;
    return out;
}
