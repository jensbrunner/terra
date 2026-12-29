// Planet-wide weather, painted once per world, and the 3D noise that shapes clouds.
//!include noise
//!include sphere
//!include maps

@group(0) @binding(0) var land_climate: texture_2d_array<f32>;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(3) var land_height: texture_2d_array<f32>;
@group(0) @binding(2) var weather_out: texture_storage_2d_array<rgba8unorm, write>;
@group(2) @binding(0) var shape_out: texture_storage_3d<rgba8unorm, write>;

fn fbm(p: vec3f, octaves: i32, seed: i32) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < octaves; i++) {
        s += noise(q, seed + i) * a;
        a *= 0.55;
        q *= 2.03;
    }
    return s;
}

fn turn(p: vec3f, axis: vec3f, angle: f32) -> vec3f {
    return p * cos(angle) + cross(axis, p) * sin(angle) + axis * dot(axis, p) * (1.0 - cos(angle));
}

fn map_uv(d: vec3f) -> vec3f {
    let at = locate(d);
    let size = f32(textureDimensions(land_height).x);
    return vec3f(((at.uv * 0.5 + 0.5) * (size - 2.0 * f32(GUTTER)) + f32(GUTTER)) / size, f32(at.face));
}

fn height_at(d: vec3f) -> f32 {
    let at = map_uv(normalize(d));
    return textureSampleLevel(land_height, linear, at.xy, u32(at.z), 0.0).x;
}

// r: low cloud, g: how tall it builds, b: high ice cloud, a: what lies below, from cold sea at 0 over warm
// sea at 0.45 to land from 0.7, 1 being hot land.
@compute @workgroup_size(8, 8)
fn weather(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = f32(textureDimensions(weather_out).x);
    let uv = (vec2f(id.xy) + 0.5) / size;
    let d = face_direction(id.z, uv * 2.0 - 1.0);
    let map = f32(textureDimensions(land_climate).x);
    let at = (uv * (map - 2.0 * f32(GUTTER)) + f32(GUTTER)) / map;
    let climate = climate_of(textureSampleLevel(land_climate, linear, at, id.z, 0.0));
    let rain = climate.rain;

    // Storms wind the pattern around their centres, opposite ways in each hemisphere.
    var q = d;
    var storm = 0.0;
    for (var i = 0; i < 26; i++) {
        let h = hash3(vec3(i, 71, 5));
        let side = select(-1.0, 1.0, (i & 1) == 0);
        let z = side * mix(0.30, 0.88, h.x);
        let a = h.y * 6.2831853;
        let c = vec3f(sqrt(1.0 - z * z) * vec2f(cos(a), sin(a)), z);
        let r = length(d - c);
        let reach = mix(0.07, 0.24, h.z * h.z);
        let near = exp(-r * r / (reach * reach));
        q = turn(q, c, side * near * 4.2);
        let arm = smoothstep(0.03, 0.4, r / reach);
        storm = max(storm, near * arm);
    }
    // Zonal winds stretch weather along parallels.
    let along = vec3f(q.xy, q.z * 1.9);
    let bend = vec3f(fbm(along * 4.0, 4, 3), fbm(along * 4.0, 4, 13), fbm(along * 4.0, 4, 23));
    let n = 0.5 + fbm(along * 5.0 + bend * 1.3, 9, 31) * 0.95;
    let cells = 0.5 + fbm(q * 60.0 + bend * 3.0, 5, 47) * 0.9;
    // Dry belts stay clear; wet ones are busy.
    let wet = smoothstep(0.15, 1.9, rain);
    let share = mix(0.20, 0.55, wet) + storm * 0.42;
    let field = n * 0.66 + cells * 0.34;
    let front = smoothstep(1.0 - share - 0.10, 1.0 - share + 0.38, field);
    // Fair-weather cumulus between the fronts.
    let fair = mix(0.12, 0.48, wet) * smoothstep(0.25, 0.75, cells);
    let low = max(front, fair * (1.0 - storm));
    let tall = clamp(smoothstep(0.45, 0.85, n) * smoothstep(0.6, 2.2, rain) + storm * 0.6, 0.0, 1.0);
    let wisps = 0.5 + fbm(vec3f(q.xy * 7.0, q.z * 20.0) + bend * 2.0, 8, 61) * 0.95;
    let high = smoothstep(0.56, 0.95, wisps + storm * 0.12);

    // Wind that climbs a slope makes cloud; behind the crest the air sinks and clears.
    let wind = WIND - d * dot(WIND, d);
    let breeze = wind / max(length(wind), 1e-3) * min(length(wind) * 0.3, 1.0);
    let here = height_at(d);
    let ahead = max(height_at(d + breeze * 0.0030), 0.0);
    let behind = max(height_at(d - breeze * 0.0030), 0.0);
    let climb = smoothstep(150.0, 1500.0, ahead - behind);
    let sink = smoothstep(200.0, 1800.0, behind - ahead);
    // Warm land under air from the sea: islands and coasts wear clouds.
    let land = smoothstep(-20.0, 60.0, here);
    let shore = land * smoothstep(60.0, -20.0, height_at(d - breeze * 0.0060)) * smoothstep(5.0, 22.0, climate.warmth);
    let lifted = clamp(low + climb * mix(0.20, 0.50, wet) + shore * 0.16 - sink * 0.40 * low, 0.0, 1.0);
    let below = mix(0.45 * smoothstep(3.0, 21.0, climate.warmth), mix(0.70, 1.0, smoothstep(0.0, 24.0, climate.warmth)), land);
    textureStore(weather_out, id.xy, id.z, vec4f(lifted, clamp(tall + climb * 0.25, 0.0, 1.0), high, below));
}

fn wrap(c: vec3<i32>, n: i32) -> vec3<i32> { return ((c % n) + n) % n; }

fn tiled(p: vec3f, n: i32, seed: i32) -> f32 {
    let q = p * f32(n);
    let c = vec3<i32>(floor(q));
    let f = q - floor(q);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var v = 0.0;
    for (var k = 0; k < 8; k++) {
        let o = vec3(k & 1, (k >> 1u) & 1, k >> 2u);
        let g = hash3(wrap(c + o, n) + seed * 131) * 2.0 - 1.0;
        let w = mix(1.0 - u, u, vec3f(o));
        v += dot(g, f - vec3f(o)) * w.x * w.y * w.z;
    }
    return v;
}

fn puffs(p: vec3f, n: i32, seed: i32) -> f32 {
    let q = p * f32(n);
    let c = vec3<i32>(floor(q));
    var near = 9.0;
    for (var k = 0; k < 27; k++) {
        let o = vec3(k % 3, (k / 3) % 3, k / 9) - 1;
        let d = q - vec3f(c + o) - hash3(wrap(c + o, n) + seed * 131);
        near = min(near, dot(d, d));
    }
    return 1.0 - clamp(sqrt(near), 0.0, 1.0);
}

// r: billowing body, g: fine puffs, both tileable.
@compute @workgroup_size(4, 4, 4)
fn shape(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3f(id) + 0.5) / 128.0;
    var soft = 0.0;
    var a = 0.5;
    for (var o = 0; o < 5; o++) { soft += tiled(p, 4 << u32(o), 3 + o) * a; a *= 0.5; }
    let body = puffs(p, 5, 11) * 0.60 + puffs(p, 11, 12) * 0.27 + puffs(p, 23, 13) * 0.13;
    let fine = puffs(p, 8, 14) * 0.60 + puffs(p, 16, 15) * 0.28 + puffs(p, 32, 16) * 0.12;
    let base = clamp(body * 0.85 + soft * 0.75 + 0.05, 0.0, 1.0);
    textureStore(shape_out, id, vec4f(base, fine, 0.0, 1.0));
}

// Each level of the noise volume averages the one above it.
@group(1) @binding(0) var finer: texture_3d<f32>;
@group(1) @binding(1) var coarser: texture_storage_3d<rgba8unorm, write>;

@compute @workgroup_size(4, 4, 4)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec4f(0.0);
    for (var k = 0u; k < 8u; k++) {
        sum += textureLoad(finer, id * 2u + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u), 0);
    }
    textureStore(coarser, id, sum / 8.0);
}

// Distance to the nearest of points strewn one to a cell, tileable: round bumps with sharp creases between.
fn bumps(p: vec3f, n: i32, seed: i32) -> f32 { return 1.0 - puffs(p, n, seed); }

// What eats into the skin of cloud bodies. r: frays it, g: leaves it in heaps.
@compute @workgroup_size(4, 4, 4)
fn detail(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3f(id) + 0.5) / 128.0;
    let heap = bumps(p, 5, 21) * 0.52 + bumps(p, 11, 22) * 0.30 + bumps(p, 23, 23) * 0.18;
    // Threads: the same, drawn out along a slow swirl.
    let bend = vec3f(tiled(p, 4, 31), tiled(p, 4, 32), tiled(p, 4, 33)) * 0.16
        + vec3f(tiled(p, 9, 34), tiled(p, 9, 35), tiled(p, 9, 36)) * 0.06;
    let q = p + bend;
    let fray = puffs(q, 6, 24) * 0.50 + puffs(q, 13, 25) * 0.30 + puffs(q, 27, 26) * 0.20;
    textureStore(shape_out, id, vec4f(fray, heap, 0.0, 1.0));
}
