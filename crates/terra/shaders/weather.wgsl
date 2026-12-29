// Painted once at startup: planet-wide weather, and the 3D noise that shapes clouds.
//!include noise

@group(0) @binding(0) var bake_climate: texture_2d_array<f32>;
@group(0) @binding(1) var bake_height: texture_2d_array<f32>;
@group(0) @binding(2) var linear: sampler;
@group(0) @binding(3) var weather_out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(4) var shape_out: texture_storage_3d<rgba8unorm, write>;

const QUARTER_PI: f32 = 0.78539816339;

fn noise(p: vec3f, seed: i32) -> f32 {
    let c = floor(p);
    return noised(vec3<i32>(c) + seed * 57, p - c).x;
}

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

fn face_direction(face: u32, uv: vec2f) -> vec3f {
    let t = tan((uv * 2.0 - 1.0) * QUARTER_PI);
    switch face {
        case 0u: { return normalize(vec3f(1.0, t.x, t.y)); }
        case 1u: { return normalize(vec3f(-1.0, -t.x, t.y)); }
        case 2u: { return normalize(vec3f(-t.x, 1.0, t.y)); }
        case 3u: { return normalize(vec3f(t.x, -1.0, t.y)); }
        case 4u: { return normalize(vec3f(-t.y, t.x, 1.0)); }
        default: { return normalize(vec3f(t.y, t.x, -1.0)); }
    }
}

fn turn(p: vec3f, axis: vec3f, angle: f32) -> vec3f {
    return p * cos(angle) + cross(axis, p) * sin(angle) + axis * dot(axis, p) * (1.0 - cos(angle));
}

// r: low cloud, g: how tall it builds, b: high ice cloud.
@compute @workgroup_size(8, 8)
fn weather(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = f32(textureDimensions(weather_out).x);
    let uv = (vec2f(id.xy) + 0.5) / size;
    let d = face_direction(id.z, uv);
    let bake = f32(textureDimensions(bake_climate).x);
    let at = (uv * (bake - 4.0) + 2.0) / bake;
    let rain = textureSampleLevel(bake_climate, linear, at, id.z, 0.0).y;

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
    textureStore(weather_out, id.xy, id.z, vec4f(low, tall, high, 1.0));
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
