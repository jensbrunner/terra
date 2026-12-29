// Bind group 0, shared by every drawing and screen pass.
//!include atmosphere
//!include sphere
//!include maps

struct Frame {
    clip_from_view: mat4x4f,         // camera-relative planet axes to clip, jittered
    view_from_clip: mat4x4f,
    previous_clip: mat4x4f,          // current camera-relative position to last frame's clip
    shadow_clip: array<mat4x4f, CASCADES>,
    shadow_texel: array<vec4f, CASCADES>,  // x: metres per texel of each cascade
    up: vec3f, altitude: f32,        // metres above sea level
    sun: vec3f, time: f32,
    size: vec2f, jitter: vec2f,
    origin: vec3f, frame: u32,       // camera position modulo 1024 m
    exposure: f32, focal: f32, delta: f32, flags: u32,
    wind: vec3f, clearance: f32,
    drift: vec4f,
    show: vec4f,                     // amount of cloud, plates shown 0..1, turn of the sky as sine and cosine
    year: vec4f,                     // northern summer -1..1, northern autumn -1..1, cold of an ice age in degrees
    sky: vec4f,                      // the two paintings of the weather that are seen, and how far one has become the other
    moved: vec4f,                    // how far the wind carried the clouds since the frame before, metres
};

struct Tile {
    center: vec3f, layer: u32,
    normal: vec3f, half: f32,
    u: vec3f, au: f32,
    v: vec3f, av: f32,
    origin: vec3f, face: u32,        // tile centre modulo 1024 m
    morph: vec2f, size: f32, texel: f32,
    uv: vec2f, uv_scale: f32, level: f32,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> tiles: array<Tile>;
@group(0) @binding(2) var heights: texture_2d_array<f32>;
@group(0) @binding(3) var normals: texture_2d_array<f32>;
@group(0) @binding(4) var land_height: texture_2d_array<f32>;
@group(0) @binding(5) var land_climate: texture_2d_array<f32>;
@group(0) @binding(6) var land_ground: texture_2d_array<f32>;
@group(0) @binding(7) var transmittance: texture_2d<f32>;
@group(0) @binding(8) var multi: texture_2d<f32>;
@group(0) @binding(9) var irradiance: texture_2d<f32>;
@group(0) @binding(10) var linear: sampler;
@group(0) @binding(11) var repeat: sampler;
@group(0) @binding(12) var compare: sampler_comparison;
@group(0) @binding(13) var materials: texture_2d_array<f32>;

const SUN_LIGHT: vec3f = vec3f(20.0, 19.4, 18.6);
fn sphere_offset(t: Tile, d: vec2f) -> vec3f {
    return face_offset(t.normal, t.u, t.v, t.au, t.av, d);
}

// Cube face and gutter-aware UV of a direction, for the baked maps.
struct FaceUv { uv: vec2f, face: u32 };
fn face_uv(d: vec3f) -> FaceUv {
    let at = locate(d);
    let size = f32(textureDimensions(land_height).x);
    let uv = (at.uv * 0.5 + 0.5) * (size - 2.0 * f32(GUTTER)) + f32(GUTTER);
    return FaceUv(uv / size, at.face);
}

// What the maps say of a place, without their cells showing. Drawing and planting share it.
struct Nature { climate: Climate, soil: Soil, base: f32 };
fn nature_at(uv: vec2f, face: u32) -> Nature {
    let size = vec2f(textureDimensions(land_climate));
    let t = cubic_taps(uv * size);
    var climate = vec4f(0.0);
    var soil = vec4f(0.0);
    var base = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let far = vec2f(f32(k & 1u), f32(k >> 1u));
        let at = mix(t.low, t.high, far) / size;
        let part = mix(1.0 - t.share, t.share, far);
        let w = part.x * part.y;
        climate += textureSampleLevel(land_climate, linear, at, face, 0.0) * w;
        soil += textureSampleLevel(land_ground, linear, at, face, 0.0) * w;
        base += textureSampleLevel(land_height, linear, at, face, 0.0).x * w;
    }
    return Nature(climate_of(climate), soil_of(soil), base);
}

fn sun_through(altitude_km: f32, mu: f32) -> vec3f {
    let r = GROUND_KM + max(altitude_km, 0.0);
    // The solar disc sinks through the horizon over about half a degree.
    let horizon = -sqrt(max(0.0, 1.0 - (GROUND_KM / r) * (GROUND_KM / r)));
    let visible = smoothstep(-0.006, 0.004, mu - horizon);
    if (visible == 0.0) { return vec3f(0.0); }
    let uv = transmittance_uv(r, max(mu, horizon + 1e-4)) * (1.0 - 1.0 / vec2f(256.0, 64.0)) + 0.5 / vec2f(256.0, 64.0);
    return textureSampleLevel(transmittance, linear, uv, 0.0).rgb * visible;
}

fn sky_irradiance(altitude_km: f32, sun_mu: f32) -> vec3f {
    let uv = vec2f((sun_mu + 0.4) / 1.4, sqrt(clamp(altitude_km / 60.0, 0.0, 1.0)));
    return textureSampleLevel(irradiance, linear, uv, 0.0).rgb;
}

// Ray distances (km) to the sphere at `level` km above sea, from `altitude` km.
fn hit_level(altitude: f32, mu: f32, level: f32) -> vec2f {
    let c = (altitude - level) * (2.0 * GROUND_KM + altitude + level);
    let b = (GROUND_KM + altitude) * mu;
    let disc = b * b - c;
    if (disc < 0.0) { return vec2f(-1.0); }
    let s = sqrt(disc);
    let k = -(b + select(-s, s, b >= 0.0));
    if (k == 0.0) { return vec2f(0.0); }
    return vec2f(min(k, c / k), max(k, c / k));
}

struct Air { light: vec3f, through: vec3f };

// In-scattered light and transmittance over `[start, end]` km along a ray.
fn air(direction: vec3f, start: f32, end: f32, steps: i32, dither: f32) -> Air {
    let altitude = frame.altitude * 0.001;
    let mu = dot(direction, frame.up);
    let shell = hit_level(altitude, mu, TOP_KM - GROUND_KM);
    let near = max(start, max(shell.x, 0.0));
    let far = min(end, shell.y);
    if (far <= near) { return Air(vec3f(0.0), vec3f(1.0)); }
    let c = dot(direction, frame.sun);
    let pr = rayleigh_phase(c);
    let pm = mie_phase(c);
    var light = vec3f(0.0);
    var through = vec3f(1.0);
    var last = 0.0;
    for (var i = 0; i < steps; i++) {
        let next = pow((f32(i) + 1.0) / f32(steps), 1.7);
        let t = near + (far - near) * mix(last, next, dither);
        let dt = (far - near) * (next - last);
        last = next;
        let p = frame.up * (GROUND_KM + altitude) + direction * t;
        let r = length(p);
        let h = r - GROUND_KM;
        let sun_mu = dot(p, frame.sun) / r;
        let m = medium(h);
        let ms = textureSampleLevel(multi, linear, vec2f(sun_mu * 0.5 + 0.5, sqrt(clamp(h / (TOP_KM - GROUND_KM), 0.0, 1.0))), 0.0).rgb;
        let source = sun_through(h, sun_mu) * (m.rayleigh * pr + m.mie * pm) + ms * (m.rayleigh + m.mie);
        let step = exp(-m.extinction * dt);
        light += through * source * (1.0 - step) / max(m.extinction, vec3f(1e-7));
        through *= step;
    }
    return Air(light * SUN_LIGHT, through);
}

fn view_ray(uv: vec2f) -> vec3f {
    let p = frame.view_from_clip * vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    return normalize(p.xyz / p.w);
}

fn interleaved(p: vec2f, n: u32) -> f32 {
    let q = p + 5.588238 * f32(n % 64u);
    return fract(52.9829189 * fract(dot(q, vec2f(0.06711056, 0.00583715))));
}

struct Screen { @builtin(position) position: vec4f, @location(0) uv: vec2f };

fn screen_triangle(i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}
