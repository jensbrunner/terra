// Marches the cloud layer at half resolution.
//!include cloud
@group(1) @binding(0) var depth: texture_depth_2d;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

// rgb: light toward the eye with haze in front, a: what still shines through.
// place: distance of the cloud and of the scene behind it, km.
struct Sheet { @location(0) light: vec4f, @location(1) place: vec2f };

fn forward(c: f32, g: f32) -> f32 {
    return (1.0 - g * g) / (4.0 * PI * pow(1.0 + g * g - 2.0 * g * c, 1.5));
}

@fragment
fn fragment(in: Screen) -> Sheet {
    let full = vec2<i32>(textureDimensions(depth));
    let pixel = min(vec2<i32>(in.position.xy) * 2, full - 1);
    let steady = (vec2f(pixel) + 0.5 - frame.jitter) / frame.size;
    let ray = view_ray(steady);
    let z = textureLoad(depth, pixel, 0);
    var scene = 6.0e4;
    if (z > 0.0) {
        let clip = frame.view_from_clip * vec4f(steady.x * 2.0 - 1.0, 1.0 - steady.y * 2.0, z, 1.0);
        scene = length(clip.xyz / clip.w) * 0.001;
    }
    let altitude = frame.altitude * 0.001;
    let mu = dot(ray, frame.up);
    let sea = hit_level(altitude, mu, 0.0);
    if (sea.x > 0.0) { scene = min(scene, sea.x); }

    let lid = hit_level(altitude, mu, CLOUD_TOP * 0.001);
    let bottom = hit_level(altitude, mu, CLOUD_BASE * 0.001);
    var start = 0.0;
    var end = 0.0;
    if (altitude < CLOUD_BASE * 0.001) {
        start = bottom.y;
        end = lid.y;
    } else {
        start = max(lid.x, 0.0);
        end = select(lid.y, bottom.x, bottom.x > 0.0);
    }
    end = min(min(end, scene), start + 160.0);
    let dither = interleaved(in.position.xy, frame.frame);
    var light = vec3f(0.0);
    var through = 1.0;
    var place = 0.0;
    var mass = 0.0;
    let c = dot(ray, frame.sun);
    let phase = vec3f(mix(forward(c, 0.80), forward(c, -0.25), 0.35), forward(c, 0.40), 1.0 / (4.0 * PI));
    let blur_of = 2000.0 / frame.focal;           // metres per half-size pixel, per km
    if (end > start && start >= 0.0) {
        var t = start;
        var careful = false;
        for (var i = 0; i < 150 && through > 0.02; i++) {
            let fine_step = min(max(0.07, (t - start) * 0.016 + t * blur_of * 0.0006), max(0.07, (end - start) / 30.0));
            let pace = select(fine_step * 1.8, fine_step * mix(2.0, 1.0, through), careful);
            let here = t + pace * dither;
            t += pace;
            if (here > end) { break; }
            let dt = pace * 1000.0;
            let at = ray * here * 1000.0;
            let center = frame.up * (RADIUS + frame.altitude) + at;
            let up = normalize(center);
            // Height above the sea without subtracting two huge numbers.
            let along = GROUND_KM + altitude + here * mu;
            let aside = here * here * (1.0 - mu * mu);
            let h = (altitude + here * mu + aside / (along + sqrt(along * along + aside))) * 1000.0;
            let blur = max(here * blur_of, fine_step * 60.0);
            let w = weather_at(up);
            let d = cloud_density(at, h, w, blur, true);
            if (d <= 0.004) { careful = false; continue; }
            if (!careful) {
                // Entered cloud on a long stride: go back and walk in.
                careful = true;
                t -= pace;
                continue;
            }
            let sun_mu = dot(up, frame.sun);
            var toward = 0.0;
            var reach = 0.0;
            for (var k = 0; k < 4; k++) {
                let stride = 90.0 * pow(2.3, f32(k));
                let s = reach + stride * 0.5;
                reach += stride;
                toward += cloud_density(at + frame.sun * s, h + s * sun_mu, w, blur, false) * stride;
            }
            let tau = toward * CLOUD_THICK;
            // Three orders of scattering, each softer and reaching deeper.
            let lit = phase.x * exp(-tau) + phase.y * exp(-tau * 0.30) * 1.2 + phase.z * exp(-tau * 0.07) * 2.6;
            let sun = SUN_LIGHT * sun_through(h * 0.001, sun_mu) * lit * (1.0 - 0.55 * exp(-d * 9.0));
            let rise = clamp((h - CLOUD_BASE) / 2500.0, 0.0, 1.0);
            let sky = SUN_LIGHT * sky_irradiance(h * 0.001, sun_mu) / PI * mix(0.45, 1.0, rise);
            let step = exp(-d * CLOUD_THICK * dt);
            light += through * (1.0 - step) * (sun + sky);
            place += through * (1.0 - step) * here;
            mass += through * (1.0 - step);
            through *= step;
        }
    }

    // Ice cloud: one thin sheet.
    let shell = hit_level(altitude, mu, 9.0);
    let sheet = select(shell.y, shell.x, shell.x > 0.0);
    if (sheet > 0.0 && sheet < scene) {
        let up = normalize(frame.up * (RADIUS + frame.altitude) + ray * sheet * 1000.0);
        let w = weather_at(up).b;
        if (w > 0.01) {
            let p = frame.drift.xyz + ray * sheet * 1000.0;
            let comb = textureSampleLevel(cloud_shape, repeat, p / vec3f(32768.0, 32768.0, 8192.0), 0.0).r;
            let hair = textureSampleLevel(cloud_shape, repeat, p / vec3f(8192.0, 8192.0, 2048.0), 0.0).r;
            let grain = mix(smoothstep(0.30, 0.85, comb * 0.6 + hair * 0.4), 0.4, smoothstep(2.0, 12.0, sheet * blur_of * 0.001));
            let slant = 1.0 / max(abs(dot(up, ray)), 0.12);
            let veil = exp(-w * grain * 0.55 * slant);
            let sun_mu = dot(up, frame.sun);
            let glow = SUN_LIGHT * (sun_through(9.0, sun_mu) * (phase.x * 0.8 + phase.z * 1.6) + sky_irradiance(9.0, sun_mu) / PI * 0.7);
            let part = 1.0 - veil;
            if (altitude > 9.0) {
                light = light * veil + glow * part;
                place = place * veil + sheet * part;
                mass = mass * veil + part;
            } else {
                light += glow * part * through;
                place += sheet * part * through;
                mass += part * through;
            }
            through *= veil;
        }
    }
    if (mass <= 0.0) { return Sheet(vec4f(0.0, 0.0, 0.0, 1.0), vec2f(6.0e4, scene)); }
    place /= mass;
    let a = air(ray, 0.0, place, 10, dither);
    return Sheet(vec4f(light * a.through + a.light * (1.0 - through), through), vec2f(min(place, 6.0e4), scene));
}
