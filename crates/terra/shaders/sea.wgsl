// The moving surface of the sea: swell far out, breakers and wash along the shore.

struct Chart { center: vec3f, ready: f32, u: vec3f, reach: f32, v: vec3f, spare: f32 };
struct Sea {
    east: vec3f, time: f32,
    north: vec3f, spare: f32,
    sheets: array<vec4f, 3>,         // camera on each wave map, its edge, its mean square slope
    here: vec4f,                     // camera on the foam map
    charts: array<Chart, 3>,
};
@group(1) @binding(6) var<uniform> sea: Sea;
@group(1) @binding(7) var wave_maps: texture_2d_array<f32>;
@group(1) @binding(8) var lace: texture_2d_array<f32>;
@group(1) @binding(9) var shore_charts: texture_2d_array<f32>;

const SURF_REACH: f32 = 9000.0;      // no waves are modelled beyond this, metres
const CREST: f32 = 1.7;              // nothing rises higher above or falls lower below the sea

// Height above sea level of a camera-relative point, exact near the camera.
fn level_of(at: vec3f) -> f32 {
    let along = dot(at, frame.up);
    let aside = at - frame.up * along;
    let r = RADIUS + frame.altitude + along;
    let d = dot(aside, aside);
    return frame.altitude + along + d / (r + sqrt(r * r + d));
}

fn on_sea(at: vec3f) -> vec2f { return vec2f(dot(at, sea.east), dot(at, sea.north)); }

struct Shore { bed: f32, off: f32, open: f32 };

// Sea floor and distance to the waterline, from the finest chart that reaches this far.
fn shore_at(at: vec3f) -> Shore {
    var s = vec3f(0.0);
    var left = 1.0;                  // weight the finer charts have not claimed
    for (var k = 0; k < 3; k++) {
        let c = sea.charts[k];
        if (c.ready == 0.0) { continue; }
        let rel = at - c.center;
        let p = vec2f(dot(rel, c.u), dot(rel, c.v));
        let edge = max(abs(p.x), abs(p.y));
        if (edge >= 0.98) { continue; }
        let v = textureSampleLevel(shore_charts, linear, (p * 128.0 + 128.5) / 257.0, k, 0.0).xyz;
        let w = left * (1.0 - smoothstep(0.80, 0.97, edge));
        s += v * w;
        left -= w;
        if (left <= 0.0) { break; }
    }
    s += vec3f(-200.0, 400.0, 400.0) * left;
    return Shore(s.x, s.y, s.z);
}

struct Surface { height: f32, foam: f32, wash: f32 };

fn hash1(n: f32) -> f32 { return fract(sin(n * 12.9898) * 43758.547); }

// Swell that feels the bottom: it lines up with the shore, steepens, topples and runs up the beach.
fn surf(q: vec2f, s: Shore) -> Surface {
    let exposed = smoothstep(60.0, 190.0, s.open);
    if (exposed <= 0.0 || s.off > 170.0 || s.off < -40.0) { return Surface(0.0, 0.0, 0.0); }
    let slow = textureSampleLevel(lace, repeat, (q + sea.here.xy) / 512.0, 0, 2.0).zw;
    let length_ = 31.0;
    let period = 8.0;
    let lag = (slow.x - 0.5) * 30.0;
    // Waves crowd together where they slow down.
    let travel = s.off - 9.0 * exp(-max(s.off, 0.0) / 30.0) + lag;
    let phase = travel / length_ + sea.time / period;
    let f = fract(phase);
    // A gentle back and a steep face toward the beach. Back and face meeting at a crest are one wave.
    let face = mix(0.42, 0.085, smoothstep(95.0, 38.0, s.off));
    let id = floor(phase) + select(0.0, 1.0, f > 1.0 - face);
    // Sets: some waves are bigger, and no crest is even along its length.
    let part = textureSampleLevel(lace, repeat, (q + sea.here.xy) / 1024.0 + id * vec2f(0.37, 0.61), 0, 3.0).zw;
    let big = mix(0.55, 1.15, hash1(id % 64.0)) * mix(0.35, 1.35, smoothstep(0.32, 0.68, part.x)) * exposed;
    let break_at = 30.0 + 14.0 * big + (part.y - 0.5) * 26.0;
    let gather = smoothstep(165.0, 45.0, s.off);
    let spent = smoothstep(-4.0, break_at, s.off);
    let gain = 1.25 * gather;
    let tall = gain * big * mix(0.12, 1.0, spent);
    let broken = 1.0 - smoothstep(break_at - 6.0, break_at + 5.0, s.off);
    var shape = 0.0;
    if (f > 1.0 - face) {
        let x = (f - 1.0 + face) / face;
        shape = x * x * (3.0 - 2.0 * x);
    } else { shape = pow(1.0 - f / (1.0 - face), mix(1.6, 2.6, spent)); }
    let crest = smoothstep(0.55, 1.0, shape);
    // Foam tumbles down the face, then trails behind as opening lace.
    let trail = exp(-f * 2.6) * 0.92;
    var foam = broken * max(crest, max(trail, smoothstep(0.0, 0.35, shape) * step(1.0 - face, f)));
    foam = max(foam, smoothstep(0.88, 1.0, shape) * (1.0 - smoothstep(break_at + 4.0, break_at + 22.0, s.off)) * 0.8);
    foam *= smoothstep(0.12, 0.45, big);
    // Wash: up the beach in a quarter of the time it takes to run back.
    let beat = fract((lag - 9.0) / length_ + sea.time / period);
    let up_ = select(1.0 - smoothstep(0.24, 1.0, beat), smoothstep(0.0, 0.24, beat), beat < 0.24);
    let wash = 0.42 * exposed * mix(0.5, 1.0, part.x) * (1.0 - smoothstep(2.0, 24.0, s.off));
    foam = max(foam, exposed * (1.0 - smoothstep(1.0, 15.0, s.off)) * mix(0.72, 0.28, beat));
    return Surface(tall * shape - 0.17 * gain * exposed + wash * (up_ - 0.3), foam, up_);
}

struct Water { height: f32, slope: vec2f, foam: f32, lost: f32 };

fn sheet_at(q: vec2f, k: i32, texel: f32) -> vec4f {
    let s = sea.sheets[k];
    return textureSampleLevel(wave_maps, repeat, (q + s.xy) / s.z, k, log2(max(texel * 256.0 / s.z, 1.0)));
}

// How strongly each wave map shows this close to land: long waves feel the bottom first.
fn calm_at(off: f32) -> vec3f {
    return vec3f(smoothstep(-5.0, 120.0, off), 0.12 + 0.88 * smoothstep(-5.0, 60.0, off), 0.35 + 0.65 * smoothstep(0.0, 25.0, off));
}

fn sea_height(at: vec3f, texel: f32) -> f32 {
    let q = on_sea(at);
    let s = shore_at(at);
    let c = calm_at(s.off);
    return sheet_at(q, 0, texel).x * c.x + sheet_at(q, 1, texel).x * c.y + surf(q, s).height;
}

fn sea_surface(at: vec3f, texel: f32) -> Water {
    let q = on_sea(at);
    let s = shore_at(at);
    let c = calm_at(s.off);
    var w = Water(0.0, vec2f(0.0), 0.0, 0.0);
    var fold = 1.0;
    for (var k = 0; k < 3; k++) {
        let v = sheet_at(q, k, texel);
        w.height += v.x * c[k];
        w.slope += v.yz * c[k];
        fold += (v.w - 1.0) * c[k];
        // Waves too small for a pixel still roughen it.
        let lod = log2(max(texel * 256.0 / sea.sheets[k].z, 1.0));
        w.lost += sea.sheets[k].w * c[k] * c[k] * smoothstep(0.5, 6.0, lod);
    }
    let here = surf(q, s);
    let e = clamp(texel, 0.12, 6.0);
    let ax = at + sea.east * e;
    let ay = at + sea.north * e;
    if (s.off < 175.0) {
        w.slope += vec2f(surf(q + vec2f(e, 0.0), shore_at(ax)).height, surf(q + vec2f(0.0, e), shore_at(ay)).height) / e - here.height / e;
    }
    w.height += here.height;
    w.foam = max(here.foam, 0.55 * smoothstep(0.70, 0.45, fold) * (1.0 - smoothstep(2.0, 12.0, texel)));
    return w;
}

// Where a ray meets the moving surface, metres; `flat` is where it meets the still one.
fn sea_hit(ray: vec3f, flat_: f32, scene: f32, dither: f32) -> f32 {
    let mu = dot(ray, frame.up);
    if (frame.altitude > 6000.0 || flat_ > SURF_REACH || (flat_ < 0.0 && mu > 0.02)) { return flat_; }
    let steep = max(abs(mu), 0.0008);
    var t = max(0.05, (frame.altitude - CREST) / steep);
    if (frame.altitude <= CREST) { t = 0.05; }
    let last = min(min((frame.altitude + CREST) / steep, SURF_REACH), scene + 0.5);
    if (t >= last) { return flat_; }
    let count = select(10, 26, frame.altitude < 40.0);
    // Even steps in the logarithm of distance, so each covers about as many pixels.
    let grow = pow(last / t, 1.0 / f32(count));
    var before = t;
    var above = 1.0;
    t *= mix(1.0, grow, dither);
    for (var i = 0; i <= count; i++) {
        let texel = t / frame.focal * 2.0;
        let gap = level_of(ray * t) - sea_height(ray * t, texel);
        if (gap < 0.0) {
            var lo = before;
            var hi = t;
            for (var k = 0; k < 4; k++) {
                let mid = (lo + hi) * 0.5;
                if (level_of(ray * mid) < sea_height(ray * mid, texel)) { hi = mid; } else { lo = mid; }
            }
            return (lo + hi) * 0.5;
        }
        above = gap;
        before = t;
        t *= grow;
        if (before >= last) { break; }
    }
    return select(flat_, 1e9, scene < last);
}
