// Wears one tile of land down by running water, twice as fine as the tile it lies in: see `wear.rs`.
//
// Nothing here may depend on which tile a cell is worked out for. So every step looks at the cells next
// door only, there are as many steps as the margin is wide, and all chance comes from the whole numbers of
// a cell on its face. Two tiles then agree on what they share to the last bit.
//!include terrain

struct Job {
    origin: vec2<i32>,               // the first cell of the window, on its face
    face: i32, level: i32,
    above: vec2<i32>,                // the first cell of the window of the tile above
    first: u32, cell: f32,           // whether there is no tile above; metres
    layer: i32, above_layer: i32,    // where it is kept, and the tile above
};

struct Ground { height: f32, fold: f32, rock: u32, more: u32 };      // height: before water came; rock: how steep and how weak; more: log2 of the water there can be, and how much the layers of the rock differ
struct State { height: f32, drained: f32, way: f32, held: f32 }; // way: 0..7, where water goes, -1 in a hollow, -2 in the bed of a wide river; held: water of a river of the tile above

@group(1) @binding(0) var<uniform> job: Job;
@group(1) @binding(1) var above: texture_2d_array<u32>;
@group(1) @binding(2) var<storage, read> rocks: array<f32>;
@group(1) @binding(3) var<storage, read_write> ground: array<Ground>;
@group(2) @binding(0) var<storage, read> now: array<State>;
@group(2) @binding(1) var<storage, read_write> next: array<State>;
struct Turn { now: u32 };
@group(3) @binding(0) var<uniform> turn: Turn;
@group(3) @binding(1) var kept: texture_storage_2d_array<rg32uint, write>;
const AROUND = array<vec2<i32>, 8>(vec2(1, 0), vec2(1, 1), vec2(0, 1), vec2(-1, 1), vec2(-1, 0), vec2(-1, -1), vec2(0, -1), vec2(1, -1));
const DIAGONAL: f32 = 1.41421356;
// A river is passed on to the next finer tile when it drains so many cells.
const RIVER: f32 = 5.0;
const CONCAVE: f32 = 0.45;


fn slot(c: vec2<i32>) -> u32 { return u32(c.y * WORN_SIDE + c.x); }
fn run_of(k: i32) -> f32 { return select(1.0, DIAGONAL, (k & 1) == 1); }

// Gradient noise over the cells of a face. `size` is the power of two of finest cells between lattice points.
// The lattice is turned, by whole numbers, so that it does not lie along the grid.
fn flat_noise(g: vec2<i32>, size: i32, seed: i32) -> f32 {
    let fine = g << vec2(u32(WORN_LAST - job.level));
    var p = vec2(3 * fine.x + 4 * fine.y, 3 * fine.y - 4 * fine.x);
    if ((size & 1) == 1) { p = vec2(5 * fine.x, 5 * fine.y); }
    let mask = (1 << u32(size)) - 1;
    let cell = p >> vec2(u32(size));
    let f = vec2f(p & vec2(mask)) / f32(mask + 1);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var v: array<f32, 4>;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k & 1, k >> 1u);
        let r = hash3(vec3(cell + o, seed * 32 + size + job.face * 7919)) * 2.0 - 1.0;
        v[k] = dot(r.xy, f - vec2f(o));
    }
    return mix(mix(v[0], v[1], u.x), mix(v[2], v[3], u.x), u.y) * 1.5;
}

fn fbm(g: vec2<i32>, size: i32, octaves: i32, seed: i32) -> f32 {
    var sum = 0.0;
    var a = 0.6;
    for (var o = 0; o < octaves; o++) { sum += flat_noise(g, size - o, seed) * a; a *= 0.5; }
    return sum;
}

// Where a cell lies among those of the planet's maps.
struct Seat { base: vec2<i32>, f: vec2f };
fn seat_of(g: vec2<i32>) -> Seat {
    let fine = u32(1 << u32(job.level)) * 512u / u32(MAP_SIZE);     // cells to one of the maps
    let p = 2 * g - i32(fine);                                  // in halves, for the maps know middles
    let whole = p >> vec2(firstTrailingBit(fine) + 1u);
    return Seat(whole, vec2f(p - whole * i32(2u * fine)) / f32(2u * fine));
}

struct Maps { height: f32, climate: Climate, soil: Soil };
fn maps_at(g: vec2<i32>) -> Maps {
    let s = seat_of(g);
    let wx = cubic(s.f.x); let wy = cubic(s.f.y);
    var h = 0.0; var a = vec4f(0.0); var b = vec4f(0.0);
    for (var k = 0; k < 16; k++) {
        let c = inside(s.base + vec2(k & 3, k >> 2u) - 1);
        let w = wx[k & 3] * wy[k >> 2u];
        h += textureLoad(land_height, c, job.face, 0).x * w;
        a += textureLoad(land_climate, c, job.face, 0) * w;
        b += textureLoad(land_ground, c, job.face, 0) * w;
    }
    return Maps(h, climate_of(a), soil_of(b));
}

// Warm, level country with hardly any rain belongs to the dunes.
fn sandy(c: Climate) -> f32 {
    return (1.0 - smoothstep(0.12, 0.34, c.rain)) * smoothstep(7.0, 13.0, c.warmth) * (1.0 - smoothstep(0.06, 0.18, c.relief));
}
fn dry_of(rain: f32) -> f32 { return 1.0 - smoothstep(0.25, 0.75, rain); }

struct Rock { steep: f32, fold: f32, weak: f32 };
fn rock_of(g: vec2<i32>, m: Maps) -> Rock {
    if (m.height < -2.0) { return Rock(0.0, 0.0, -1.0); }
    let rugged = clamp(m.climate.relief * 1.25 - 0.05, 0.0, 1.0);
    let dry = dry_of(m.climate.rain);
    let swell = fbm(g, 15, 4, 21);
    let lift = clamp(1.0 + 2.4 * swell, 0.30, 2.4);
    let steep = (17.0 + 58.0 * pow(rugged, 1.3)) * lift * (1.0 - 0.75 * sandy(m.climate));
    let folds = flat_noise(g, 16, 31) + 0.4 * flat_noise(g, 14, 32);
    var fold = folds * (90.0 + 420.0 * rugged) * (1.0 - 0.75 * dry);
    let joints = fbm(g, 12, 4, 41);
    var weak = clamp(1.0 + 1.5 * joints, 0.35, 2.2) * (1.3 - 0.6 * m.soil.hardness);
    if (job.cell < 25.0) {
        let cleft = 1.0 - 3.2 * abs(fbm(g, 7, 3, 91));
        let uneven = fbm(g, 8, 4, 92);
        fold += 16.0 * uneven;
        weak *= clamp(0.72 + 0.75 * max(cleft, 0.0) + 0.5 * uneven, 0.3, 1.8);
    }
    // Under ice no water runs.
    return Rock(steep, fold, weak * (1.0 - smoothstep(20.0, 150.0, m.soil.ice)) + 1e-3);
}

// A cell of the tile above, or of the maps where there is none.
fn upper(c: vec2<i32>) -> State {
    if (job.first == 1u) { return map_state(c); }
    let v = textureLoad(above, clamp(c, vec2(0), vec2(WORN_KEPT - 1)), job.above_layer, 0);
    let flow = unpack2x16float(v.y);
    return State(bitcast<f32>(v.x), exp2(flow.x), flow.y, 0.0);
}
fn inside(c: vec2<i32>) -> vec2<i32> { return clamp(c + GUTTER, vec2(0), vec2(MAP_SIZE + 2 * GUTTER - 1)); }
// Water from far away runs in the rivers of the planet, which are lines; only what falls nearby is followed here.
fn map_state(c: vec2<i32>) -> State {
    return State(textureLoad(land_height, inside(c), job.face, 0).x, job.cell * job.cell * 4.0, -1.0, 0.0);
}


// The river nearest to a cell, and the mountains the ground has raised there. Cells go by blocks, each with a centre of its own, so that no tile rounds differently.
struct Around { river: River, peaks: Relief, kinds: vec4f };
fn around_of(g: vec2<i32>, m: Maps) -> Around {
    let first = job.origin >> vec2(8u);
    let block = g >> vec2(8u);
    let p = u32((block.y - first.y) * 4 + block.x - first.x);
    let d = (vec2f(g - block * 256) - 128.0) * (job.cell / RADIUS);
    let q = sphere_offset(p, d);
    let rugged = clamp(m.climate.relief * 1.25 - 0.05, 0.0, 1.0);
    let shaped = clamp(m.climate.shaped, 0.0, 1.0);
    let river = river_at(p, q, normalize(patch_up(p) + q / RADIUS), lookup(p, d), m.height, rugged, shaped, 1.0);
    let kinds = kinds_at(p, q, m.climate);
    // They know nothing finer than some 20 m.
    var peaks = Relief(0.0, 0.0, vec3f(0.0), 0.0);
    if (job.cell > 15.0 && rugged > 0.02) { peaks = ranges(p, q, job.cell, kinds, rugged, shaped); }
    return Around(river, peaks, kinds);
}

@compute @workgroup_size(8, 8)
fn seed(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (any(c >= vec2(WORN_SIDE))) { return; }
    let g = job.origin + c;
    let m = maps_at(g);
    let rock = rock_of(g, m);
    var most = 0.0;
    // Bent a little on the way, for water on a grid likes to run along it and across its corners.
    let size = WORN_LAST - job.level;
    let bend = vec2f(flat_noise(g, size + 6, 81) + 0.5 * flat_noise(g, size + 5, 83), flat_noise(g, size + 6, 82) + 0.5 * flat_noise(g, size + 5, 84)) * 1.1;
    // In cells of the tile above.
    var whole = (g >> vec2(1u)) - job.above;
    var f = vec2f(g & vec2(1)) * 0.5;
    if (job.first == 1u) { let s = seat_of(g); whole = s.base; f = s.f; }
    f += bend;
    let step = vec2<i32>(floor(f));
    whole += step;
    f -= vec2f(step);
    let around = around_of(g, m);
    let wet = around.river;
    // Tables are layer upon layer; elsewhere that shows here and there.
    let layered = clamp(0.12 + 0.9 * around.kinds.z + 0.45 * smoothstep(0.15, 0.45, flat_noise(g, 15, 61)), 0.0, 1.0);
    let wx = sharp(f.x); let wy = sharp(f.y);
    var h = 0.0;
    var low = 1e9; var high = -1e9;
    var river = vec4f(0.0);          // closeness, height, water
    for (var k = 0; k < 16; k++) {
        let o = vec2(k & 3, k >> 2u) - 1;
        let s = upper(whole + o);
        h += s.height * wx[k & 3] * wy[k >> 2u];
        if (all(o >= vec2(0)) && all(o <= vec2(1))) { low = min(low, s.height); high = max(high, s.height); }
        most = max(most, s.drained);
        if (s.drained < RIVER * 4.0 * job.cell * job.cell || s.way < 0.0 || s.height < -2.0) { continue; }
        let run = AROUND[i32(s.way)];
        let r = upper(whole + o + run);
        let d = f - vec2f(o);
        let t = clamp(dot(d, vec2f(run)) / dot(vec2f(run), vec2f(run)), 0.0, 1.0);
        let away = d - vec2f(run) * t;
        // A chain of cells that touch, one wide.
        let along = vec2f(run);
        let aside = select(d.x * along.y + d.y * along.x, d.x * along.y - d.y * along.x, run.x * run.y != 0);
        let past = length(away - vec2f(-along.y, along.x) * dot(away, vec2f(-along.y, along.x)) / dot(along, along));
        if (abs(aside) < 0.30 && past < 0.34 && s.drained > river.z) {
            // Always a little more further down, which is how the river finds its way.
            river = vec4f(1.0, mix(s.height, min(r.height, s.height), t), s.drained, mix(s.drained, max(r.drained, s.drained * 1.0001), t));
        }
    }
    h = clamp(h, low - (high - low) * 0.1, high + (high - low) * 0.1);
    let area = job.cell * job.cell;
    var s = State(h, area, 0.0, 0.0);
    // Where the land has worn down below a river, the river has come down with it.
    let level = min(wet.level, max(h + 2.0, 0.0));
    if (wet.bank < max(0.6 * job.cell - wet.width * 0.5, 0.25 * job.cell)) {
        s = State(level, 1e9, -2.0, 0.0);
    } else if (river.x > 0.0) {
        s = State(river.y, river.z, 0.0, river.w);
    } else if (rock.weak > 0.0) {
        // What this size adds to the land: uneven ground for the water to find its way through.
        let dry = dry_of(m.climate.rain);
        let tall = pow(job.cell, 0.65) * rock.steep / 60.0 * mix(1.0, 0.8, dry)
            * (1.0 + 0.8 * smoothstep(8.0, 30.0, job.cell) * (1.0 - smoothstep(200.0, 700.0, job.cell))) * mix(0.5, 1.0, smoothstep(3.0, 12.0, job.cell));
        // Tables are flat on top, and ice has planed what lies under it.
        let even = (1.0 - 0.85 * around.kinds.z) * (1.0 - smoothstep(20.0, 150.0, m.soil.ice));
        let bumps = flat_noise(g, size + 6, 71) + 0.35 * flat_noise(g, size + 5, 73);
        s.height = max(h + tall * even * (bumps * 0.9 + 0.30), min(h, 0.5));
        // So does what the ranges show only at this size: water has them to cut into.
        let peaks = around.peaks;
        s.height += select(peaks.height - peaks.coarse, peaks.height, job.first == 1u) * wet.clear * smoothstep(-5.0, 160.0, m.height);
        // Dry country is a high plain that canyons eat into.
        if (job.first == 1u) { s.height += 330.0 * dry * smoothstep(0.0, 8.0, m.climate.warmth) * smoothstep(20.0, 300.0, m.height) * (1.0 - sandy(m.climate)); }
        // Level ground beside a wide river.
        if (wet.bank < 1e8) {
            let room = 10.0 + wet.width * 0.7;
            s.height = mix(level + 0.6 + max(wet.bank, 0.0) * 0.012, max(s.height, level + 0.6), smoothstep(0.1, 1.0, wet.bank / room));
        }
    }
    ground[slot(c)] = Ground(s.height, rock.fold, pack2x16float(vec2f(rock.steep, rock.weak)), pack2x16float(vec2f(log2(most * 1.06 + 64.0 * job.cell * job.cell), layered)));
    next[slot(c)] = s;
}

fn hard_at(h: f32) -> f32 {
    let p = h + 1e4;
    let k = u32(max(p, 0.0));
    return mix(rocks[k & 4095u], rocks[(k + 1u) & 4095u], fract(p));
}

@compute @workgroup_size(8, 8)
fn wear(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = vec2<i32>(id.xy);
    if (any(c >= vec2(WORN_SIDE))) { return; }
    let i = slot(c);
    var s = now[i];
    let here = ground[i];
    let rock = unpack2x16float(here.rock);
    let steep = rock.x;
    let weak = rock.y;
    let more = unpack2x16float(here.more);
    let most = exp2(more.x);
    if (any(c == vec2(0)) || any(c == vec2(WORN_SIDE - 1))) { next[i] = s; return; }
    let g = job.origin + c;
    let area = job.cell * job.cell;
    var drained = area;
    var best = vec2f(0.0, -1.0);
    var least = 1e9;
    var fed = false;                 // whether the river comes from further up
    var down = vec2f(s.held, -1.0);
    var bed_below = 0.0;
    var below = 0.0;
    var brink = 1e9;
    var shore = 1e9;
    var mean = 0.0;
    var jump = 0.0;
    let hard = mix(0.42, hard_at(s.height + here.fold), more.y);
    let stands = min(0.15 + steep * 0.0095, 0.80) * (0.62 + 2.3 * hard * hard) * (1.32 - 0.34 * min(weak, 2.2));
    for (var k = 0; k < 8; k++) {
        var n = now[slot(c + AROUND[k])];
        // Water cuts no deeper than the sea.
        if (weak > 0.0) { n.height = max(n.height, 0.0); }
        if (i32(n.way) == ((k + 4) & 7)) { drained += n.drained; 
            fed = fed || n.drained > 0.3 * s.held;
        }
        if (s.held > 0.0 && n.held > down.x) { down = vec2f(n.held, f32(k)); bed_below = n.height; }
        mean += n.height * 0.125;
        jump = max(jump, abs(n.height - s.height));
        let luck = hash3(vec3(g, job.level * 64 + k));
        let run = run_of(k);
        let fall = (s.height - n.height) / run;
        least = min(least, n.height);
        if (n.way != -2.0) { shore = min(shore, n.height); }
        // Only ever down, so that no water runs in a circle; and a river stays in its bed.
        if (fall > 0.0) {
            let score = fall * (0.7 + 0.6 * luck.x);
            if (score > best.x) { best = vec2f(score, f32(k)); below = n.height; }
        }
        brink = min(brink, n.height + stands * (0.92 + 0.16 * luck.y) * run * job.cell);
    }
    // A river keeps its level, but never stands above its banks like a dam.
    if (s.way == -2.0) {
        s.height = min(s.height, max(min(shore, brink), 0.0));
        next[i] = s;
        return;
    }
    s.drained = min(drained, most);
    s.way = select(best.y, down.y, down.y >= 0.0);
    // What the tile above knows of the water further up than any round can reach.
    if (s.drained < 0.6 * s.held) { s.drained = s.held; }
    // Loose strands are not rivers.
    if (!fed && turn.now >= 4u && turn.now < 14u) { s.held = 0.0; }
    if (weak > 0.05 && s.held == 0.0) {
        if (best.y >= 0.0) {
            // The more water, the nearer to what it runs to; the crests stay as they were.
            // A slope sheds the rain that falls on it as a sheet; channels begin where more has come together.
            let begins = 4e3 + 1.2e5 / steep;
            let cut = 1.5 * pow(s.drained / (4.0 * area), CONCAVE) * weak * (1.7 - 1.35 * hard) * smoothstep(0.15, 1.3, s.drained / begins);
            let run = run_of(i32(best.y)) * job.cell;
            let bed = below + steep * (0.5 + steep * 0.022) * run / pow(s.drained, CONCAVE);
            s.height = mix(s.height, (here.height + cut * min(bed, here.height)) / (1.0 + cut), 0.5);
        }
    }
    // What is too steep falls, under ice as well.
    if (weak > 0.0 && s.held == 0.0) {
        s.height = min(s.height, max(brink, least));
        // Soil creeps downhill and rounds what stands between channels; bare hard rock keeps its edges.
        let creep = min(0.22, 30.0 / area) * mix(1.0, 0.3, smoothstep(0.6, 1.1, jump / job.cell)) / (1.0 + s.drained / 2.5e4);
        s.height += (mean - s.height) * creep;
    }
    // No stream runs along the top of a wall.
    if (weak > 0.0 && s.held > 0.0) { s.height = min(s.height, mean); }
    // Hollows fill until they spill: nothing lies lower than what its water runs to.
    if (weak > 0.05) { s.height = max(s.height, select(least, select(below, bed_below, down.y >= 0.0), s.way >= 0.0) + 2e-4 * job.cell); }
    next[i] = s;
}

// Hands the tile on, without most of its margin.
@compute @workgroup_size(8, 8)
fn keep(@builtin(global_invocation_id) id: vec3<u32>) {
    let to = vec2<i32>(id.xy);
    if (any(to >= vec2(WORN_KEPT))) { return; }
    let i = slot(to + (WORN_SIDE - WORN_KEPT) / 2);
    let s = now[i];
    textureStore(kept, to, job.layer, vec4(bitcast<u32>(s.height), pack2x16float(vec2f(log2(max(s.drained, 1.0)), s.way)), 0u, 0u));
}
