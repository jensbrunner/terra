// Resolves the G-buffer: sun, sky, sea and atmosphere, in linear HDR.
//!include scene
//!include noise
//!include sunlight
@group(1) @binding(1) var gbuffer_albedo: texture_2d<f32>;
@group(1) @binding(2) var gbuffer_normal: texture_2d<f32>;
@group(1) @binding(3) var depth: texture_depth_2d;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

fn wave_normal(at: vec3f, up: vec3f, distance: f32) -> vec3f {
    let p = frame.origin + at;
    var g = vec3f(0.0);
    for (var o = 0u; o < 7u; o++) {
        let wave = 64.0 * exp2(-f32(o));
        let fade = 1.0 - smoothstep(60.0, 250.0, distance / wave);
        if (fade <= 0.0) { continue; }
        let speed = sqrt(9.81 * wave / 6.283) * 0.8;
        let q = (p + frame.wind * speed * frame.time) / wave;
        let cell = floor(q);
        let m = 1024.0 / wave;
        let c = vec3<i32>(cell - floor(cell / m) * m);
        g += noised(c, q - cell).yzw * 0.045 * fade;
    }
    return normalize(up - (g - up * dot(g, up)));
}

fn ggx(n: vec3f, h: vec3f, a: f32) -> f32 {
    let c = max(dot(n, h), 0.0);
    let d = c * c * (a * a - 1.0) + 1.0;
    return a * a / (PI * d * d);
}

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let pixel = vec2<i32>(in.position.xy);
    let ray = view_ray(in.uv - frame.jitter / frame.size);
    let z = textureLoad(depth, pixel, 0);
    let dither = interleaved(in.position.xy, frame.frame);
    let altitude = frame.altitude * 0.001;
    let mu = dot(ray, frame.up);
    var distance = 1e9;
    var color = vec3f(0.0);
    let solid = z > 0.0;
    if (solid) {
        let clip = frame.view_from_clip * vec4f((in.uv.x - frame.jitter.x / frame.size.x) * 2.0 - 1.0, 1.0 - (in.uv.y - frame.jitter.y / frame.size.y) * 2.0, z, 1.0);
        let at = clip.xyz / clip.w;
        distance = length(at);
        let surface = textureLoad(gbuffer_albedo, pixel, 0);
        let packed = textureLoad(gbuffer_normal, pixel, 0);
        let n = packed.xyz;
        let center = frame.up * (RADIUS + frame.altitude) + at;
        let up = normalize(center);
        let height = (length(center) - RADIUS) * 0.001;
        let sun_mu = dot(up, frame.sun);
        let direct = SUN_LIGHT * sun_through(height, sun_mu) * max(0.0, dot(n, frame.sun))
            * sun_visibility(at, n, dither);
        let sky = SUN_LIGHT * sky_irradiance(height, sun_mu);
        let facing = 0.5 + 0.5 * dot(n, up);
        let bounce = (SUN_LIGHT * sun_through(height, sun_mu) * max(sun_mu, 0.0) + sky) * 0.15 * (1.0 - facing);
        color = surface.rgb / PI * (direct + (sky * facing + bounce) * surface.a);
    }

    // The sea is the analytic sphere at sea level, tested against solid ground.
    let sea = hit_level(altitude, mu, 0.0);
    let sea_t = select(sea.x, sea.y, sea.x < 0.0) * 1000.0;
    let deep = select(30000.0, distance - sea_t, solid);
    if (sea_t > 0.0 && frame.altitude > 0.0 && deep > 0.0) {
        let at = ray * sea_t;
        let up = normalize(frame.up * (RADIUS + frame.altitude) + at);
        let n = wave_normal(at, up, sea_t);
        let v = -ray;
        let cosine = clamp(dot(n, v), 0.02, 1.0);
        let fresnel = 0.02 + 0.98 * pow(1.0 - cosine, 5.0) * 0.75;
        let sun_mu = dot(up, frame.sun);
        let sun = SUN_LIGHT * sun_through(0.0, sun_mu);
        let sky = SUN_LIGHT * sky_irradiance(0.0, sun_mu);
        let absorb = vec3f(0.33, 0.062, 0.040);
        let path = deep * (1.0 + 1.0 / max(dot(up, v), 0.15)) * 0.5;
        let clear = exp(-absorb * path);
        let body = (sun * max(sun_mu, 0.0) + sky) * vec3f(0.0025, 0.011, 0.018) * (1.0 - exp(-path * 0.09));
        var bounce = reflect(ray, n);
        bounce = normalize(bounce + up * max(0.0, 0.03 - dot(bounce, up)));
        let rough = mix(0.10, 0.32, smoothstep(200.0, 20000.0, sea_t));
        let h = normalize(v + frame.sun);
        let glint = sun * ggx(n, h, rough * rough + 0.004) * 0.25 / max(cosine, 0.1) * smoothstep(-0.02, 0.05, sun_mu);
        let mirror = sky / PI * (0.75 + 1.1 * pow(1.0 - max(dot(bounce, up), 0.0), 3.0));
        color = color * clear + body;
        color = color * (1.0 - fresnel) + fresnel * mirror + glint * fresnel;
        distance = sea_t;
    }
    let a = air(ray, 0.0, distance * 0.001, 24, dither);
    color = color * a.through + a.light;
    if (distance > 9e8) {
        let c = dot(ray, frame.sun);
        let disc = smoothstep(0.999985, 0.99999, c);
        color += disc * SUN_LIGHT * 900.0 * a.through;
    }
    return vec4f(color, min(distance * 0.001, 6.0e4));       // kilometres fit half floats
}
