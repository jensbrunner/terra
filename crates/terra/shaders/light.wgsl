// Resolves the G-buffer: sun, sky, sea and atmosphere, in linear HDR.
//!include cloud
//!include noise
//!include sunlight
@group(1) @binding(1) var gbuffer_albedo: texture_2d<f32>;
@group(1) @binding(2) var gbuffer_normal: texture_2d<f32>;
@group(1) @binding(3) var depth: texture_depth_2d;
@group(1) @binding(4) var cloud_light: texture_2d<f32>;
@group(1) @binding(5) var cloud_place: texture_2d<f32>;

// The half-size cloud sheet, taking only texels whose background is as far away as ours.
struct Cloud { light: vec4f, place: f32 };
fn cloud_over(position: vec2f, scene: f32) -> Cloud {
    let size = vec2<i32>(textureDimensions(cloud_light));
    let q = position * 0.5 - 0.5;
    let base = floor(q);
    let f = q - base;
    var sum = vec4f(0.0);
    var place = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let at = clamp(vec2<i32>(base) + o, vec2(0), size - 1);
        let p = textureLoad(cloud_place, at, 0).xy;
        let near = abs(p.y - scene) / max(scene, 0.01);
        let g = mix(1.0 - f, f, vec2f(o));
        let w = (g.x * g.y + 0.001) / (1e-3 + near * near);
        sum += textureLoad(cloud_light, at, 0) * w;
        place += p.x * w;
        weight += w;
    }
    return Cloud(sum / weight, place / weight);
}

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

// Light leaving a water surface. `below` is the lit bed, `path` metres of water in front of it.
fn water(at: vec3f, up: vec3f, ray: vec3f, below: vec3f, path: f32, shadow: f32, murk: f32, rough_min: f32, calm: f32) -> vec3f {
    let distance = length(at);
    let n = normalize(mix(wave_normal(at, up, distance), up, calm));
    let v = -ray;
    let cosine = clamp(dot(n, v), 0.02, 1.0);
    let fresnel = 0.02 + 0.98 * pow(1.0 - cosine, 5.0) * 0.8;
    let sun_mu = dot(up, frame.sun);
    let height = (length(frame.up * (RADIUS + frame.altitude) + at) - RADIUS) * 0.001;
    let sun = SUN_LIGHT * sun_through(height, sun_mu) * shadow;
    let sky = SUN_LIGHT * sky_irradiance(height, sun_mu);
    let absorb = mix(vec3f(0.33, 0.062, 0.040), vec3f(0.55, 0.32, 0.45), murk);
    let clear = exp(-absorb * path);
    let glow = mix(vec3f(0.0020, 0.0090, 0.0165), vec3f(0.020, 0.024, 0.013), murk);
    let body = (sun * max(sun_mu, 0.0) + sky) * glow * (1.0 - exp(-path * mix(0.09, 0.5, murk)));
    var bounce = reflect(ray, n);
    bounce = normalize(bounce + up * max(0.0, 0.03 - dot(bounce, up)));
    let rough = max(rough_min, mix(0.10, 0.30, smoothstep(200.0, 20000.0, distance)));
    let h = normalize(v + frame.sun);
    let glint = sun * ggx(n, h, rough * rough + 0.004) * 0.25 / max(cosine, 0.1) * smoothstep(-0.02, 0.05, sun_mu);
    let mirror = sky / PI * (0.75 + 1.1 * pow(1.0 - max(dot(bounce, up), 0.0), 3.0));
    let color = below * clear + body;
    return color * (1.0 - fresnel) + fresnel * mirror + glint * fresnel;
}

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let pixel = vec2<i32>(in.position.xy);
    let steady = in.uv - frame.jitter / frame.size;
    let ray = view_ray(steady);
    let z = textureLoad(depth, pixel, 0);
    let dither = interleaved(in.position.xy, frame.frame);
    let altitude = frame.altitude * 0.001;
    let mu = dot(ray, frame.up);
    var distance = 1e9;
    var color = vec3f(0.0);
    let solid = z > 0.0;
    if (solid) {
        let clip = frame.view_from_clip * vec4f(steady.x * 2.0 - 1.0, 1.0 - steady.y * 2.0, z, 1.0);
        let at = clip.xyz / clip.w;
        distance = length(at);
        let surface = textureLoad(gbuffer_albedo, pixel, 0);
        let packed = textureLoad(gbuffer_normal, pixel, 0);
        let n = packed.xyz;
        let center = frame.up * (RADIUS + frame.altitude) + at;
        let up = normalize(center);
        let height = (length(center) - RADIUS) * 0.001;
        let sun_mu = dot(up, frame.sun);
        let sun = SUN_LIGHT * sun_through(height, sun_mu);
        let leafy = packed.w > 1.5;
        var shadow = sun_visibility(at, select(n, frame.sun, leafy), dither);
        var open = 1.0;
        if (sun_mu > -0.05) { open = cloud_shadow(at, height * 1000.0, up); }
        shadow *= open;
        // Under cloud the light turns soft and grey instead of vanishing.
        let sky = SUN_LIGHT * sky_irradiance(height, sun_mu) * mix(0.55, 1.0, open)
            + sun * max(sun_mu, 0.0) * 0.30 * (1.0 - open);
        if (surface.a == 0.0) {
            let bed = vec3f(0.16, 0.13, 0.09) / PI * (sun * shadow * max(sun_mu, 0.0) + sky);
            color = water(at, up, ray, bed, -packed.w * 2.0, shadow, 0.45, 0.12, 0.6);
        } else {
            let facing = 0.5 + 0.5 * dot(n, up);
            let bounce = (sun * max(sun_mu, 0.0) + sky) * 0.15 * (1.0 - facing);
            // Light among leaves has been filtered by other leaves.
            let around = select(sky, mix(sky, vec3f(dot(sky, vec3f(0.25, 0.6, 0.15))), 0.5) * 1.5, leafy);
            let facing_sun = dot(n, frame.sun);
            // Leaves scatter light around the edge and glow when lit from behind.
            let soft = max(0.0, (facing_sun + 0.35) / 1.35) * 0.85
                + 0.22 * pow(max(dot(ray, frame.sun), 0.0), 3.0) * (0.4 + 0.6 * max(-facing_sun, 0.0));
            color = surface.rgb / PI * (sun * shadow * select(max(0.0, facing_sun), soft, leafy)
                + (around * facing + bounce) * surface.a);
        }
    }

    // The sea is the analytic sphere at sea level, tested against solid ground.
    let sea = hit_level(altitude, mu, 0.0);
    let sea_t = select(sea.x, sea.y, sea.x < 0.0) * 1000.0;
    let deep = select(30000.0, distance - sea_t, solid);
    if (sea_t > 0.0 && frame.altitude > 0.0 && deep > 0.0) {
        let at = ray * sea_t;
        let up = normalize(frame.up * (RADIUS + frame.altitude) + at);
        let path = deep * (1.0 + 1.0 / max(dot(up, -ray), 0.15)) * 0.5;
        color = water(at, up, ray, color, path, sun_visibility(at, up, dither) * cloud_shadow(at, 0.0, up), 0.0, 0.0, 0.0);
        distance = sea_t;
    }
    var a = air(ray, 0.0, distance * 0.001, 24, dither);
    // Thin the haze over the ground from space, as graded photographs do.
    if (distance < 9e8) { a.light *= mix(1.0, 0.38, smoothstep(10.0, 250.0, altitude)); }
    color = color * a.through + a.light;
    if (distance > 9e8) {
        let c = dot(ray, frame.sun);
        let disc = smoothstep(0.999985, 0.99999, c);
        color += disc * SUN_LIGHT * 900.0 * a.through;
    }
    let cloud = cloud_over(in.position.xy, min(distance * 0.001, 6.0e4));
    color = color * cloud.light.a + cloud.light.rgb;
    // Clouds in front of the sky move with their own distance.
    let place = select(distance * 0.001, min(distance * 0.001, cloud.place), cloud.light.a < 0.6);
    return vec4f(color, min(place, 6.0e4));                 // kilometres fit half floats
}
