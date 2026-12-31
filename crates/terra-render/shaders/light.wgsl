// Resolves the G-buffer: sun, sky, sea and atmosphere, in linear HDR.
//!include stored
//!include noise
//!include sunlight
//!include sea
//!include season
//!include dome
@group(1) @binding(1) var gbuffer_albedo: texture_2d<f32>;
@group(1) @binding(2) var gbuffer_normal: texture_2d<f32>;
@group(1) @binding(3) var depth: texture_depth_2d;
@group(1) @binding(4) var cloud_light: texture_2d<f32>;
@group(1) @binding(5) var cloud_place: texture_2d<f32>;
@group(1) @binding(10) var mirror: texture_2d<f32>;

// The half-size cloud sheet, taking only texels whose background is as far away as ours.
struct Cloud { light: vec4f, place: f32, shafts: f32 };
fn cloud_over(position: vec2f, scene: f32) -> Cloud {
    let size = vec2<i32>(textureDimensions(cloud_light));
    let q = position * 0.5 - 0.5;
    let base = floor(q);
    let f = q - base;
    var sum = vec4f(0.0);
    var place = 0.0;
    var shafts = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let at = clamp(vec2<i32>(base) + o, vec2(0), size - 1);
        let p = textureLoad(cloud_place, at, 0).xyz;
        let near = abs(p.y - scene) / max(scene, 0.01);
        let g = mix(1.0 - f, f, vec2f(o));
        let w = (g.x * g.y + 0.001) / (1e-3 + near * near);
        sum += textureLoad(cloud_light, at, 0) * w;
        place += p.x * w;
        shafts += p.z * w;
        weight += w;
    }
    return Cloud(sum / weight, place / weight, shafts / weight);
}

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }


fn ggx(n: vec3f, h: vec3f, a: f32) -> f32 {
    let c = max(dot(n, h), 0.0);
    let d = c * c * (a * a - 1.0) + 1.0;
    return a * a / (PI * d * d);
}

fn point_at(uv: vec2f, z: f32) -> vec3f {
    let clip = frame.view_from_clip * vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
    return clip.xyz / clip.w;
}

struct Light { sun: vec3f, sky: vec3f, shadow: f32, up: vec3f, sun_mu: f32 };

fn light_at(at: vec3f, n: vec3f, dither: f32) -> Light {
    let up = normalize(frame.up * (RADIUS + frame.altitude) + at);
    let height = level_of(at);
    let sun_mu = dot(up, frame.sun);
    let sun = SUN_LIGHT * sun_through(height * 0.001, sun_mu);
    var open = 1.0;
    if (sun_mu > -0.05) { open = cloud_shade(at, height, up); }
    // Under cloud the light turns soft and grey instead of vanishing.
    let sky = SUN_LIGHT * sky_irradiance(height * 0.001, sun_mu) * mix(0.55, 1.0, open)
        + sun * max(sun_mu, 0.0) * 0.30 * (1.0 - open);
    return Light(sun, sky, sun_visibility(at, n, dither) * open, up, sun_mu);
}

// Light leaving the solid surface in one pixel. `sunk` is metres of water above it, or negative.
fn solid_light(pixel: vec2<i32>, at: vec3f, ray: vec3f, sunk: f32, dither: f32) -> vec3f {
    let surface = textureLoad(gbuffer_albedo, pixel, 0);
    let packed = textureLoad(gbuffer_normal, pixel, 0);
    let n = packed.xyz;
    let leafy = packed.w > 1.5 && packed.w < 2.5;
    let l = light_at(at, select(n, frame.sun, leafy), dither);
    if (surface.a == 0.0) { return river(at, ray, n, -packed.w, l, dither); }
    var albedo = surface.rgb;
    var sun = l.sun * l.shadow;
    var gloss = 0.0;
    if (sunk > 0.0) {
        // Waves gather sunlight into a moving net on the bed.
        let q = on_sea(at) + sea.here.xy + on_sea(frame.sun) * sunk;
        let texel = length(at) / frame.focal;
        let lod = log2(max(texel * 512.0 / 11.0, 1.0));
        let drift = vec2f(sea.time * 0.22, sea.time * 0.13);
        let net = min(textureSampleLevel(lace, repeat, (q + drift) / 11.0, 0, lod).y,
            textureSampleLevel(lace, repeat, (q.yx - drift.yx * 1.3) / 8.7, 0, lod).y);
        sun *= mix(1.0, 0.72 + net * 2.6, smoothstep(0.05, 0.5, sunk) * exp(-sunk * 0.22));
        albedo *= 0.62;
    } else if (length(at) < SURF_REACH && level_of(at) < 1.6 && !leafy) {
        // Sand stays dark and shiny where the last waves have been.
        let s = shore_at(at);
        let reach = 0.50 * smoothstep(60.0, 190.0, s.open);
        let wet = (1.0 - smoothstep(reach * 0.62, reach, level_of(at) + (textureSampleLevel(lace, repeat, (on_sea(at) + sea.here.xy) / 64.0, 0, 2.0).z - 0.5) * 0.12)) * smoothstep(-60.0, -30.0, s.off);
        albedo *= mix(1.0, 0.48, wet);
        gloss = wet * smoothstep(reach * 0.75, reach * 0.35, level_of(at));
    }
    let facing = 0.5 + 0.5 * dot(n, l.up);
    let bounce = (l.sun * max(l.sun_mu, 0.0) + l.sky) * 0.15 * (1.0 - facing);
    // Light among leaves has been filtered by other leaves.
    let around = select(mix(l.sky, vec3f(dot(l.sky, vec3f(0.25, 0.6, 0.15))), 0.30), mix(l.sky, vec3f(dot(l.sky, vec3f(0.25, 0.6, 0.15))), 0.5) * 1.25, leafy);
    let facing_sun = dot(n, frame.sun);
    // Leaves scatter light around the edge and glow when lit from behind.
    let soft = max(0.0, (facing_sun + 0.35) / 1.35) * 0.85
        + 0.22 * pow(max(dot(ray, frame.sun), 0.0), 3.0) * (0.4 + 0.6 * max(-facing_sun, 0.0));
    var color = albedo / PI * (sun * select(max(0.0, facing_sun), soft, leafy)
        + (around * facing + bounce) * surface.a);
    if (gloss > 0.0) {
        let m = normalize(mix(n, l.up, 0.7));
        let c = max(dot(m, -ray), 0.02);
        color += gloss * (0.02 + 0.6 * pow(1.0 - c, 5.0)) * reflection(at, reflect(ray, m), l.up, 0.05, dither);
    }
    return color;
}

// What a ray leaving the water sees: whatever stands on the shore, else the sky.
fn reflection(at: vec3f, toward: vec3f, up: vec3f, rough: f32, dither: f32) -> vec3f {
    let climb = dot(toward, up);
    let dir = normalize(toward + up * max(0.0, 0.015 - climb) * 2.0);
    let distance = length(at);
    // The mirror shows the sky over the camera. High up that is space, and far off the sky is another one.
    let foreign = max(smoothstep(4000.0, 14000.0, frame.altitude), smoothstep(6.0e4, 3.0e5, distance));
    let own = textureSampleLevel(mirror, linear, dome_uv(dir), 0.0).rgb;
    let sky = mix(own, SUN_LIGHT * sky_irradiance(0.0, dot(up, frame.sun)) / PI, foreign);
    if (distance > 6000.0 || climb > 0.6) { return sky; }
    var t = 0.02 * distance + 0.5;
    for (var i = 0; i < 14; i++) {
        t *= 1.42;
        let p = at + dir * t * mix(0.72, 1.0, dither);
        let clip = frame.clip_from_view * vec4f(p, 1.0);
        if (clip.w <= 0.0) { break; }
        let uv = clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
        if (any(uv <= vec2f(0.0)) || any(uv >= vec2f(1.0))) { break; }
        let c = vec2<i32>(uv * frame.size);
        let z = textureLoad(depth, c, 0);
        if (z <= 0.0) { continue; }
        let there = length(point_at(uv, z));
        let gap = length(p) - there;
        if (gap > 0.0 && gap < t * 0.9 + 4.0) {
            let a = textureLoad(gbuffer_albedo, c, 0);
            if (a.a == 0.0) { continue; }
            let n = textureLoad(gbuffer_normal, c, 0).xyz;
            let sun_mu = dot(up, frame.sun);
            let lit = SUN_LIGHT * (sun_through(0.0, sun_mu) * max(dot(n, frame.sun), 0.0) * 0.55 + sky_irradiance(0.0, sun_mu) * 0.8);
            let edge = smoothstep(0.0, 0.08, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
            return mix(sky, a.rgb / PI * lit, edge);
        }
    }
    return sky;
}

// Points a pixel wide, at fixed places of a sky that turns with the sun.
fn stars(ray: vec3f) -> vec3f {
    let flat_ = normalize(frame.sun.xy + 1e-5);
    let d = vec3f(ray.x * flat_.x + ray.y * flat_.y, ray.y * flat_.x - ray.x * flat_.y, ray.z);
    let p = d * 90.0;
    let h = hash3(vec3<i32>(floor(p)));
    let k = hash3(vec3<i32>(floor(p)) + 311);
    let away = length(cross(normalize(floor(p) + 0.2 + 0.6 * h), d)) * frame.focal;
    let band = exp(-pow(dot(d, normalize(vec3f(0.4, 0.3, 0.85))) * 3.0, 2.0));
    let bright = step(k.x, 0.10 + 0.22 * band) * (0.10 + 2.2 * pow(k.y, 9.0));
    return mix(vec3f(1.0, 0.82, 0.62), vec3f(0.72, 0.84, 1.0), k.z) * bright * (1.0 - smoothstep(0.5, 1.5, away));
}

struct Look { absorb: vec3f, glow: vec3f };

// `below` is the lit bed, `path` metres of water in front of it, `lost` slope variance finer than a pixel.
fn water(at: vec3f, ray: vec3f, n: vec3f, below: vec3f, path: f32, look: Look, lost: f32, crest: f32, l: Light, dither: f32) -> vec3f {
    let v = -ray;
    let cosine = clamp(dot(n, v), 0.03, 1.0);
    let spread = sqrt(lost);
    let fresnel = 0.02 + 0.98 * pow(1.0 - cosine, 5.0 * exp(-2.69 * spread)) / (1.0 + 22.7 * pow(spread, 1.5));
    let sun = l.sun * l.shadow;
    let deep = 1.0 - exp(-path * dot(look.glow, vec3f(6.0)) - path * 0.05);
    var body = (sun * max(l.sun_mu, 0.0) + l.sky) * look.glow * deep;
    // Thin crests light up green when the sun stands behind them.
    let behind = pow(max(dot(ray, normalize(frame.sun + l.up * 0.15)), 0.0), 3.0);
    body += sun * vec3f(0.006, 0.040, 0.030) * max(crest, 0.0) * (0.25 + 1.6 * behind) * pow(1.0 - abs(dot(ray, l.up)), 2.0);
    // Light falls through a steep face of water from behind and above.
    let lean = smoothstep(0.12, 0.7, 1.0 - dot(n, l.up)) + 0.5 * smoothstep(0.25, 1.1, crest);
    body += (sun * 0.45 + l.sky) * vec3f(0.012, 0.050, 0.042) * lean;
    let color = below * exp(-look.absorb * path) + body;
    // Facets seen at a slant lean toward the eye, so they mirror higher, brighter sky.
    let whirl = dither * 6.2831853 * 7.0;
    let scatter = sqrt(fract(dither * 13.7)) * spread * 0.9;
    let m = normalize(n + v * spread * 0.9 + (sea.east * cos(whirl) + sea.north * sin(whirl)) * scatter);
    let mirrored = reflection(at, reflect(ray, m), l.up, spread, dither);
    let h = normalize(v + frame.sun);
    let a = sqrt(2.0 * lost + 0.00035);
    let glint = sun * min(ggx(n, h, a), 400.0) * 0.25 / max(cosine, 0.12) * smoothstep(-0.02, 0.05, l.sun_mu)
        * (0.02 + 0.98 * pow(1.0 - max(dot(h, v), 0.0), 5.0));
    return color * (1.0 - fresnel) + fresnel * mirrored * mix(0.75, 1.0, l.shadow) + glint;
}

const SALT: Look = Look(vec3f(0.36, 0.075, 0.048), vec3f(0.0022, 0.0105, 0.0150));
const FRESH: Look = Look(vec3f(0.62, 0.34, 0.50), vec3f(0.0125, 0.0165, 0.0085));

fn river(at: vec3f, ray: vec3f, bed: vec3f, depth_: f32, l: Light, dither: f32) -> vec3f {
    let distance = length(at);
    let q = on_sea(at);
    let texel = distance / frame.focal * 1.5;
    let ripple = sheet_at(q, 2, texel);
    let lod = log2(max(texel * 256.0 / sea.sheets[2].z, 1.0));
    let slope = ripple.yz * 0.40;
    let n = normalize(l.up - sea.east * slope.x - sea.north * slope.y);
    // Gravel and stones on the bed, seen through the ripples as far down as light goes.
    var gravel = vec3f(0.13, 0.105, 0.07);
    if (depth_ < 4.0 && distance < 300.0) {
        let s = textureSampleLevel(materials, repeat, (q + sea.here.xy - slope * depth_ * 1.5) / 2.0, 1, max(log2(texel * 1024.0), 0.0));
        gravel *= mix(1.0, 0.35 + 1.5 * s.a, smoothstep(4.0, 0.5, depth_));
    }
    let floor_ = gravel / PI * (l.sun * l.shadow * max(l.sun_mu, 0.0) + l.sky);
    let path = depth_ * (1.0 + 0.6 / max(dot(l.up, -ray), 0.3));
    return water(at, ray, n, floor_, path, FRESH, 0.0012 + 0.0025 * smoothstep(0.5, 6.0, lod) + 0.02 * smoothstep(3e3, 3e4, distance), 0.0, l, dither);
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
    var at = vec3f(0.0);
    if (solid) {
        at = point_at(steady, z);
        distance = length(at);
    }
    let still = hit_level(altitude, mu, 0.0);
    let flat_ = select(still.x, still.y, still.x < 0.0) * 1000.0;
    let sea_t = sea_hit(ray, flat_, distance, dither);
    if (sea_t > 0.0 && frame.altitude > 0.0 && sea_t < min(distance, 1e8)) {
        let on = ray * sea_t;
        let texel = sea_t / frame.focal * 1.5 / sqrt(max(abs(mu), 0.08));
        let near = sea_t < SURF_REACH && frame.altitude < 6000.0;
        var w = Water(0.0, vec2f(0.0), 0.0, sea.sheets[0].w + sea.sheets[1].w + sea.sheets[2].w);
        if (near) { w = sea_surface(on, texel); }
        let l = light_at(on, normalize(frame.up * (RADIUS + frame.altitude) + on), dither);
        let n = normalize(l.up - sea.east * w.slope.x - sea.north * w.slope.y);
        // The bed shifts with the surface it is seen through.
        var place_ = pixel;
        // From high up shallows glow turquoise far out, as they do in photographs.
        let clear_ = mix(1.0, 0.22, smoothstep(15e3, 200e3, frame.altitude));
        var path = select(30000.0, (distance - sea_t) * clear_, solid);
        let bend = clamp(path * 0.25, 0.0, 1.0) * vec2f(dot(n - l.up, cross(ray, frame.up)), dot(n - l.up, frame.up + ray)) * 0.10;
        let moved = clamp(vec2<i32>((in.uv + bend) * frame.size), vec2(0), vec2<i32>(frame.size) - 1);
        let moved_z = textureLoad(depth, moved, 0);
        if (solid && moved_z > 0.0) {
            let other = point_at((vec2f(moved) + 0.5 - frame.jitter) / frame.size, moved_z);
            if (length(other) > sea_t && level_of(other) < w.height) {
                place_ = moved;
                at = other;
                path = (length(other) - sea_t) * clear_;
            }
        }
        var below = vec3f(0.0);
        var sunk = 1000.0;
        if (solid && path < 120.0) {
            sunk = max((w.height - level_of(at)) * clear_, 0.02);
            below = solid_light(place_, at, ray, sunk, dither);
        }
        path *= mix(1.0, 0.75, smoothstep(0.0, 0.3, 1.0 - abs(mu)));
        color = water(on, ray, n, below, path, SALT, w.lost, w.height, l, dither);
        if (near) {
            // Foam opens into lace as it ages; at the very edge a thin line of it is left.
            let q = on_sea(on) + sea.here.xy;
            let lod = max(texel * 512.0 / 14.0, 1.0);
            let drift = vec2f(dot(w.slope, vec2f(0.6, 0.2)), dot(w.slope, vec2f(-0.2, 0.6)));
            let a = textureSampleLevel(lace, repeat, (q + drift) / 14.0, 0, log2(lod)).x;
            let b = textureSampleLevel(lace, repeat, (q.yx + drift) / 41.0, 0, log2(max(lod * 0.34, 1.0))).x;
            let web = a * 0.62 + b * 0.38;
            let line = (1.0 - smoothstep(0.02, 0.10, sunk)) * 0.75;
            let amount = clamp(max(w.foam, line), 0.0, 1.0);
            let soft = 0.10 + 0.25 * smoothstep(1.0, 6.0, log2(lod));
            var cover = smoothstep(1.0 - amount - soft, 1.0 - amount + soft, web * 0.92) * smoothstep(0.0, 0.15, amount);
            let relief = 0.72 + 0.55 * (a - 0.4);
            let white = vec3f(0.90, 0.92, 0.92) * relief / PI * (l.sun * l.shadow * max(dot(n, frame.sun) * 0.75 + 0.2, 0.05) + l.sky * 0.9);
            color = mix(color, white, cover * 0.93);
        }
        // Ice floats on seas cold enough, and grows and shrinks with the year.
        let zenith = normalize(frame.up * (RADIUS + frame.altitude) + on);
        let where_ = face_uv(zenith);
        let chill = season_at(zenith, climate_of(textureSampleLevel(land_climate, linear, where_.uv, where_.face, 0.0)).warmth - chill_at(zenith)).air;
        if (chill < -4.0) {
            let coarse = textureSampleLevel(materials, repeat, zenith.xy * 60.0, 5, 0.0).x - 0.5;
            let floes = textureSampleLevel(materials, repeat, zenith.yx * 900.0, 0, clamp(log2(texel * 0.16), 0.0, 10.0)).x - 0.5;
            let cover = smoothstep(-9.0, -12.0, chill + coarse * 5.0 + floes * 4.0);
            let white = vec3f(0.66, 0.72, 0.78) * (0.9 + floes * 0.3) / PI * (l.sun * l.shadow * max(dot(l.up, frame.sun), 0.0) + l.sky);
            color = mix(color, white, cover);
        }
        distance = sea_t;
    } else if (solid) {
        color = solid_light(pixel, at, ray, -1.0, dither);
    }
    // A short way through the air needs few steps; only long ones, and the sky, need all of them.
    let steps = i32(mix(8.0, 24.0, smoothstep(2.0, 60.0, distance * 0.001)));
    var a = air(ray, 0.0, distance * 0.001, steps, dither);
    // Thin the haze over the ground from space, as graded photographs do.
    if (distance < 9e8) { a.light *= mix(1.0, 0.28, smoothstep(10.0, 250.0, altitude)); }
    let cloud = cloud_over(in.position.xy, min(distance * 0.001, 6.0e4));
    // Beams between the shadows of clouds, brightest toward the sun.
    let ahead = pow(max(dot(ray, frame.sun), 0.0), 3.0);
    a.light *= mix(1.0, cloud.shafts * (1.0 + 0.7 * ahead), select(0.80, 0.45, distance > 9e8));
    color = color * a.through + a.light;
    if (distance > 9e8) {
        let c = dot(ray, frame.sun);
        let disc = smoothstep(0.999985, 0.99999, c);
        color += disc * SUN_LIGHT * 900.0 * a.through;
        // Stars, where the air before them is dark.
        color += stars(ray) * a.through * (1.0 - smoothstep(0.0, 0.02, dot(a.light, vec3f(0.3, 0.6, 0.1))));
    }
    color = color * cloud.light.a + cloud.light.rgb;
    // Clouds in front of the sky move with their own distance.
    // Kilometres fit half floats. Clouds, which move by themselves, have them below zero.
    let clouded = cloud.light.a < 0.6 && cloud.place < distance * 0.001;
    return vec4f(color, select(min(distance * 0.001, 6.0e4), -min(cloud.place, 6.0e4), clouded));
}
