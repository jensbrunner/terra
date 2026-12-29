// The planet's weather as the clouds read it, painted from the moving air, and the 3D noise that shapes clouds.
//!include aloft

struct Job { face: u32, row: u32, dt: f32, time: f32, day: i32, part: f32, spare: vec2f };
@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var winds: texture_2d_array<f32>;
@group(0) @binding(2) var land_height: texture_2d_array<f32>;
@group(0) @binding(3) var land_climate: texture_2d_array<f32>;
@group(0) @binding(4) var linear: sampler;
@group(0) @binding(5) var repeat: sampler;
@group(0) @binding(6) var moisture: texture_2d_array<f32>;
@group(0) @binding(7) var cloud_shape: texture_3d<f32>;
@group(0) @binding(8) var weather_out: texture_storage_2d_array<rgba8unorm, write>;
@group(2) @binding(0) var shape_out: texture_storage_3d<rgba8unorm, write>;

fn height_at(d: vec3f) -> f32 {
    let at = gutter_uv(normalize(d), f32(textureDimensions(land_height).x));
    return textureSampleLevel(land_height, linear, at.xy, u32(at.z), 0.0).x;
}

fn moisture_at(d: vec3f) -> vec4f {
    let size = f32(textureDimensions(moisture).x);
    let at = gutter_uv(d, size);
    let layer = u32(at.z);
    let t = cubic_taps(at.xy * size);
    let low = mix(textureSampleLevel(moisture, linear, t.low / size, layer, 0.0),
        textureSampleLevel(moisture, linear, vec2f(t.high.x, t.low.y) / size, layer, 0.0), t.share.x);
    let up = mix(textureSampleLevel(moisture, linear, vec2f(t.low.x, t.high.y) / size, layer, 0.0),
        textureSampleLevel(moisture, linear, t.high / size, layer, 0.0), t.share.x);
    return mix(low, up, t.share.y);
}

const RIDE: f32 = 36000.0;           // seconds a pattern is carried before a fresh one takes over

// Noise that rides on the wind and is drawn out by it: two patterns, each fading before it is torn to threads.
// x: some 200 km wide, y: some 40 km, z: threads along the wind.
fn ridden(d: vec3f, wind: vec3f, salt: i32) -> vec3f {
    var sum = vec3f(0.0);
    for (var k = 0; k < 2; k++) {
        let age = job.time / RIDE + 0.5 * f32(k);
        let share = 1.0 - abs(fract(age) * 2.0 - 1.0);
        let p = d - wind * (fract(age) * RIDE / RADIUS) + hash3(vec3(i32(floor(age)) % 4096, k, salt)) * 7.0;
        let wide = textureSampleLevel(cloud_shape, repeat, p * 3.1, 1.0).r;
        let fine = textureSampleLevel(cloud_shape, repeat, vec3f(p.y + p.x, p.y - p.x, p.z + p.x) * 9.7, 0.0).r;
        sum += vec3f(wide, fine, 0.0) * share;
    }
    return sum;
}

// r: low cloud, g: how tall it builds, b: high ice cloud, a: what lies below, from cold sea at 0 over warm
// sea at 0.45 to land from 0.7, 1 being hot land.
@compute @workgroup_size(8, 8)
fn weather(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = f32(textureDimensions(weather_out).x);
    let texel = vec2(id.x, id.y + job.row);
    let d = face_direction(job.face, (vec2f(texel) + 0.5) / size * 2.0 - 1.0);
    let map = gutter_uv(d, f32(textureDimensions(land_climate).x));
    let climate = climate_of(textureSampleLevel(land_climate, linear, map.xy, u32(map.z), 0.0));
    let wind = wind_at(d, false);
    let aloft = wind_at(d, true);
    let held = moisture_at(d);
    let wet = wetness(climate.rain);
    let grain = (ridden(d, mix(wind.xyz, aloft.xyz, 0.30), 0) - 0.5) * 2.0;

    let share = held.x / holds(aloft.w) * (1.0 + 0.25 * clamp(held.z, -2.0, 3.0));
    let ragged = share + grain.x * 0.22 + grain.y * 0.16;
    let front = smoothstep(0.62, 0.90, ragged + 0.10 * clamp(held.z, -2.0, 2.0));
    // Fair-weather heaps between the fronts.
    let fair = 0.50 * smoothstep(0.30, 0.95, share + grain.x * 0.45 + grain.y * 0.30);
    let low = max(front, fair);
    let tall = clamp(held.w * (1.0 + 0.8 * grain.x + 0.5 * grain.y) * smoothstep(0.75, 1.05, ragged), 0.0, 1.0);
    let threads = (ridden(d, aloft.xyz, 1) - 0.5) * 2.0;
    // Ice blown out of storms, and streaks of its own where the wind aloft is strong or the air is moist.
    let streaks = smoothstep(0.0, 0.9, threads.x + 0.6 * threads.y + 0.35 * smoothstep(8.0, 32.0, length(aloft.xyz)) + 0.5 * (share - 0.6));
    let high = max(smoothstep(0.03, 0.60, held.y * (1.0 + 0.7 * threads.x + 0.35 * threads.y)), 0.75 * streaks);

    // Wind that climbs a slope makes cloud; behind the crest the air sinks and clears.
    let speed = length(wind.xyz);
    let breeze = wind.xyz / max(speed, 1e-3) * min(speed * 0.2, 1.0);
    let here = height_at(d);
    // Whole ranges, not each ridge of them, or their clouds look combed.
    let aside = cross(d, breeze) * 0.0022;
    var ahead = 0.0;
    var behind = 0.0;
    for (var k = -1; k <= 1; k++) {
        ahead += (max(height_at(d + breeze * 0.0030 + aside * f32(k)), 0.0) + max(height_at(d + breeze * 0.0055 + aside * f32(k)), 0.0)) / 6.0;
        behind += (max(height_at(d - breeze * 0.0030 + aside * f32(k)), 0.0) + max(height_at(d - breeze * 0.0055 + aside * f32(k)), 0.0)) / 6.0;
    }
    let climb = smoothstep(150.0, 1500.0, ahead - behind);
    let sink = smoothstep(200.0, 1800.0, behind - ahead);
    // Warm land under air from the sea: islands and coasts wear clouds.
    let land = smoothstep(-20.0, 60.0, here);
    let shore = land * smoothstep(60.0, -20.0, height_at(d - breeze * 0.0060)) * smoothstep(5.0, 22.0, climate.warmth);
    let lifted = clamp(low + climb * mix(0.20, 0.50, wet) + shore * 0.16 - sink * 0.40 * low, 0.0, 1.0);
    let below = mix(0.45 * smoothstep(3.0, 21.0, climate.warmth), mix(0.70, 1.0, smoothstep(0.0, 24.0, climate.warmth)), land);
    textureStore(weather_out, texel, job.face, vec4f(lifted, clamp(tall + climb * 0.25, 0.0, 1.0), high, below));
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
