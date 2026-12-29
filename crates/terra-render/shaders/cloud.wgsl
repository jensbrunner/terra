// What the sky holds: how much cloud, in what order, how tall. The one definition of it. `fill.wgsl` sets
// single clouds by it near the eye; far away and from orbit it is drawn as it is.
//!include scene

@group(0) @binding(14) var weather_map: texture_2d_array<f32>;
@group(0) @binding(15) var cloud_shape: texture_3d<f32>;

@group(0) @binding(16) var winds: texture_2d_array<f32>;

const CLOUD_BASE: f32 = 1300.0;      // metres above the sea
const CLOUD_TOP: f32 = 9500.0;
const CLOUD_THICK: f32 = 0.030;      // extinction per metre
const BODY_SPREAD: f32 = 0.127;      // standard deviation of the noise that shapes clouds

// r: low cloud, g: how tall it builds, b: high ice cloud, a: what lies below; see `weather.wgsl`.
fn weather_at(place: vec3f) -> vec4f {
    let turn = frame.show.zw;
    let d = vec3f(place.x * turn.y + place.y * turn.x, place.y * turn.y - place.x * turn.x, place.z);
    let a = abs(d);
    var face = 0u;
    var p = vec3f(0.0);
    if (a.x >= a.y && a.x >= a.z) {
        face = select(0u, 1u, d.x < 0.0);
        p = vec3f(select(d.y, -d.y, d.x < 0.0), d.z, a.x);
    } else if (a.y >= a.z) {
        face = select(2u, 3u, d.y < 0.0);
        p = vec3f(select(-d.x, d.x, d.y < 0.0), d.z, a.y);
    } else {
        face = select(4u, 5u, d.z < 0.0);
        p = vec3f(d.y, select(-d.x, d.x, d.z < 0.0), a.z);
    }
    let uv = atan(p.xy / p.z) / QUARTER_PI * 0.5 + 0.5;
    let w = mix(textureSampleLevel(weather_map, linear, uv, face + 6u * u32(frame.sky.x), 0.0),
        textureSampleLevel(weather_map, linear, uv, face + 6u * u32(frame.sky.y), 0.0), frame.sky.z);
    // While millions of years rush by the sky is mostly clear.
    return clamp(vec4f(w.r * frame.show.x, w.g, w.b * frame.show.x, w.a), vec4f(0.0), vec4f(1.0));
}

// Which way the wind carries the clouds here; see `tell` in `air.wgsl`.
fn way_at(place: vec3f) -> vec3f {
    let at = locate(place);
    let size = f32(textureDimensions(winds).x);
    let uv = ((at.uv * 0.5 + 0.5) * (size - 2.0 * f32(GUTTER)) + f32(GUTTER)) / size;
    let wind = mix(textureSampleLevel(winds, linear, uv, at.face, 0.0).xyz, textureSampleLevel(winds, linear, uv, at.face + 6u, 0.0).xyz, 0.30);
    return wind / max(length(wind), 0.5);
}

// The grid of the noise lies along the axes of the planet and showed from above as a weave. This turns
// it out of line and makes it 7 times as fine; whole numbers, so that it still wraps.
fn askew(p: vec3f) -> vec3f {
    return vec3f(dot(p, vec3f(2.0, 3.0, 6.0)), dot(p, vec3f(3.0, -6.0, 2.0)), dot(p, vec3f(6.0, 2.0, -3.0)));
}

// What the sky holds above one spot: how much of it is cloud, and how high that reaches, metres.
// `shift` moves the finer noise about, so that its repeats never line up into a weave.
struct Column { cover: f32, tall: f32, shift: vec3f };

// How broken cloud arranges itself: long rows along the wind over land and warm sea, honeycombs over open
// sea, closed ones where it is cold and open ones where it is warm. x: gain in cover, about 1 on average;
// y: how much order there is.
fn arranged(place: vec3f, p: vec3f, a: vec3f, w: vec4f, shift: vec3f, bent: vec3f, blur: f32) -> vec2f {
    // Where the pattern is too small to be seen, only the cloud is left. Storms have their own order.
    let broken = (1.0 - smoothstep(0.50, 0.75, w.r)) * (1.0 - smoothstep(500.0, 2200.0, blur));
    if (broken <= 0.0) { return vec2f(1.0, 0.0); }
    let sea = 1.0 - smoothstep(0.45, 0.70, w.a);
    let cold = 1.0 - smoothstep(0.08, 0.36, w.a);
    // Some regions have rows, others not.
    let mood = sin(a.x * 2.0 + 1.9 * sin(a.y + 0.7)) + sin(a.z * 2.0 + 1.3 * sin(a.x * 2.0 + a.y));
    let rows = broken * smoothstep(-0.7, 0.1, mood) * (1.0 - cold * sea);
    let cells = broken * sea * (1.0 - rows);
    var gain = 1.0;
    if (rows > 0.01) {
        // Lumps wiped out along the wind, whichever way that blows, leave rows.
        let q = p + shift * 1500.0;
        let along = way_at(place) * 7000.0;
        var crest = 0.0;
        for (var k = 0; k < 5; k++) {
            crest += textureSampleLevel(cloud_shape, repeat, askew(q + along * (f32(k) - 2.0)) / CLOUD_PERIOD, log2(max(blur / 292.0, 1.0))).r * 0.2;
        }
        gain *= mix(1.0, mix(0.02, 3.0, smoothstep(0.44, 0.60, crest)), rows);
    }
    if (cells > 0.01) {
        let q = p + shift * 15000.0 + shift.zxy * shift.yzx * 9000.0 + bent * 14000.0;
        let turned = vec3f(q.x + q.y, q.y - q.x, q.z + q.x);
        let middle = textureSampleLevel(cloud_shape, repeat, turned / CLOUD_PERIOD, log2(max(blur / 1400.0, 1.0))).g;
        let closed = mix(0.12, 3.0, smoothstep(0.20, 0.38, middle));
        let open = mix(3.0, 0.02, smoothstep(0.24, 0.46, middle));
        gain *= mix(1.0, mix(open, closed, cold), cells);
    }
    return vec2f(gain, max(rows, cells));
}

fn column_at(at: vec3f, w: vec4f, blur: f32) -> Column {
    if (w.r <= 0.01) { return Column(0.0, 0.0, vec3f(0.0)); }
    let p = frame.drift.xyz + at;
    // Clumps tens of kilometres and a few kilometres wide. The same ones from orbit and from below.
    let wide = textureSampleLevel(cloud_shape, repeat, p.yzx / CLOUD_PERIOD, log2(max(blur / 2048.0, 1.0))).r;
    // Computed, not sampled: texture filtering has 256 steps, which this would blow up to blocks.
    // Whole turns per period, so that it wraps with the noise.
    let a = p * (6.2831853 / CLOUD_PERIOD);
    let shift = sin(a.yzx + 1.7 * sin(a.zxy)) * 0.7 + sin(a.zxy * 2.0 + a.yzx + 2.1) * 0.3;
    let clump = textureSampleLevel(cloud_shape, repeat, askew(p.zxy + shift * 12000.0) / 262144.0, log2(max(blur / 292.0, 1.0))).r;
    let far = smoothstep(0.30, 0.72, wide);
    let b = smoothstep(0.28, 0.74, clump);
    let order = arranged(normalize(frame.up * (RADIUS + frame.altitude) + at), p, a, w, shift, vec3f(b, far, 1.0 - b) - 0.5, blur);
    // From orbit the weather has finer threads of its own where cloud is dense.
    let whole = 0.75 * smoothstep(1200.0, 4500.0, blur) * smoothstep(0.35, 0.80, w.r);
    let cover = clamp(w.r * mix(0.70, 1.25, far) * mix(mix(0.42, 1.62, b), 1.0, max(order.y * 0.30, whole)) * order.x, 0.0, 1.0);
    // Heaps pile up where cloud is dense; storms build towers.
    // Neighbours differ: mats, humps and turrets stand side by side.
    let vigour = 0.5 - 0.5 * cos(6.2831853 * (b * 1.35 + far * 0.95));
    let heap = mix(400.0, 3600.0, cover * b * mix(0.45, 1.0, vigour));
    let tower = (CLOUD_TOP - CLOUD_BASE) * w.g * w.g * w.r * mix(0.35, 1.0, far * b);
    return Column(cover, clamp(max(heap, tower), 450.0, CLOUD_TOP - CLOUD_BASE), shift);
}

// The noise that shapes clouds against what the sky wants here: cloud where `over` is above 0.
struct Core { over: f32, cover: f32, body: f32, rise: f32 };
fn column_core(at: vec3f, altitude: f32, c: Column, lod: f32) -> Core {
    let rise = (altitude - CLOUD_BASE) / max(c.tall, 1.0);
    if (rise <= 0.0 || rise >= 1.0 || c.cover <= 0.0) { return Core(-1.0, 0.0, 0.0, rise); }
    // Flat bottoms, rounded tops.
    let profile = smoothstep(0.0, 0.10, rise) * (1.0 - smoothstep(0.25, 1.0, rise) * 0.85);
    // The tallest reach the lid of the weather and spread out below it into an anvil.
    let anvil = smoothstep(4800.0, 7000.0, c.tall) * smoothstep(0.62, 0.80, rise);
    let cover = mix(c.cover * profile, min(c.cover * 0.95, 0.9), anvil);
    let body = textureSampleLevel(cloud_shape, repeat, askew(frame.drift.xyz + at + c.shift * 5000.0) / 65536.0, lod).r;
    // Noise sits around a half; stretch it so cover 1 fills the sky.
    return Core(smoothstep(0.22, 0.80, body) - (1.0 - cover), cover, body, rise);
}

// Density 0..1 at a camera-relative point. `blur` is the size of a pixel there, metres.
// Detail finer than a pixel is averaged by the mip chain. What it would have cut out is replaced
// by the share of the pixel it would have filled, so small clouds thin out but never vanish.
fn column_density(at: vec3f, altitude: f32, c: Column, blur: f32, fine: bool) -> f32 {
    let lod = log2(max(blur / 73.0, 1.0));
    let core = column_core(at, altitude, c, lod);
    let rise = core.rise;
    let cover = core.cover;
    let body = core.body;
    if (cover <= 0.0) { return 0.0; }
    let p = frame.drift.xyz + at;
    var over = core.over;
    if (fine && over > -0.32 && blur < 260.0) {
        // Billows on top, wisps underneath. The rim gains as much as it loses: when it was only
        // bitten, small clouds vanished as one came closer and left their shadows behind.
        let puff = textureSampleLevel(cloud_shape, repeat, p / 1024.0, log2(max(blur / 8.0, 1.0))).g;
        var eat = (mix(puff, 1.0 - puff, smoothstep(0.1, 0.4, rise)) - 0.5) * 0.66 * (1.0 - smoothstep(60.0, 260.0, blur));
        over -= eat * (1.0 - smoothstep(0.05, 0.60, over));
    }
    let d = clamp(over / max(cover, 0.15) * 1.5, 0.0, 1.0);
    let far = smoothstep(1.0, 4.5, lod);
    var share = 0.0;
    if (far > 0.0) {
        // The noise value a cloud needs here, against what is known of it and how much is not.
        let need = 0.22 + 0.58 * (0.5 - sin(asin(clamp(2.0 * cover - 1.0, -1.0, 1.0)) / 3.0));
        let lost = BODY_SPREAD * smoothstep(0.0, 6.0, lod);
        share = clamp(0.5 + 0.5 * tanh(1.2 * (body - need) / lost), 0.0, 0.985);
        share = -log(1.0 - share) / (CLOUD_THICK * max(c.tall * 0.55, 350.0));
    }
    return mix(d, min(share, 1.0), far) * (1.0 - smoothstep(0.85, 1.0, rise));
}

// The same clouds with `share` of their cover: they shrink where others take their place.
fn lessened(c: Column, share: f32) -> Column { return Column(c.cover * share, c.tall, c.shift); }

// Direct sunlight left after the clouds, at a camera-relative point.
fn cloud_shadow(at: vec3f, altitude: f32, up: vec3f, share: f32) -> f32 {
    let mu = max(dot(up, frame.sun), 0.06);
    let level = max(2300.0 - altitude, 0.0) / mu;
    let w = weather_at(normalize(up * RADIUS + frame.sun * level));
    if (w.r <= 0.01) { return 1.0; }
    let blur = max(40.0, length(at) * 1.4 / frame.focal);
    let column = lessened(column_at(at + frame.sun * level, w, blur), share);
    var depth = 0.0;
    var last = 0.0;
    for (var i = 1; i <= 3; i++) {
        let next = pow(f32(i) / 3.0, 1.4);
        let h = CLOUD_BASE + column.tall * mix(last, next, 0.45);
        if (h > altitude) {
            depth += column_density(at + frame.sun * (h - altitude) / mu, h, column, blur, false) * (next - last) * column.tall;
        }
        last = next;
    }
    return exp(-depth * CLOUD_THICK * 0.35 / max(mu, 0.3));
}
