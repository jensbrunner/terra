// Marches the cloud layer along one ray.
//!include stored

// rgb: light toward the eye with haze in front, a: what still shines through.
// place: distance of the cloud and of the scene behind it, km, and the share of the air in front that
// the sun reaches between the clouds.
struct Sheet { @location(0) light: vec4f, @location(1) place: vec4f };

fn forward(c: f32, g: f32) -> f32 {
    return (1.0 - g * g) / (4.0 * PI * pow(1.0 + g * g - 2.0 * g * c, 1.5));
}

// Clouds throw their shadows through the air as well: the share of the haze along a ray that is lit.
fn shafts_along(ray: vec3f, scene: f32, dither: f32) -> f32 {
    let altitude = frame.altitude * 0.001;
    if (altitude > 900.0) { return 1.0; }
    let mu = dot(ray, frame.up);
    let lid = hit_level(altitude, mu, 7.0);
    var start = 0.0;
    var end = lid.y;
    if (altitude > 7.0) {
        if (lid.x <= 0.0) { return 1.0; }
        start = lid.x;
    }
    end = min(min(end, scene), start + 140.0);
    if (end <= start) { return 1.0; }
    var lit = 0.0;
    var all = 1e-4;
    for (var i = 0; i < 9; i++) {
        // Closer together near the eye.
        let s = (f32(i) + dither) / 9.0;
        let here = start + (end - start) * mix(s * s, s, step(7.0, altitude));
        let at = ray * here * 1000.0;
        let along = GROUND_KM + altitude + here * mu;
        let aside = here * here * (1.0 - mu * mu);
        let h = max(altitude + here * mu + aside / (along + sqrt(along * along + aside)), 0.0);
        let w = exp(-h / 2.2) * mix(s + 0.05, 1.0, step(7.0, altitude));
        lit += w * cloud_shade(at, h * 1000.0, normalize(frame.up * (RADIUS + frame.altitude) + at));
        all += w;
    }
    return lit / all;
}

// What a ray has gathered so far. Place is weighed by mass.
struct Haul { light: vec3f, through: f32, place: f32, mass: f32 };

fn phases(c: f32) -> vec3f {
    return vec3f(mix(forward(c, 0.80), forward(c, -0.25), 0.35), forward(c, 0.40), 1.0 / (4.0 * PI));
}

// The far low clouds, from `from_` km on. `scene` is how far the view reaches, km; `blur_of` the metres a pixel
// spans per km.
fn heaps(ray: vec3f, scene: f32, blur_of: f32, dither: f32, from_: f32) -> Haul {
    let altitude = frame.altitude * 0.001;
    let mu = dot(ray, frame.up);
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
    let origin = start;
    start = max(start, from_);
    end = min(min(end, scene), start + 160.0);
    var light = vec3f(0.0);
    var through = 1.0;
    var place = 0.0;
    var mass = 0.0;
    let phase = phases(dot(ray, frame.sun));
    if (end > start && start >= 0.0) {
        var t = start;
        var careful = false;
        for (var i = 0; i < 170 && through > 0.02; i++) {
            let fine_step = max(clamp(t * blur_of * 0.0005, 0.06, 0.30), (t - origin) * 0.012);
            let pace = fine_step * select(1.9, mix(1.5, 0.7, through), careful);
            let here = t + pace * dither;
            if (here > end) { break; }
            let at = ray * here * 1000.0;
            let center = frame.up * (RADIUS + frame.altitude) + at;
            let up = normalize(center);
            // Height above the sea without subtracting two huge numbers.
            let along = GROUND_KM + altitude + here * mu;
            let aside = here * here * (1.0 - mu * mu);
            let h = (altitude + here * mu + aside / (along + sqrt(along * along + aside))) * 1000.0;
            let blur = max(here * blur_of, fine_step * 60.0);
            // Swollen before the near ones have shrunk, or the sky would thin where they change over.
            let share = smoothstep(0.0, 0.65, handed(vec2f(dot(at, volumes.east), dot(at, volumes.north))));
            let column = lessened(column_at(at, weather_at(up), blur), share);
            // Above the local cloud tops, fall most of the way down to them at once.
            let spare = h - CLOUD_BASE - column.tall;
            if (spare > 0.0) {
                careful = false;
                // Looking level, a neighbour may stand higher: never leap further than tops can rise to meet.
                t += max(pace, min(spare * min(0.0007 / max(-dot(up, ray), 0.06), 0.0022), 12.0));
                continue;
            }
            t += pace;
            let d = column_density(at, h, column, blur, true);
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
            var near_ = column;
            // From afar, shade by the lumps that can be seen from afar.
            let first = max(55.0, blur * 0.30);
            for (var k = 0; k < 5; k++) {
                let stride = first * pow(2.2, f32(k));
                let s = reach + stride * 0.5;
                reach += stride;
                let q = at + frame.sun * s;
                // Only the longer steps leave the column.
                if (k > 1) { near_ = lessened(column_at(q, weather_at(up), blur), share); }
                toward += column_density(q, h + s * sun_mu, near_, blur, k < 2) * stride;
            }
            let tau = toward * CLOUD_THICK;
            // Three orders of scattering, each softer and reaching deeper.
            let lit = phase.x * exp(-tau) + phase.y * exp(-tau * 0.32) * 1.5 + phase.z * (exp(-tau * 0.14) * 2.2 + exp(-tau * 0.03) * 0.45);
            let sun = SUN_LIGHT * sun_through(h * 0.001, sun_mu) * lit * (1.0 - 0.45 * exp(-d * 9.0));
            // The sky reaches the tops and the rims; bases and folds stay grey-blue.
            let rise = clamp((h - CLOUD_BASE) / max(column.tall, 700.0), 0.0, 1.0) * mix(1.0, 0.55, smoothstep(0.1, 0.8, d));
            let blue = SUN_LIGHT * sky_irradiance(h * 0.001, sun_mu) / PI * mix(0.32, 1.0, rise);
            // Light that has wandered through cloud has lost its colour.
            let sky = mix(vec3f(dot(blue, vec3f(0.3, 0.45, 0.25))) * vec3f(1.0, 1.02, 1.07), blue, 0.52);
            let step = exp(-d * CLOUD_THICK * pace * 1000.0);
            light += through * (1.0 - step) * (sun + sky);
            place += through * (1.0 - step) * here;
            mass += through * (1.0 - step);
            through *= step;
        }
    }
    return Haul(light, through, place, mass);
}

// The high clouds, the beams, and the air in front of it all.
fn above(ray: vec3f, scene: f32, blur_of: f32, dither: f32, low: Haul) -> Sheet {
    let altitude = frame.altitude * 0.001;
    let mu = dot(ray, frame.up);
    let phase = phases(dot(ray, frame.sun));
    var light = low.light;
    var through = low.through;
    var place = low.place;
    var mass = low.mass;

    // Dappled cloud halfway up: a sheet of small rolls, each with a bright and a dark side.
    let middle = hit_level(altitude, mu, 5.2);
    let deck = select(middle.y, middle.x, middle.x > 0.0);
    // Low down the sheet ends in the haze; from above it is seen as far as the eye is high, and thins out toward orbit.
    let sight = 260.0 + 4.0 * max(altitude - 5.2, 0.0);
    if (deck > 0.0 && deck < scene && deck < sight && altitude < 3000.0) {
        let up = normalize(frame.up * (RADIUS + frame.altitude) + ray * deck * 1000.0);
        let w = weather_at(up);
        let p = frame.drift.xyz + ray * deck * 1000.0;
        let texel = deck * blur_of;
        // A whole part of the period at which the drift starts over, or all these clouds would change at once.
        let field = textureSampleLevel(cloud_shape, repeat, p.yzx / (CLOUD_PERIOD / 3.0), max(log2(texel / 600.0), 0.0)).r;
        // The weather gathers them into fields with open sky between; their rims are ragged.
        let moist = smoothstep(0.05, 0.75, w.b * 0.7 + w.r * 0.6);
        let ragged = textureSampleLevel(cloud_shape, repeat, p.xzy / (CLOUD_PERIOD / 14.0), max(log2(texel / 146.0), 0.0));
        let share = smoothstep(0.50, 0.74, field - 0.21 + 0.42 * moist + 0.30 * (ragged.r - 0.5)) * smoothstep(sight, sight * 0.46, deck) * smoothstep(3000.0, 700.0, altitude) * min(frame.show.x, 1.0)
            * mix(1.0, smoothstep(5.0, 16.0, deck), smoothstep(2.5, 4.5, altitude));
        if (share > 0.01) {
            let lod = max(log2(texel / 40.0), 0.0);
            // Rolls lie across the wind, a few hundred metres apart.
            let q = p / vec3f(5242.88, 5242.88, 3495.25);
            let here = textureSampleLevel(cloud_shape, repeat, q, lod);
            let ahead = textureSampleLevel(cloud_shape, repeat, (p + frame.sun * 170.0) / vec3f(5242.88, 5242.88, 3495.25), lod);
            let thick = here.g * 0.65 + here.r * 0.35;
            let before = ahead.g * 0.65 + ahead.r * 0.35;
            let near = 1.0 - smoothstep(1.0, 4.0, lod);
            let sum = mix(share * mix(0.12, 0.75, smoothstep(0.25, 0.75, ragged.g * 0.6 + ragged.r * 0.4)), smoothstep(0.66 - share * 0.42, 0.95 - share * 0.30, thick), near);
            let slant = 1.0 / max(abs(dot(up, ray)), 0.16);
            let veil = exp(-sum * 2.4 * min(slant, 3.0));
            let sun_mu = dot(up, frame.sun);
            let shade = clamp(0.80 + (thick - before) * 3.2 * near, 0.35, 1.25) * exp(-sum * 0.7);
            let glow = SUN_LIGHT * (sun_through(5.2, sun_mu) * (phase.x * 0.6 + phase.z * 2.3) * shade + sky_irradiance(5.2, sun_mu) / PI * 0.62);
            let part = 1.0 - veil;
            if (altitude > 5.2) {
                light = light * veil + glow * part;
                place = place * veil + deck * part;
                mass = mass * veil + part;
            } else {
                light += glow * part * through;
                place += deck * part * through;
                mass += part * through;
            }
            through *= veil;
        }
    }

    // Ice cloud: one thin sheet.
    let shell = hit_level(altitude, mu, 9.0);
    let sheet = select(shell.y, shell.x, shell.x > 0.0);
    if (sheet > 0.0 && sheet < scene) {
        let up = normalize(frame.up * (RADIUS + frame.altitude) + ray * sheet * 1000.0);
        let w = weather_at(up).b;
        if (w > 0.01) {
            var p = frame.drift.xyz + ray * sheet * 1000.0;
            // Winds aloft bend the fibres.
            let turn = p * (6.2831853 / CLOUD_PERIOD);
            p += (sin(turn.yzx * 3.0 + 1.3 * sin(turn.zxy * 2.0)) * 9000.0 + sin(turn.zxy * 9.0 + 2.0 * sin(turn.yzx * 4.0)) * 2600.0);
            let veil_lod = log2(max(sheet * blur_of / 32.0, 1.0));
            let wide = textureSampleLevel(cloud_shape, repeat, p / vec3f(CLOUD_PERIOD, CLOUD_PERIOD, 87381.33), veil_lod - 4.0).r;
            let comb = textureSampleLevel(cloud_shape, repeat, p / vec3f(37449.14, 37449.14, 10922.67), veil_lod - 1.5).r;
            let hair = textureSampleLevel(cloud_shape, repeat, p / vec3f(8192.0, 8192.0, 2048.0), veil_lod).r;
            // Fibres sharpen as they come within sight; from afar only the broad sweep is left.
            let near = 1.0 - smoothstep(0.0, 4.0, veil_lod);
            let grain = smoothstep(0.30, 0.80, wide * 0.5 + mix(comb, comb * 0.6 + hair * 0.4, near) * 0.5);
            let slant = 1.0 / max(abs(dot(up, ray)), 0.12);
            // Combed locks with clear sky between them.
            let lock = smoothstep(0.36, 0.62, textureSampleLevel(cloud_shape, repeat, p.zxy / 52428.8, veil_lod - 2.0).r);
            let veil = exp(-w * grain * lock * 0.75 * slant);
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
    let shafts = shafts_along(ray, scene, dither);
    if (mass <= 0.0) { return Sheet(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(6.0e4, scene, shafts, 1.0)); }
    place /= mass;
    let a = air(ray, 0.0, place, 10, dither);
    return Sheet(vec4f(light * a.through + a.light * (1.0 - through), through), vec4f(min(place, 6.0e4), scene, shafts, 1.0));
}
