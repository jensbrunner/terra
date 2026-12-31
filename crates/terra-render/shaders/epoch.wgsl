// Paints the planet-wide maps for any instant between two recorded moments.
//
// Crust is followed along with its plate, so continents slide instead of fading, and the finer
// landscape is noise fixed to the rock, so a range keeps its shape wherever it drifts.
//!include noise
//!include sphere
//!include maps

struct Epoch {
    mix_: f32, n: i32, size: i32,
    aim: i32,                       // 0: the land as it is. Else as the crust would make it, noting what rivers did to it: 1 by moment A, 2 nothing yet
    eye: vec4f,                     // where from, and the cosine beyond which nothing is seen
    held: vec4<i32>,                // where the cells of moments A and B lie, of three places
};
// Rotations as quaternions: from the world now to the rock's own frame, and from there to the
// world at each of the two moments.
struct Turn { home: vec4f, a: vec4f, b: vec4f, plate: vec4f };   // plate: colour, number

@group(0) @binding(0) var<uniform> epoch: Epoch;
@group(0) @binding(1) var<storage, read> cells: array<u32>;     // three moments
@group(0) @binding(2) var<storage, read> turns: array<Turn>;
@group(0) @binding(3) var<storage, read> names: array<u32>;     // terrane slot to turn, A then B
@group(0) @binding(4) var home_shape: texture_2d_array<f32>;    // warp in xyz, ranges in w
@group(0) @binding(5) var home_ground: texture_2d_array<f32>;   // hills, coast, hardness, swell
@group(0) @binding(6) var linear: sampler;
@group(0) @binding(7) var height_out: texture_storage_2d_array<r32float, write>;
@group(0) @binding(8) var climate_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(9) var ground_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(10) var strata_out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(11) var worn_a: texture_2d_array<f32>;        // what rivers took or left by each moment, in metres
@group(0) @binding(12) var worn_b: texture_2d_array<f32>;
@group(0) @binding(13) var<storage, read_write> carried: array<f32>;

fn turned(q: vec4f, v: vec3f) -> vec3f { return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v); }

fn cell_at(moment: u32, face: u32, at: vec2<i32>) -> vec4<u32> {
    let stride = epoch.n + 4;
    let c = clamp(at + 2, vec2(0), vec2(stride - 1));
    let i = u32(((epoch.held[moment] * 6 + i32(face)) * stride + c.y) * stride + c.x) * 4u;
    return vec4<u32>(cells[i], cells[i + 1u], cells[i + 2u], cells[i + 3u]);
}

struct Rock {
    own: f32,                       // how much of this terrane lies here
    height: f32, fold: f32, warmth: f32,
    wet: vec4f,                     // rain, trees, grass, root of ice
    edge: vec4f,                    // ridge, trench, collision; age of the sea floor
    grain: vec2f,                   // twice the angle folds run at, from east toward north
};

// Smoothed crust of one terrane around a point, ignoring its neighbours.
fn gather(moment: u32, d: vec3f, turn: u32) -> Rock {
    let s = locate(d);
    let q = (s.uv * 0.5 + 0.5) * f32(epoch.n) - 0.5;
    let base = floor(q);
    let f = q - base;
    let wx = cubic(f.x);
    let wy = cubic(f.y);
    var r = Rock(0.0, 0.0, 0.0, 0.0, vec4f(0.0), vec4f(0.0), vec2f(0.0));
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            let c = cell_at(moment, s.face, vec2<i32>(base) + vec2(i - 1, j - 1));
            if (names[moment * 256u + (c.z & 255u)] != turn) { continue; }
            let w = wx[i] * wy[j];
            r.own += w;
            r.height += w * (f32(c.x & 65535u) - 32768.0);
            r.fold += w * f32((c.x >> 16u) & 255u) / 255.0;
            r.warmth += w * (f32(c.x >> 24u) * 0.5 - 64.0);
            r.wet += w * unpack4x8unorm(c.y) * vec4f(255.0 / 32.0, 1.0, 1.0, 255.0 / 4.0);
            let kind = (c.z >> 21u) & 7u;
            let vigour = f32((c.z >> 16u) & 31u) / 31.0;
            let age = f32(c.z >> 24u);
            r.edge += w * vec4f(select(0.0, vigour, kind == 1u), select(0.0, vigour, kind == 2u), select(0.0, vigour, kind == 3u), age / 255.0);
            r.grain += w * (unpack4x8unorm(c.w).xy * 255.0 - 128.0) / 127.0;
        }
    }
    return r;
}

fn blend(a: Rock, b: Rock, t: f32) -> Rock {
    // Crust seen at only one of the moments is taken from there.
    let wa = (1.0 - t) * a.own;
    let wb = t * b.own;
    let u = wa / max(a.own, 1e-4);
    let v = wb / max(b.own, 1e-4);
    return Rock(wa + wb, a.height * u + b.height * v, a.fold * u + b.fold * v, a.warmth * u + b.warmth * v,
        a.wet * u + b.wet * v, a.edge * u + b.edge * v, a.grain * u + b.grain * v);
}

fn worn_at(moment: u32, d: vec3f) -> vec2f {
    let s = locate(d);
    let full = f32(epoch.size + 4);
    let uv = ((s.uv * 0.5 + 0.5) * f32(epoch.size) + 2.0) / full;
    if (moment == 0u) { return textureSampleLevel(worn_a, linear, uv, i32(s.face), 0.0).xy; }
    return textureSampleLevel(worn_b, linear, uv, i32(s.face), 0.0).xy;
}

// What was worn, and the water, in the nearest cell. A mean of four would throw dams across valleys and rivers one cell wide.
fn nearest_at(moment: u32, d: vec3f) -> vec2f {
    let s = locate(d);
    let at = clamp(vec2<i32>((s.uv * 0.5 + 0.5) * f32(epoch.size)), vec2(0), vec2(epoch.size - 1)) + 2;
    if (moment == 1u) { return textureLoad(worn_b, at, s.face, 0).xy; }
    return textureLoad(worn_a, at, s.face, 0).xy;
}

// A river lies in a bed of its own, below what a cell as wide as this is on average. Carried over, it
// holds the river where it was.
fn bed_at(moment: u32, d: vec3f) -> f32 {
    let w = nearest_at(moment, d);
    return w.x - DIG * max(w.y - 9.0, 0.0);
}
const DIG = 12.0;

fn home_uv(d: vec3f) -> vec3f {
    let s = locate(d);
    let size = f32(textureDimensions(home_shape).x);
    return vec3f(((s.uv * 0.5 + 0.5) * (size - 4.0) + 2.0) / size, f32(s.face));
}

// Ranges run along the belt that folded them. Noise drawn out along that line keeps its crests and
// loses the gaps between them.
fn ranges_at(at: vec3f, home: vec3f, plain: f32, r: Rock, turn: Turn) -> f32 {
    let grain = r.grain / max(r.own, 1e-4);
    let sure = clamp(length(grain) * 1.6, 0.0, 1.0) * smoothstep(0.03, 0.16, r.fold / max(r.own, 1e-4));
    if (sure < 0.02) { return plain; }
    let east = normalize(vec3f(-at.y, at.x, 1e-5));
    let angle = 0.5 * atan2(grain.y, grain.x);
    let axis = turned(turn.home, east * cos(angle) + cross(at, east) * sin(angle));
    var sum = plain * 0.28;
    for (var k = 0; k < 4; k++) {
        let step = array(-0.026, -0.013, 0.013, 0.026)[k];
        let uv = home_uv(normalize(home + axis * step));
        sum += textureSampleLevel(home_shape, linear, uv.xy, i32(uv.z), 0.0).w * array(0.14, 0.22, 0.22, 0.14)[k];
    }
    return mix(plain, clamp(0.34 + (sum - 0.34) * 1.9, 0.0, 1.1), sure);
}

struct Land { height: f32, climate: vec4f, ground: vec4f, edge: vec4f };

fn land_of(r: Rock, shape: vec4f, ground: vec4f) -> Land {
    let k = 1.0 / max(r.own, 1e-4);
    let bed = r.height * k;
    let fold = r.fold * k;
    let wet = r.wet * k;
    let dry = smoothstep(-300.0, 500.0, bed);
    let upland = smoothstep(900.0, 3400.0, bed);
    let relief = clamp(0.10 + 0.30 * ground.w + 1.35 * fold + 0.60 * upland, 0.03, 1.1) * dry;
    // A broad shallow shelf before the slope.
    var h = bed;
    if (bed < 0.0) { h = bed * max(smoothstep(0.0, -900.0, bed), 0.15); }
    h += (shape.w - 0.30) * 6200.0 * relief;
    h += ground.y * 1150.0 * (1.0 - upland) * smoothstep(-2500.0, -400.0, bed);
    h += ground.x * (160.0 + 900.0 * relief);
    h += (shape.w - 0.4) * 500.0 * smoothstep(-1500.0, -3000.0, bed);
    // Less than the true lapse: what is finer than a range would only speckle the snow.
    let warmth = r.warmth * k - 0.0030 * (max(h, 0.0) - max(bed, 0.0));
    let ice = wet.w * wet.w;
    // Woods end in groves and clearings, not at a line.
    let grove = clamp(wet.y + (ground.y * 0.9 + ground.x * 0.7) * 4.0 * wet.y * (1.0 - wet.y), 0.0, 1.0);
    let moist = wet.x * (1.0 + 0.5 * clamp(ground.y + ground.x * 0.5, -0.8, 0.8));
    return Land(h, climate_texel(Climate(warmth, moist, 0.0, relief)),
        soil_texel(Soil(grove, clamp(wet.z + (wet.y - grove) * 0.6, 0.0, 1.0), ice, clamp(0.5 + 0.9 * ground.z, 0.0, 1.0))), r.edge * k);
}

// Which terranes may lie at a point: whatever covers the four nearest cells at either moment. Every
// terrane bends its own borders, by more than a cell, so whatever lies at the bent places counts too.
var<private> list: array<u32, 8>;
var<private> count: u32 = 0u;

fn note(moment: u32, d: vec3f) {
    let s = locate(d);
    let base = vec2<i32>(floor((s.uv * 0.5 + 0.5) * f32(epoch.n) - 0.5));
    for (var k = 0u; k < 4u; k++) {
        let c = cell_at(moment, s.face, base + vec2<i32>(i32(k & 1u), i32(k >> 1u)));
        let turn = names[moment * 256u + (c.z & 255u)];
        var known = false;
        for (var i = 0u; i < count; i++) { known = known || list[i] == turn; }
        if (!known && count < 8u) {
            list[count] = turn;
            count++;
        }
    }
}

@compute @workgroup_size(8, 8)
fn paint(@builtin(global_invocation_id) id: vec3<u32>) {
    let stride = epoch.size + 4;
    let at = vec2<i32>(id.xy);
    if (any(at >= vec2(stride))) { return; }
    let d = face_direction(id.z, (vec2f(at) - 1.5) / f32(epoch.size) * 2.0 - 1.0);
    if (dot(d, epoch.eye.xyz) < epoch.eye.w) { return; }

    note(0u, d);
    note(1u, d);
    var h = 0.0;
    var climate = vec4f(0.0);
    var ground = vec4f(0.0);
    var edge = vec4f(0.0);
    var worn = 0.0;
    var water = 0.0;                            // log2 of what gathers here
    var total = 0.0;
    var first = vec4f(0.0, 0.0, 0.0, -1.0);     // colour and weight of the two strongest plates
    var second = first;
    var number = -1.0;
    for (var i = 0u; i < count; i++) {
        let turn = turns[list[i]];
        let home = turned(turn.home, d);
        let uv = home_uv(home);
        var shape = textureSampleLevel(home_shape, linear, uv.xy, i32(uv.z), 0.0);
        let bent = normalize(home + shape.xyz * 0.062);
        let then = turned(turn.a, bent);
        let soon = turned(turn.b, bent);
        note(0u, then);
        note(1u, soon);
        let r = blend(gather(0u, then, list[i]), gather(1u, soon, list[i]), epoch.mix_);
        if (r.own < 1e-3) { continue; }
        shape.w = ranges_at(d, home, shape.w, r, turn);
        let l = land_of(r, shape, textureSampleLevel(home_ground, linear, uv.xy, i32(uv.z), 0.0));
        // Sharper than linear, so sutures between terranes stay narrow.
        let w = r.own * r.own;
        h += l.height * w;
        // Where this very rock lay at either moment.
        let past = turned(turn.a, home);
        let coming = turned(turn.b, home);
        // One bed fades as the other comes, but a river that stays keeps its strength.
        water += max(nearest_at(0u, past).y - 6.0 * epoch.mix_, nearest_at(1u, coming).y - 6.0 * (1.0 - epoch.mix_)) * w;
        if (epoch.aim == 1) { worn += bed_at(0u, past) * w; }
        else if (epoch.aim == 0) { worn += mix(worn_at(0u, past).x, worn_at(1u, coming).x, epoch.mix_) * w; }
        climate += l.climate * w;
        ground += l.ground * w;
        edge += l.edge * w;
        total += w;
        if (turn.plate.w == number) { first.w += r.own; }
        else if (r.own > first.w) { second = first; first = vec4f(turn.plate.xyz, r.own); number = turn.plate.w; }
        else if (r.own > second.w) { second = vec4f(turn.plate.xyz, r.own); }
    }
    let k = 1.0 / max(total, 1e-5);
    worn *= k;
    h *= k;
    if (epoch.aim > 0) {
        let inside = at - 2;
        if (all(inside >= vec2(0)) && all(inside < vec2(epoch.size))) {
            carried[(i32(id.z) * epoch.size + inside.y) * epoch.size + inside.x] = worn;
        }
    } else {
        h += worn;
        climate.z = water;
        climate.x -= LAPSE * worn * max(total, 1e-5) * step(0.0, h);   // valleys are warmer than what they were cut into
    }
    climate *= k;
    ground *= k;
    edge *= k;
    if (epoch.aim > 0) {
        textureStore(height_out, at, id.z, vec4f(h, 0.0, 0.0, 0.0));
        textureStore(climate_out, at, id.z, climate);
        textureStore(ground_out, at, id.z, ground);
        return;
    }
    let line = select(0.0, 1.0 - smoothstep(0.10, 0.45, (first.w - second.w) / max(first.w + second.w, 1e-3)), second.w > 0.0);
    // Ridges glow yellow, trenches blue, collisions red, and plates that slide past each other white.
    let pull = edge.xyz * edge.xyz + 1e-5;
    let kind = (vec3f(1.0, 0.72, 0.12) * pull.x + vec3f(0.10, 0.45, 1.0) * pull.y + vec3f(1.0, 0.10, 0.05) * pull.z
        + vec3f(0.8) * 2e-4) / (pull.x + pull.y + pull.z + 2e-4);
    let ink = mix(0.17, 0.92, line);
    textureStore(height_out, at, id.z, vec4f(h, 0.0, 0.0, 0.0));
    textureStore(climate_out, at, id.z, climate);
    textureStore(ground_out, at, id.z, ground);
    textureStore(strata_out, at, id.z, vec4f(mix(first.xyz * first.xyz * 0.45, kind, line) * ink, ink));
}
