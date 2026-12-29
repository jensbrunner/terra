// The planet's air: a cold layer below and a warm one above, turned by the planet and driven by its climate.
// Where the slope between them grows steep the flow breaks into travelling storms by itself.
//!include noise
//!include sphere
//!include maps

struct Stage { from_: u32, to: u32, dt: f32, salt: u32 };
@group(0) @binding(0) var<uniform> stage: Stage;
// Three states, each two layers of six faces with gutter. xyz: wind along the axes of the planet, m/s;
// w: thickness, metres.
@group(0) @binding(1) var<storage, read_write> air: array<vec4f>;
// x: smoothed height of the ground, y: warmth at sea level, z: rain, w: land.
@group(0) @binding(2) var<storage, read_write> grounds: array<vec4f>;
@group(1) @binding(0) var land_height: texture_2d_array<f32>;
@group(1) @binding(1) var land_climate: texture_2d_array<f32>;
@group(1) @binding(2) var linear: sampler;
@group(2) @binding(0) var winds_out: texture_storage_2d_array<rgba16float, write>;
@group(3) @binding(0) var moisture: texture_2d_array<f32>;
@group(3) @binding(1) var smooth_: sampler;

const N: i32 = AIR_CELLS;
const STRIDE: i32 = AIR_CELLS + 2 * GUTTER;
const LAYER: i32 = 6 * STRIDE * STRIDE;
const SPIN: f32 = 1.458e-4;          // twice the planet's turn, 1/s
// How strongly the top and the slope between the layers pull. The top is far weaker than in truth: its
// waves would be too fast to follow, and they carry no weather.
const PULL_TOP: f32 = 3.0;
const PULL_BETWEEN: f32 = 1.6;
const TOP: f32 = 12000.0;            // metres, on average
const WARM_EDGE: f32 = 2000.0;       // height between the layers over the warmest and the coldest places
const COLD_EDGE: f32 = 7200.0;
const WARM_AT: f32 = 20.0;             // where that is, °C at sea level
const COLD_AT: f32 = 0.0;
const DRIVE: f32 = 1.8;               // more than 1 blows storms along faster
const LASTS: f32 = 1.2e6;            // and that of the top
const HEATING: f32 = 6.0e5;          // seconds for sun and frost to restore that slope
const BRAKE: f32 = 1.2e6;            // m²/s
const LATENT: f32 = 0.05;             // m/s of cold air turned warm in the hardest rain
const CALM: f32 = 1.5e-5;            // evens out what is as small as a cell, 1/s

fn cell_at(face: i32, x: i32, y: i32) -> i32 { return (face * STRIDE + y + GUTTER) * STRIDE + x + GUTTER; }

fn place(face: i32, x: i32, y: i32) -> vec3f {
    return face_direction(u32(face), (vec2f(vec2(x, y)) + 0.5) / f32(N) * 2.0 - 1.0);
}

fn inside(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < N && y < N; }

fn map_uv(d: vec3f) -> vec3f {
    let at = locate(d);
    let size = f32(textureDimensions(land_height).x);
    return vec3f(((at.uv * 0.5 + 0.5) * (size - 2.0 * f32(GUTTER)) + f32(GUTTER)) / size, f32(at.face));
}

// The ground as the air feels it, averaged over a cell.
@compute @workgroup_size(8, 8)
fn survey(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x) - GUTTER;
    let y = i32(id.y) - GUTTER;
    if (max(x, y) >= N + GUTTER) { return; }
    var sum = vec4f(0.0);
    for (var k = 0; k < 64; k++) {
        let at = (vec2f(vec2(x, y)) + 0.5 + (vec2f(vec2(k % 8, k / 8)) - 3.5) * 0.3) / f32(N) * 2.0 - 1.0;
        let uv = map_uv(face_direction(id.z, at));
        let height = textureSampleLevel(land_height, linear, uv.xy, u32(uv.z), 0.0).x;
        let climate = climate_of(textureSampleLevel(land_climate, linear, uv.xy, u32(uv.z), 0.0));
        let up = max(height, 0.0);
        sum += vec4f(up, climate.warmth + up * LAPSE, climate.rain, smoothstep(-50.0, 50.0, height));
    }
    grounds[cell_at(i32(id.z), x, y)] = sum / 64.0;
}

// How high the cold layer reaches where nothing moves.
fn edge_at(g: vec4f) -> f32 { return mix(WARM_EDGE, COLD_EDGE, smoothstep(WARM_AT, COLD_AT, g.y)); }
// And the top, if the wind near the ground stood still: high over warm air. This keeps the wind aloft going.
fn top_at(g: vec4f) -> f32 { return TOP + 700.0 - (edge_at(g) - 3500.0) * PULL_BETWEEN / PULL_TOP * DRIVE; }
fn rock(g: vec4f) -> f32 { return 900.0 * (1.0 - exp(-g.x / 1500.0)); }

struct Axes { x: vec3f, y: vec3f };
// What a difference between neighbouring cells means per metre along the ground.
fn axes_at(face: i32, x: i32, y: i32, up: vec3f) -> Axes {
    let a = (place(face, x + 1, y) - place(face, x - 1, y)) * 0.5 * RADIUS;
    let b = (place(face, x, y + 1) - place(face, x, y - 1)) * 0.5 * RADIUS;
    let p = cross(b, up);
    let q = cross(up, a);
    return Axes(p / dot(a, p), q / dot(b, q));
}

// A first sky: the wind that such a slope asks for, stirred a little.
@compute @workgroup_size(8, 8)
fn start(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x) - GUTTER;
    let y = i32(id.y) - GUTTER;
    let face = i32(id.z);
    if (max(x, y) >= N + GUTTER) { return; }
    let up = place(face, x, y);
    let i = cell_at(face, x, y);
    let g = grounds[i];
    let edge = edge_at(g) + 700.0 * noise(up * 7.0, i32(stage.salt)) + 350.0 * noise(up * 15.0, i32(stage.salt) + 1);
    let top = top_at(g);
    var wind = vec3f(0.0);
    if (inside(x, y)) {
        let axes = axes_at(face, x, y, up);
        let slope = axes.x * (edge_at(grounds[i + 1]) - edge_at(grounds[i - 1])) * 0.5
            + axes.y * (edge_at(grounds[i + STRIDE]) - edge_at(grounds[i - STRIDE])) * 0.5;
        let turn = SPIN * up.z;
        wind = cross(up, slope) * -PULL_BETWEEN * turn / (turn * turn + 1.5e-9);
        wind *= min(1.0, 45.0 / max(length(wind), 1.0));
    }
    let low = max(edge - rock(g), 700.0);
    for (var s = 0; s < 3; s++) {
        air[s * 2 * LAYER + i] = vec4f(vec3f(0.0), low);
        air[(s * 2 + 1) * LAYER + i] = vec4f(wind, max(top - rock(g) - low, 700.0));
    }
}

// How hard it rains over a cell, 0..1; see `moist.wgsl`.
fn rain_at(face: i32, x: i32, y: i32) -> f32 {
    let size = f32(textureDimensions(moisture).x);
    var sum = 0.0;
    for (var k = 0; k < 16; k++) {
        let at = (vec2f(vec2(x, y)) + (vec2f(vec2(k % 4, k / 4)) + 0.5) * 0.25) / f32(N);
        sum += textureSampleLevel(moisture, smooth_, (at * (size - 2.0 * f32(GUTTER)) + f32(GUTTER)) / size, face, 0.0).w;
    }
    return sum / 16.0;
}

fn first(m2: vec4f, m1: vec4f, p1: vec4f, p2: vec4f) -> vec4f { return ((p1 - m1) * 8.0 - (p2 - m2)) / 12.0; }
fn fourth(m2: vec4f, m1: vec4f, o: vec4f, p1: vec4f, p2: vec4f) -> vec4f { return m2 + p2 - 4.0 * (m1 + p1) + 6.0 * o; }

@compute @workgroup_size(8, 8)
fn flow(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x);
    let y = i32(id.y);
    let face = i32(id.z);
    if (max(x, y) >= N) { return; }
    let up = place(face, x, y);
    let i = cell_at(face, x, y);
    let axes = axes_at(face, x, y, up);
    let g = grounds[i];
    let old = i32(stage.from_) * 2 * LAYER + i;

    var here: array<vec4f, 2>;
    var dx: array<vec4f, 2>;
    var dy: array<vec4f, 2>;
    var rough: array<vec4f, 2>;
    var damp: array<vec3f, 2>;
    for (var k = 0; k < 2; k++) {
        let c = old + k * LAYER;
        let o = air[c];
        let l2 = air[c - 2]; let l1 = air[c - 1]; let r1 = air[c + 1]; let r2 = air[c + 2];
        let d2 = air[c - 2 * STRIDE]; let d1 = air[c - STRIDE]; let u1 = air[c + STRIDE]; let u2 = air[c + 2 * STRIDE];
        here[k] = o;
        dx[k] = first(l2, l1, r1, r2);
        dy[k] = first(d2, d1, u1, u2);
        rough[k] = fourth(l2, l1, o, r1, r2) + fourth(d2, d1, o, u1, u2);
        // Waves that rush from nowhere in particular are braked where they stream together; storms, which
        // turn and hardly stream together, are not.
        let ru = air[c + 1 + STRIDE].xyz; let rd = air[c + 1 - STRIDE].xyz;
        let lu = air[c - 1 + STRIDE].xyz; let ld = air[c - 1 - STRIDE].xyz;
        let right = dot(axes.x, r2.xyz - o.xyz) + dot(axes.y, ru - rd);
        let left = dot(axes.x, o.xyz - l2.xyz) + dot(axes.y, lu - ld);
        let above = dot(axes.y, u2.xyz - o.xyz) + dot(axes.x, ru - lu);
        let below = dot(axes.y, o.xyz - d2.xyz) + dot(axes.x, rd - ld);
        damp[k] = (axes.x * (right - left) + axes.y * (above - below)) * 0.25;
    }
    // The ground has to be as smooth as the air, or air at rest would stream down its steps.
    let rx = first(vec4f(rock(grounds[i - 2])), vec4f(rock(grounds[i - 1])), vec4f(rock(grounds[i + 1])), vec4f(rock(grounds[i + 2]))).x;
    let ry = first(vec4f(rock(grounds[i - 2 * STRIDE])), vec4f(rock(grounds[i - STRIDE])), vec4f(rock(grounds[i + STRIDE])), vec4f(rock(grounds[i + 2 * STRIDE]))).x;
    let edge = here[0].w + rock(g);
    let top = edge + here[1].w;
    let ex = dx[0].w + rx;
    let ey = dy[0].w + ry;
    let press_top = (axes.x * (ex + dx[1].w) + axes.y * (ey + dy[1].w)) * PULL_TOP;
    let press_low = press_top + (axes.x * ex + axes.y * ey) * PULL_BETWEEN;

    // Sun and frost turn one layer into the other; the total stays.
    // And neither may run out.
    let turned = (edge_at(g) - edge) / HEATING + (max(1500.0 - here[0].w, 0.0) - max(1500.0 - here[1].w, 0.0)) / 1.5e4
        // What rains gives its warmth to the air, which rises and draws in more: this winds storms up.
        - rain_at(face, x, y) * LATENT;
    let spare = (top_at(g) - top) / LASTS;
    let drag = array<f32, 2>(mix(1.0 / 4.3e5, 1.0 / 1.7e5, g.w) + g.x * 2.0e-9, 1.0 / 3.0e6);
    for (var k = 0; k < 2; k++) {
        let o = here[k];
        let ux = dot(o.xyz, axes.x);
        let uy = dot(o.xyz, axes.y);
        let spread = dot(axes.x, dx[k].xyz) + dot(axes.y, dy[k].xyz);
        let press = select(press_top, press_low, k == 0);
        var change = vec4f(
            -(dx[k].xyz * ux + dy[k].xyz * uy) - cross(up, o.xyz) * SPIN * up.z - press - o.xyz * drag[k],
            -(dx[k].w * ux + dy[k].w * uy) - o.w * spread + select(-turned, turned, k == 0) + spare * 0.5);
        change += vec4f(damp[k] * BRAKE, 0.0) - rough[k] * CALM;
        var next = air[k * LAYER + i] + change * stage.dt;
        next = vec4f(next.xyz - up * dot(next.xyz, up), max(next.w, 500.0));
        let speed = length(next.xyz);
        next = vec4f(next.xyz * min(1.0, 90.0 / max(speed, 1.0)), next.w);
        air[i32(stage.to) * 2 * LAYER + k * LAYER + i] = next;
    }
}

// Fill the gutters from the faces next door.
@compute @workgroup_size(64)
fn mend(@builtin(global_invocation_id) id: vec3<u32>) {
    let along = i32(id.x) - GUTTER;
    if (along >= N + GUTTER) { return; }
    let deep = i32(id.y) / 4;
    let side = i32(id.y) % 4;
    let face = i32(id.z);
    let beyond = select(N + deep, -1 - deep, side % 2 == 0);
    let c = select(vec2(along, beyond), vec2(beyond, along), side < 2);
    let at = locate(place(face, c.x, c.y));
    let p = clamp((at.uv * 0.5 + 0.5) * f32(N) - 0.5, vec2f(0.0), vec2f(f32(N) - 1.0));
    let base = floor(p);
    let t = p - base;
    // Through four cells, for straight lines would show as a seam.
    let wx = curve(t.x);
    let wy = curve(t.y);
    for (var k = 0; k < 2; k++) {
        let layer = i32(stage.to) * 2 * LAYER + k * LAYER;
        var sum = vec4f(0.0);
        for (var j = 0; j < 4; j++) {
            for (var i = 0; i < 4; i++) {
                let q = clamp(vec2<i32>(base) + vec2(i, j) - 1, vec2(0), vec2(N - 1));
                sum += air[layer + cell_at(i32(at.face), q.x, q.y)] * wx[i] * wy[j];
            }
        }
        air[layer + cell_at(face, c.x, c.y)] = sum;
    }
}

fn curve(t: f32) -> vec4f {
    return vec4f(-t * (t - 1.0) * (t - 2.0) / 6.0, (t + 1.0) * (t - 1.0) * (t - 2.0) * 0.5,
        -(t + 1.0) * t * (t - 2.0) * 0.5, (t + 1.0) * t * (t - 1.0) / 6.0);
}

// The state as a map to look winds up in. First six layers: wind near the ground, w: how fast it streams
// together there, 1e-5/s. Then: wind aloft, w: warmth of the air at sea level.
@compute @workgroup_size(8, 8)
fn tell(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x) - GUTTER;
    let y = i32(id.y) - GUTTER;
    if (max(x, y) >= N + GUTTER) { return; }
    let face = i32(id.z);
    let i = cell_at(face, x, y);
    let low = air[i];
    let high = air[LAYER + i];
    var meets = 0.0;
    // In the gutter that of the next cell inside will do.
    let q = clamp(vec2(x, y), vec2(0), vec2(N - 1));
    let c = cell_at(face, q.x, q.y);
    let up = place(face, q.x, q.y);
    let axes = axes_at(face, q.x, q.y, up);
    meets = -(dot(axes.x, air[c + 1].xyz - air[c - 1].xyz) + dot(axes.y, air[c + STRIDE].xyz - air[c - STRIDE].xyz)) * 0.5;
    let g = grounds[i];
    let edge = low.w + rock(g);
    // The deeper the cold layer, the colder it is.
    let warmth = g.y - (edge - edge_at(g)) / (COLD_EDGE - WARM_EDGE) * 40.0;
    textureStore(winds_out, id.xy, id.z, vec4f(low.xyz, meets * 1e5));
    textureStore(winds_out, id.xy, id.z + 6u, vec4f(high.xyz, warmth));
}
