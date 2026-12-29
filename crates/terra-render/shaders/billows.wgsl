// The clouds along a ray: near ones from the volumes, far ones as `cloud.wgsl` has them.
//!include march

// x: depth below the skin in units of SKIN, y: 1 where it heaps up, 0 where it frays.
fn voxel(d: vec2f, h: f32, b: u32) -> vec2f {
    let v = volumes.boxes[b];
    let layer = clamp((h - FLOOR) / v.rise, 0.5, v.tall - 0.5) + v.first;
    let s = textureSampleLevel(voxels, repeat, vec3f(wrapped(d, b), layer / LAYERS), 0.0);
    return vec2f(s.x * 3.0 - 1.0, s.y);
}

// Extinction per metre. `p` places the noise, `blur` is the metres a pixel spans.
fn thickness(p: vec3f, v: vec2f, blur: f32, b: u32) -> f32 {
    if (v.x <= select(0.14, 0.03, b >= 2u)) { return 0.0; }
    if (v.x > select(1.6, 1.0, b == 0u)) { return THICK; }
    let large = textureSampleLevel(detail, repeat, p / 873.813333, log2(max(blur / 6.8, 1.0)));
    var bite = mix(large.r * 0.75, large.g, v.y) * 0.80;
    if (blur < 20.0) {
        let small = textureSampleLevel(detail, repeat, p.yzx / 211.066022, log2(max(blur / 1.65, 1.0)));
        bite += (mix(small.r, small.g, v.y) - 0.42) * 0.55 * (1.0 - smoothstep(8.0, 20.0, blur));
    }
    if (b > 0u) {
        // Coarse voxels hold what share of them is cloud.
        let low = select(0.18, 0.10, b >= 2u);
        return THICK * smoothstep(low, low + 0.20, v.x + (0.36 - bite) * select(1.2, 0.7, b >= 2u) * smoothstep(0.0, 0.2, v.x));
    }
    bite = clamp(bite, 0.0, 0.95);
    // Heaps have a hard rim, frayed parts a soft one.
    return THICK * clamp((v.x - bite) / (1.0 - bite) * mix(2.5, 9.0, v.y), 0.0, 1.0);
}

// `scene` in km, as in `heaps`.
fn billows(ray: vec3f, scene: f32, blur_of: f32, dither: f32) -> Haul {
    let altitude = frame.altitude;
    let mu = dot(ray, frame.up);
    // From above one enters through the roof of the boxes.
    let roof = select(CLOUD_TOP, min(FLOOR + high(LAST) * 0.9, CLOUD_TOP), altitude > FLOOR + high(LAST) * 0.9);
    let lid = hit_level(altitude * 0.001, mu, roof * 0.001);
    let bottom = hit_level(altitude * 0.001, mu, (CLOUD_BASE - 40.0) * 0.001);
    var start = max(lid.x, 0.0);
    var end = select(lid.y, bottom.x, bottom.x > 0.0);
    if (altitude < CLOUD_BASE - 40.0) {
        start = bottom.y;
        end = lid.y;
    }
    end = min(end, scene) * 1000.0;
    start *= 1000.0;
    var light = vec3f(0.0);
    var through = 1.0;
    var place = 0.0;
    var mass = 0.0;
    var t = start;
    let run = vec2f(dot(ray, volumes.east), dot(ray, volumes.north));
    let c = dot(ray, frame.sun);
    let sharp = mix(forward(c, 0.85), forward(c, -0.2), 0.12);
    let round_ = forward(c, 0.55);
    let soft = forward(c, 0.2);
    let sun = vec3f(dot(frame.sun, volumes.east), dot(frame.sun, volumes.north), 0.0);
    // What the ground below throws back up.
    let here_uv = face_uv(frame.up);
    let land = nature_at(here_uv.uv, here_uv.face);
    let green = clamp(land.soil.trees + land.climate.rain * 0.4, 0.0, 1.0);
    let paint = select(mix(vec3f(0.30, 0.23, 0.15), vec3f(0.07, 0.10, 0.04), green), vec3f(0.03, 0.05, 0.07), land.base < 0.0);
    let noon = dot(frame.up, frame.sun);
    let bounce = paint * SUN_LIGHT * (sun_through(0.0, noon) * max(noon, 0.0) + sky_irradiance(0.0, noon)) / PI;
    // Around grown clouds the stored depth is nearly a true distance.
    let trust = 0.75 * SKIN;
    for (var i = 0; i < 200 && t < end && through > 0.01; i++) {
        let along = RADIUS + altitude + t * mu;
        let aside = t * t * (1.0 - mu * mu);
        let h = altitude + t * mu + aside / (along + sqrt(along * along + aside));
        let d = run * t;
        let b = box_of(d, h, dither);
        if (b > LAST) { break; }
        let v = volumes.boxes[b];
        // How steeply the ray climbs here, the planet being round.
        let climb = mu + t * (1.0 - mu * mu) / along;
        // Leap to the edge of what is known to be clear.
        let brick = vec3f(fract(wrapped(d, b)) * 512.0 / BRICK, clamp((h - FLOOR) / (v.rise * BRICK), 0.0, v.tall / BRICK - 0.01));
        let clear = textureLoad(bricks, vec3<i32>(vec3f(floor(brick.xy), floor(brick.z) + v.first / BRICK)), 0).x;
        let pace = max(t * select(0.0045, 0.0032, b == 0u), 7.0) * mix(2.2, 1.0, through);
        if (clear > 0.5) {
            let slope = vec3f(run, climb);
            let part = brick - floor(brick);
            let rest = select(part, 1.0 - part, slope > vec3f(0.0)) + clear - 1.0;
            let leaps = rest * vec3f(vec2f(v.cell), v.rise) * BRICK / max(abs(slope), vec3f(1e-5));
            // Not past the edge of the box, where another one knows better.
            let ahead = select(d - v.low, v.high - d, slope.xy > vec2f(0.0)) - wide(b) * seam(b, dither);
            let edges = max(ahead, vec2f(0.0)) / max(abs(slope.xy), vec2f(1e-5));
            let out = select(1e9, (FLOOR + high(b) * (1.0 - 0.08 * dither) - h) / max(climb, 1e-5), climb > 0.0);
            t += max(min(min(leaps.x, min(leaps.y, leaps.z)), min(min(edges.x, edges.y), out)) + 1.0, pace);
            continue;
        }
        let given = 1.5 * smoothstep(0.35, 1.0, handed(d));
        var w = voxel(d, h, b);
        w.x -= given;
        // The noise always eats this much, so cloud begins deeper still.
        if (w.x < select(0.14, 0.03, b >= 2u)) { t += max(pace * 1.5, (select(0.2, 0.08, b >= 2u) - w.x) * trust); continue; }
        let s = t + pace * dither;
        t += pace;
        let q = run * s;
        let high_ = h + (s - t + pace) * climb;
        let blur = s * 0.001 * blur_of;
        let k = thickness(frame.drift.xyz + ray * s, voxel(q, high_, b) - vec2f(given, 0.0), blur, b);
        if (k <= 1e-5) { t += pace * 1.5; continue; }
        // Toward the sun: three steps through the cloud as it is drawn, the rest from the grid.
        let sun_mu = noon + s * c / RADIUS;
        let first = max(max(9.0, blur), v.cell * 0.28);
        let toward = vec3f(sun.xy, sun_mu);
        var near = 0.0;
        var far = first;
        let taps = select(1, 3, b == 0u);
        for (var j = 0; j < taps; j++) {
            let o = toward * far;
            let e = frame.drift.xyz + ray * s + frame.sun * far;
            near += thickness(e, voxel(q + o.xy, high_ + o.z, b), max(blur, f32(j) * 20.0), b) * far * 1.6;
            far *= 3.0;
        }
        let o = toward * first * select(2.0, 12.0, b == 0u);
        let away = glow_at(q + o.xy, high_ + o.z, b);
        let g = glow_at(q, high_, b);
        let tau = near + away.x;
        let sunlight = SUN_LIGHT * sun_through(high_ * 0.001, sun_mu);
        // A few turns keep the direction of the light and the creases; the many that follow only wander.
        let crease = exp(-near * 0.26);
        let once = sharp * exp(-tau) + round_ * 0.55 * exp(-tau * 0.36) + soft * 0.50 * exp(-tau * 0.12);
        let many = (g.z * 0.48 + 0.040) * mix(0.42, 1.0, crease);
        // The open sky lights ridges more than clefts.
        let cleft = mix(0.55, 1.0, exp(-k * 12.0)) * mix(0.62, 1.0, crease);
        let sky = SUN_LIGHT * sky_irradiance(high_ * 0.001, sun_mu) / PI * (g.y * 0.62 + g.w * 0.16 + 0.17) * cleft;
        let under = bounce * exp(-max(high_ - CLOUD_BASE, 0.0) / 420.0) * 0.5;
        let step = exp(-k * pace);
        light += through * (1.0 - step) * (sunlight * (once * 1.45 + many) + sky + under);
        place += through * (1.0 - step) * s * 0.001;
        mass += through * (1.0 - step);
        through *= step;
    }
    if (through < 0.012) { through = 0.0; }
    return Haul(light, through, place, mass);
}

// `scene` in km; `blur_of` the metres a pixel spans per km.
fn sky(ray: vec3f, scene: f32, blur_of: f32, dither: f32) -> Sheet {
    var low = Haul(vec3f(0.0), 1.0, 0.0, 0.0);
    var from_ = 0.0;
    if (volumes.fade < 1.0) {
        low = billows(ray, scene, blur_of, dither);
        if (volumes.fade <= 0.0) { from_ = NEAR * 0.001 / max(length(vec2f(dot(ray, volumes.east), dot(ray, volumes.north))), 1e-4); }
    }
    if (low.through > 0.02 && from_ < scene) {
        let more = heaps(ray, scene, blur_of, dither, from_);
        low.light += more.light * low.through;
        low.place += more.place * low.through;
        low.mass += more.mass * low.through;
        low.through *= more.through;
    }
    return above(ray, scene, blur_of, dither, low);
}
