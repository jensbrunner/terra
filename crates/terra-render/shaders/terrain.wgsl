// The one definition of the planet's solid surface below the resolution of the maps.
//!include noise
//!include sphere
//!include maps

// Everything a compute pass needs to evaluate the surface near one point.
struct Patch {
    normal: vec3f, half: f32,        // face normal; half extent in radians
    u: vec3f, au: f32,               // face u axis; centre angle
    v: vec3f, av: f32,
    texel: vec2<i32>, layer: u32, face: u32,
    fraction: vec2f, spacing: f32, size: f32,
    cells: array<vec4<i32>, OCTAVES>,
    fractions: array<vec4f, OCTAVES>,
    center: vec4f, center_low: vec4f,
    worn: vec4f, worn_above: vec4f,  // where the centre lies among the cells of a worn tile, its layer (none below 0), cells per radian
};

struct Reach {
    a: vec3f, level_a: f32,
    b: vec3f, level_b: f32,
    width: vec2f, valley: f32, lives: f32,           // lives: its loops are in its course already
};

@group(0) @binding(0) var land_height: texture_2d_array<f32>;
@group(0) @binding(1) var land_climate: texture_2d_array<f32>;
@group(0) @binding(2) var land_ground: texture_2d_array<f32>;
@group(0) @binding(3) var<storage, read> patches: array<Patch>;
@group(0) @binding(4) var<storage, read> reaches: array<Reach>;
@group(0) @binding(5) var<storage, read> river_bins: array<u32>;
@group(0) @binding(6) var<storage, read> river_lists: array<u32>;
@group(0) @binding(7) var massif: texture_2d_array<f32>;
// Land worn down by water: see `wear.rs`. Height, and how much water runs there which way.
@group(0) @binding(8) var worn_cells: texture_2d_array<u32>;

struct Surface {
    height: f32,                     // ground, or water where it lies above
    parent: f32,                     // the same, as the next coarser level sees it
    crease: f32,                     // gullies negative, crests positive
    water: f32,                      // depth of river water, negative on land
};

// Offset in metres from the patch centre to the sphere point at angular offset `d`.
fn sphere_offset(p: u32, d: vec2f) -> vec3f {
    return face_offset(patches[p].normal, patches[p].u, patches[p].v, patches[p].au, patches[p].av, d);
}

fn patch_up(p: u32) -> vec3f {
    return normalize(patches[p].normal + patches[p].u * tan(patches[p].au) + patches[p].v * tan(patches[p].av));
}

fn cubic_derivative(t: f32) -> vec4f {
    let s = 1.0 - t;
    return vec4f(-s * s, 3.0 * t * t - 4.0 * t, -3.0 * s * s + 4.0 * s, t * t) * 0.5;
}

struct Lookup { base: vec2<i32>, f: vec2f };

fn lookup(p: u32, d: vec2f) -> Lookup {
    let q = patches[p].fraction + d / QUARTER_PI * 0.5 * patches[p].size;
    let whole = floor(q);
    return Lookup(patches[p].texel + vec2<i32>(whole), q - whole);
}

// Baked height in x, derivative per texel in yz.
fn parent_height(face: u32, l: Lookup) -> vec3f {
    let wx = cubic(l.f.x); let wy = cubic(l.f.y);
    let dx = cubic_derivative(l.f.x); let dy = cubic_derivative(l.f.y);
    var r = vec3f(0.0);
    for (var j = 0; j < 4; j++) {
        var row = vec4f(0.0);
        for (var i = 0; i < 4; i++) {
            row[i] = textureLoad(land_height, l.base + vec2(i - 1, j - 1) + GUTTER, face, 0).x;
        }
        r += vec3f(dot(row, wx) * wy[j], dot(row, dx) * wy[j], dot(row, wx) * dy[j]);
    }
    return r;
}

struct Nature { climate: Climate, soil: Soil };
fn nature_at(face: u32, l: Lookup) -> Nature {
    let wx = cubic(l.f.x); let wy = cubic(l.f.y);
    var a = vec4f(0.0);
    var b = vec4f(0.0);
    for (var k = 0; k < 16; k++) {
        let c = l.base + vec2(k & 3, k >> 2u) - 1 + GUTTER;
        let w = wx[k & 3] * wy[k >> 2u];
        a += textureLoad(land_climate, c, face, 0) * w;
        b += textureLoad(land_ground, c, face, 0) * w;
    }
    return Nature(climate_of(a), soil_of(b));
}

// Thickness of the ice. The maps know it every 10 km; the edge of a glacier wanders by a few of those.
fn ice_at(face: u32, l: Lookup, stray: vec2f) -> f32 {
    let q = l.f + clamp(stray, vec2f(-1.0), vec2f(1.0));
    let whole = floor(q);
    let f = q - whole;
    let wx = cubic(f.x); let wy = cubic(f.y);
    var sum = 0.0;
    for (var k = 0; k < 16; k++) {
        let c = l.base + vec2<i32>(whole) + vec2(k & 3, k >> 2u) - 1 + GUTTER;
        let size = i32(textureDimensions(land_ground).x);
        sum += textureLoad(land_ground, clamp(c, vec2(0), vec2(size - 1)), face, 0).z * wx[k & 3] * wy[k >> 2u];
    }
    return sum;
}

fn octave(p: u32, o: u32, q: vec3f, scale: f32, seed: i32) -> vec4f {
    let s = scale / (COARSEST * exp2(-f32(o)));
    let f = patches[p].fractions[o].xyz + q * s;
    let whole = floor(f);
    let n = noised(patches[p].cells[o].xyz + vec3<i32>(whole) + seed, f - whole);
    return vec4f(n.x, n.yzw * s);
}

// Stripes running down the slope, blended between jittered cells.
// x: cosine of the phase, y: sine; both keep unit amplitude where cells agree.
fn gullies(cell: vec3<i32>, f: vec3f, across: vec3f) -> vec2f {
    var sum = vec3f(0.0);
    for (var k = -1; k <= 1; k++) {
        for (var j = -1; j <= 1; j++) {
            for (var i = -1; i <= 1; i++) {
                let o = vec3(i, j, k);
                let r = f - vec3f(o) - 0.5 - (hash3(cell + o) - 0.5) * 0.7;
                let w = max(0.0, 1.0 - dot(r, r) / 1.32);
                let phase = dot(r, across) * 6.2831853;
                sum += vec3f(cos(phase), sin(phase), 1.0) * w * w * w;
            }
        }
    }
    let v = sum.xy / max(sum.z, 1e-4);
    return v / max(length(v), 0.35);
}

const SHEET: f32 = 32768.0;          // spacing of massif sheets, metres
const LEAN: f32 = 4800.0;            // how fast a sheet yields to its neighbours

struct Relief { height: f32, coarse: f32, slope: vec3f, flow: f32 };

// Height in x, slope per metre in yz, drained cells (log2) in w. `cell` is in level 0 cells.
fn massif_at(whole: vec2f, part: vec2f, level: i32, kinds: vec4f) -> vec4f {
    let shrink = exp2(-f32(level));
    let n = i32(MASSIF) >> u32(level);
    let q = (whole + part + 0.5) * shrink - 0.5;
    var base = floor(q);
    var f = q - base;
    if (level == 0) { base = whole + floor(part); f = part - floor(part); }
    let b = vec2<i32>(base);
    let wx = cubic(f.x); let wy = cubic(f.y);
    let dx = cubic_derivative(f.x); let dy = cubic_derivative(f.y);
    var r = vec4f(0.0);
    for (var j = 0; j < 4; j++) {
        var row = vec4f(0.0);
        var flow = vec4f(0.0);
        for (var i = 0; i < 4; i++) {
            let c = b + vec2(i - 1, j - 1);
            var t = vec2f(0.0);
            for (var k = 0; k < 4; k++) {
                if (kinds[k] > 0.0) { t += textureLoad(massif, ((c % n) + n) % n, k, level).xy * kinds[k]; }
            }
            row[i] = t.x;
            flow[i] = t.y;
        }
        let x = dot(row, wx);
        r += vec4f(x * wy[j], dot(row, dx) * wy[j], x * dy[j], dot(flow, wx) * wy[j]);
    }
    let scale = shrink / MASSIF_CELL;
    return vec4f(r.x, r.yz * scale, r.w);
}

// Turned copies of the massif, each around a jittered centre. The lower one wins,
// so valleys stay open and the seams between copies become divides.
// How much of each kind of mountains there is, in the order of `KINDS` in `massif.rs`: young and icy, old and
// worn, dry tables, drenched ribs. All have the same trunk valleys, so their mean is a landscape too.
fn kinds_at(p: u32, q: vec3f, climate: Climate) -> vec4f {
    let luck = octave(p, 0u, q, 1.0, 7001).x;
    let bare = 1.0 - smoothstep(0.02, 0.25, climate.shaped);
    let dry = (1.0 - smoothstep(0.35, 0.60, climate.rain + luck * 0.25)) * smoothstep(0.0, 8.0, climate.warmth) * bare;
    let wet = smoothstep(1.1, 1.6, climate.rain + luck * 0.4) * smoothstep(12.0, 18.0, climate.warmth) * bare;
    let old = (1.0 - smoothstep(0.30, 0.55, climate.relief + luck * 0.15)) * bare * (1.0 - dry) * (1.0 - wet);
    let rest = max(1.0 - dry - wet - old, 0.0);
    let all = vec4f(rest, old, dry, wet);
    return all / (all.x + all.y + all.z + all.w);
}

fn relief_at(p: u32, q: vec3f, spacing: f32, kinds: vec4f) -> Relief {
    let home = patches[p].cells[0].xyz;
    let f = (patches[p].fractions[0].xyz + vec3f(home & vec3(1)) + q / COARSEST) * 0.5;
    let whole = floor(f);
    let cell = (home >> vec3(1u)) + vec3<i32>(whole);
    let part = f - whole;
    let mid = (patches[p].fractions[0].xyz + vec3f(home & vec3(1))) * 0.5 - whole;
    var cost: array<f32, 27>;
    var least = 1e9;
    for (var k = 0; k < 27; k++) {
        let o = vec3(k % 3, (k / 3) % 3, k / 9) - 1;
        let d = part - vec3f(o) - 0.5 - (hash3(cell + o + 901) - 0.5) * 0.8;
        let l = length(d);
        cost[k] = LEAN * l * l + 4000.0 * smoothstep(0.9, 1.1, l);
        least = min(least, cost[k]);
    }
    let level = clamp(i32(round(log2(spacing / 24.0))), 0, 9);
    let next = clamp(i32(round(log2(spacing / 24.0))) + 1, 0, 9);
    let up = patch_up(p);
    // Soft minimum; heights stay below 3 km, so the weights never underflow.
    var r = Relief(0.0, 0.0, vec3f(0.0), 0.0);
    var sum = vec2f(0.0);
    var low = 1800.0;
    for (var k = 0; k < 27; k++) {
        let extra = cost[k] - least;
        if (extra > low + 200.0) { continue; }
        let o = vec3(k % 3, (k / 3) % 3, k / 9) - 1;
        let h = hash3(cell + o + 901);
        let turn = hash3(cell + o + 733);
        // From the sheet's centre to the patch's centre, constant across the patch.
        let away = (mid - vec3f(o) - 0.5 - (h - 0.5) * 0.8) * SHEET;
        let pole = normalize(up * RADIUS - away);
        var side = select(vec3f(1, 0, 0), vec3f(0, 0, 1), abs(pole.x) > 0.7);
        side = normalize(cross(pole, side));
        let ahead = cross(pole, side);
        let angle = turn.x * 6.2831853;
        let a = side * cos(angle) + ahead * sin(angle);
        let b = (ahead * cos(angle) - side * sin(angle)) * select(-1.0, 1.0, turn.y > 0.5);
        let at = vec2f(dot(away, a), dot(away, b)) / MASSIF_CELL + floor(turn.yz * 997.0);
        let start = floor(at);
        let m = (at - start) + vec2f(dot(q, a), dot(q, b)) / MASSIF_CELL;
        let here = massif_at(start, m, level, kinds);
        var above = here.x;
        if (next != level) { above = massif_at(start, m, next, kinds).x; }
        let v = here.x + extra;
        low = min(low, v);
        let w = exp(-v / 40.0);
        let wa = exp(-(above + extra) / 40.0);
        r.height += v * w;
        r.coarse += (above + extra) * wa;
        r.slope += (a * here.y + b * here.z) * w;
        r.flow += here.w * w;
        sum += vec2f(w, wa);
    }
    return Relief(r.height / sum.x, r.coarse / sum.y, r.slope / sum.x, r.flow / sum.x);
}

// Mountains as high as a country of this kind has them, standing on the floors of its valleys.
fn ranges(p: u32, q: vec3f, spacing: f32, kinds: vec4f, rugged: f32, shaped: f32) -> Relief {
    var relief_m = relief_at(p, q, spacing, kinds);
    // Glaciers dig their valleys broad and leave the crests between them sharp.
    let dug = 380.0 * shaped;
    let m2 = relief_m.height * relief_m.height;
    let c2 = relief_m.coarse * relief_m.coarse;
    let d2 = dug * dug + 1e-3;
    relief_m.slope *= m2 * (m2 + 3.0 * d2) / ((m2 + d2) * (m2 + d2));
    relief_m.height *= m2 / (m2 + d2);
    relief_m.coarse *= c2 / (c2 + d2);
    // Ranges steepen toward their summits and flatten toward their valleys.
    let horn = vec2f(relief_m.height, relief_m.coarse) / 1500.0;
    relief_m.slope *= 0.78 + 0.56 * min(horn.x, 1.7);
    relief_m.height *= 0.78 + 0.28 * min(horn.x, 1.7);
    relief_m.coarse *= 0.78 + 0.28 * min(horn.y, 1.7);
    let scale = mix(0.035, 1.05, pow(rugged, 1.4)) * (1.0 + 2.4 * kinds.y);   // what is left of old ranges is low, yet it is hills
    return Relief(relief_m.height * scale, relief_m.coarse * scale, relief_m.slope * scale, relief_m.flow);
}

struct River {
    height: f32,                     // the land with every valley cut into it
    blend: f32,                      // 0 on a river, 1 outside its valley
    pull: vec3f,                     // slope of the valley sides
    clear: f32,                      // 0 on a valley floor, 1 where mountains stand free
    own: Bed,                        // the channels, as this level of tiles sees them
    above: Bed,                      // and the next coarser one
    bank: f32, width: f32, level: f32,   // of the nearest: metres to its bank, negative in the water
};

// The channels near a point, all of them together: whichever is nearest may change from one step to
// the next, so nothing may depend on that alone.
struct Bed {
    pull: f32,                       // how far the ground gives way to the bank, 0..1
    water: f32,                      // level of the water, or of the water nearby
    sum: f32,
    depth: f32,                      // of the water, negative on land
};

fn add_channel(bed: ptr<function, Bed>, bank_: f32, width: f32, level: f32, spacing: f32, room: f32) {
    // Rivers thinner than a sample are widened a little, then fade out.
    let shown = smoothstep(0.10, 0.28, width / spacing);
    if (shown <= 0.0) { return; }
    let half = max(width, 1.4 * spacing * shown) * 0.5;
    let bank = bank_ + width * 0.5 - half;
    let reach = min(half * 2.0 + 40.0, room);
    if (bank > reach) { return; }
    let pull = 1.0 - smoothstep(0.0, reach, bank);
    // The closer channel decides, but the other has its say until it is out of reach.
    let inside = clamp(-bank / half, 0.0, 1.0);
    let w = shown * pull / ((1.001 - pull) * (1.001 - pull)) * (1.0 + 60.0 * inside);
    (*bed).water += (level + min(max(bank, 0.0) * 0.10, 2.5)) * w;
    (*bed).sum += w;
    (*bed).pull = max((*bed).pull, pull * shown);
    // Bars of sand and gravel, but only where a sample is small enough to show them.
    let bar = min(2.0 + width * 0.12, 14.0);
    var depth = -clamp(max(bank / bar, (spacing - 2.0) / 12.0), 0.001, 1.0);
    if (bank <= 0.0) { depth = min(0.6 + half * 0.05, 14.0) * (1.0 - (1.0 - inside) * (1.0 - inside)) * shown; }
    (*bed).depth = max((*bed).depth, depth);
}

fn river_at(p: u32, q: vec3f, up: vec3f, l: Lookup, land: f32, rugged: f32, shaped: f32, dry: f32) -> River {
    let none = Bed(0.0, 0.0, 0.0, -1.0);
    var r = River(land, 1.0, vec3f(0.0), 1.0, none, none, 1e9, 0.0, 0.0);
    var own = none;
    var above = none;
    let spacing = patches[p].spacing;
    let size = i32(patches[p].size);
    let cell = clamp(l.base + vec2<i32>(l.f + 0.5), vec2(0), vec2(size - 1));
    let bin = u32((i32(patches[p].face) * size + cell.y) * size + cell.x);
    let begin = river_bins[bin];
    let end = river_bins[bin + 1u];
    if (begin == end) { return r; }
    // Meanders: displace the lookup by the gradient of noise. Broad bends are shared by all
    // rivers; each river adds loops about a dozen times its own width.
    var at = q;
    var loops: array<vec3f, 7>;
    var knolls: array<f32, 7>;
    for (var o = 1u; o < 8u; o++) {
        let wave = COARSEST * exp2(-f32(o));
        let n = octave(p, o, q, 1.0, 501);
        let g = n.yzw;
        knolls[o - 1u] = n.x;
        // Along the ground only.
        loops[o - 1u] = (g - up * dot(g, up)) * wave * wave;
        if (o < 4u) { at += loops[o - 1u] * 0.036; }
    }
    // Small bays and spits, which no smooth line has.
    var nibble = 0.0;
    if (spacing < 8.0) { nibble = octave(p, 8u, q, 1.0, 521).x * 7.0 + octave(p, 10u, q, 1.0, 523).x * 2.6 + octave(p, 12u, q, 1.0, 527).x * 0.8; }
    // Each river sets a ceiling over the land that climbs away from it as a valley side does, and a floor
    // below it that falls away as a gentle skirt. The land is held between them. The least and the greatest of
    // any number of slopes are never steeper than those slopes, so no wall can come of it. A mean of the
    // levels of the rivers nearby, weighted by closeness, is continuous too, but as steep as it likes.
    var ceiling = 1e5;
    var ground = -1e5;
    var climb = 1e5;                 // above the nearest water, along the side of its valley
    var lean = vec3f(0.0);
    var sum = 0.0;
    let side = mix(mix(0.26, 0.62, rugged), 0.80, shaped * rugged);
    let toe = mix(mix(420.0, 110.0, rugged), 500.0, shaped * rugged);
    let flat_ = mix(mix(130.0, 12.0, rugged), 260.0, shaped * rugged);
    for (var i = begin; i < end; i++) {
        let reach = reaches[river_lists[i]];
        let a = (reach.a - patches[p].center.xyz) - patches[p].center_low.xyz;
        let run = reach.b - reach.a;
        let t = clamp(dot(at - a, run) / max(dot(run, run), 1.0), 0.0, 1.0);
        let width = mix(reach.width.x, reach.width.y, t);
        // Most of the list is too far off to matter, whichever way the loops and bays below shift it.
        let room = max(reach.valley + 200.0 - width * 0.92, 150.0);
        if (length(at - a - run * t) > room + width * mix(8.0, 2.0, reach.lives) + 20.0) { continue; }
        let scale = clamp(log2(COARSEST / (width * 13.0)), 2.0, 7.0);
        let low = min(u32(scale), 6u);
        // Steep country holds its rivers straight.
        // The large bends of wide rivers are already in their course; more would tear off pools.
        let swing = mix(0.20, 0.05, rugged) * (1.0 - smoothstep(90.0, 260.0, width)) * (1.0 - reach.lives);
        let bent = at - a + mix(loops[low - 1u], loops[low], scale - f32(low)) * swing;
        let away = bent - run * clamp(dot(bent, run) / max(dot(run, run), 1.0), 0.0, 1.0);
        let distance = length(away);
        let level = mix(reach.level_a, reach.level_b, t);
        // Wide water has bays and points of its own size and smaller ones.
        let bay = clamp(log2(COARSEST / (width * 1.6 + 1.0)), 2.0, 6.0);
        let size_ = u32(bay);
        let shore = mix(knolls[size_ - 1u] + 0.5 * knolls[size_], knolls[size_] + 0.5 * knolls[min(size_ + 1u, 6u)], bay - f32(size_));
        let bank = distance - width * (0.5 + 0.42 * shore * smoothstep(90.0, 400.0, width)) + nibble * smoothstep(5.0, 60.0, width) * smoothstep(8.0, 3.0, spacing);
        if (bank < r.bank) { r.bank = bank; r.width = width; r.level = level; }
        add_channel(&own, bank, width, level, spacing, room);
        add_channel(&above, bank, width, level, 2.0 * spacing, room);
        // Where the list of rivers ends its say must have ended too.
        let out = max(bank, 0.0);
        let end = 3000.0 * smoothstep(0.65, 1.0, out / room);
        let x = max(out - flat_ - width * 0.5, 0.0);
        let arm = sqrt(x * x + toe * toe);
        let rise = out * 0.012 + side * (arm - toe) + end;
        ceiling = min(ceiling, level + rise);
        climb = min(climb, rise);
        ground = max(ground, level - out * 0.03 - x * 0.03 - end);
        let w = exp(clamp((land - level - rise) / 25.0, -30.0, 8.0));
        lean += away / max(distance, 1.0) * (side * x / arm * w);
        sum += w;
        let wide = mix(700.0, 350.0, rugged) + 1.5 * clamp(land - level, 0.0, 500.0);
        r.blend = min(r.blend, smoothstep(0.0, 1.0, max(out - flat_ * 0.5, 0.0) / wide));
        let floor_width = min(150.0 + width * 1.5, room * 0.3);
        r.clear = min(r.clear, smoothstep(floor_width, min(floor_width + 1500.0 + width * 2.0, room), bank));
    }
    // Out at sea nothing rises: the land ends before that, by itself.
    let held = mix(land, max(land, ground), dry);
    // Rounded where the side of the valley meets the land above, but never below the water.
    let round_ = clamp(climb * 0.7, 0.5, 70.0);
    let near = max(round_ - abs(held - ceiling), 0.0);
    r.height = min(held, ceiling) - near * near / (4.0 * round_);
    r.pull = lean / (1.0 + sum);
    own.water = min(own.water / max(own.sum, 1e-9), r.height);
    above.water = min(above.water / max(above.sum, 1e-9), r.height);
    r.own = own;
    r.above = above;
    return r;
}

// Height with its channels cut. x: solid or water surface, y: water depth.
fn channel(h: f32, bed: Bed) -> vec2f {
    return vec2f(mix(h, bed.water, bed.pull), bed.depth);
}

// One size of dunes: trains of waves the wind has raised, whose crests wander, rise and die out.
// `along` counts crests in cells of octave `o` and is whole, so it needs no care for precision.
struct Dune { height: f32, tall: f32, lee: f32, wave: f32 };

const REPOSE: f32 = 0.63;            // slope at which sand slides

fn dune(p: u32, o: u32, q: vec3f, up: vec3f, along: vec3f, steepest: f32, vigour: f32, seed: i32) -> Dune {
    let cell = COARSEST * exp2(-f32(o));
    let g = along / cell;
    // Bends of four, two and one wavelengths, each as strong as it may be without folding a crest over.
    let bend = octave(p, o - 1u, q, 1.0, seed) * 1.05 + octave(p, o, q, 1.0, seed + 5) * 0.62 + octave(p, o + 1u, q, 1.0, seed + 9) * 0.17;
    // The wind drives them on; how far, in waves, comes with the patch.
    let phase = dot(patches[p].fractions[o].xyz + q / cell, along) + bend.x - patches[p].fractions[o].w;
    // Where crests crowd together dunes are lower, or their lee sides would be walls.
    let close = g + bend.yzw;
    let wave = 1.0 / max(length(close - up * dot(close, up)), 0.8 * length(g));
    let t = fract(phase);
    if (vigour < 0.004) { return Dune(0.0, 0.0, 0.0, wave); }
    // Weak dunes are lower. Their brink hardly moves, or crests would turn sharp corners where they die out.
    // They die out too where a crest would fold back on itself.
    let lee = steepest * mix(0.7, 1.0, vigour);
    let high = smoothstep(0.0, 0.45, vigour) * smoothstep(0.25, 0.75, length(close - up * dot(close, up)) / length(g));
    let brink = 1.0 - lee;
    let r = (t - brink) / lee;
    let s = t / brink;
    // Hollow at its foot, full below the brink, and still climbing when it breaks off.
    let rise = select(mix(s * s * (3.0 - 2.0 * s), s, 0.30), 1.0 + (s - 1.0) * 0.3, s > 1.0);
    let fall = select(1.0 - r, pow(max(1.0 - r, 0.0), 1.12), r > 0.0);
    // The brink is as sharp as the samples can show; sharper, it would be a row of teeth.
    let blunt = min(1.6 * patches[p].spacing / (lee * wave), 0.7);
    let near = max(blunt - abs(rise - fall), 0.0) / blunt;
    let shape = max(min(rise, fall) - near * near * blunt * 0.25, 0.0);
    let sliding = smoothstep(-1.2, 0.0, r) * (1.0 - smoothstep(0.35, 1.0, r)) * high;     // nothing left at the foot, where the next wave begins
    return Dune(shape * high * lee * wave * REPOSE, shape * high, sliding, wave);
}

// The slope to the next lower power of two, so that crevasses keep their distance while it changes.
fn grade_step(grade: f32) -> f32 { return exp2(floor(log2(grade))); }

fn shown(wave: f32, spacing: f32) -> f32 { return smoothstep(4.0, 9.0, wave / spacing); }

// Hard and soft beds of one thickness: how far each stands out, -0.5..0.5, with short steps between.
fn beds(p: u32, o: u32, q: vec3f, lifted: f32) -> f32 {
    let cell = COARSEST * exp2(-f32(o));
    let b = dot(patches[p].fractions[o].xyz + q / cell, BEDDING) + lifted * BEDDINGS / cell;
    let whole = floor(b);
    let id = dot(patches[p].cells[o].xyz, vec3<i32>(BEDDING)) + i32(whole);
    let f = smoothstep(0.28, 0.72, b - whole);
    return mix(hash3(vec3(id, 7, 91)).x, hash3(vec3(id + 1, 7, 91)).x, f) - 0.5;
}

// Rock broken along its joints: every block has a face of its own, tilted at random.
fn blocks(p: u32, o: u32, q: vec3f) -> f32 {
    let size = COARSEST * exp2(-f32(o));
    let f = patches[p].fractions[o].xyz + q / size;
    let whole = floor(f);
    let cell = patches[p].cells[o].xyz + vec3<i32>(whole);
    let part = f - whole;
    // A mean in which the nearest counts nearly alone: which is second or third may change suddenly.
    let firm = 4.0 / clamp(3.0 * patches[p].spacing / size, 0.16, 0.9);
    var sum = vec2f(0.0);
    for (var k = 0; k < 27; k++) {
        let c = vec3(k % 3, (k / 3) % 3, k / 9) - 1;
        let h = hash3(cell + c + 5003);
        let r = part - vec3f(c) - 0.1 - h * 0.8;
        let w = exp(-firm * length(r));
        let tilt = fract(h.yzx * 17.13) * 2.0 - 1.0;
        sum += vec2f(dot(r, tilt) * 1.1 + (fract(h.z * 31.7) - 0.5) * 0.7, 1.0) * w;
    }
    return sum.x / sum.y;
}

// Soil and rock roughness, for this level of tiles and for the next coarser one. `where_` says how dry, far from
// rivers, iced and sandy the place is; blocks and beds begin with those of octave `first`.
fn grain(p: u32, q: vec3f, up: vec3f, h: f32, steep: f32, where_: vec4f, first: u32) -> vec2f {
    let spacing = patches[p].spacing;
    let dry = where_.x; let calm = where_.y; let iced = where_.z; let sand = where_.w;
    var fine = 0.0;
    var coarse = 0.0;
    let rocky = smoothstep(0.45, 0.85, steep);
    // Where the slope is too steep for soil the rock itself shows: beds, and blocks between joints.
    let bold = smoothstep(0.55, 0.95, steep) * (1.0 - iced) * (1.0 - sand) * dry * calm;
    if (bold > 0.0) {
        let lifted = h * dot(up, BEDDING) / BEDDINGS + folded(patches[p].fractions[0].xyz + vec3f(patches[p].cells[0].xyz & vec3(1023)) + q / COARSEST);
        for (var o = first; o < 13u; o += 2u) {
            let cell = COARSEST * exp2(-f32(o));
            let thick_ = cell / BEDDINGS;
            if (thick_ < 3.0 * spacing) { break; }
            let v = beds(p, o, q, lifted) * thick_ * 0.62 * bold;
            fine += v * smoothstep(3.0, 8.0, thick_ / spacing);
            coarse += v * smoothstep(3.0, 8.0, thick_ / (2.0 * spacing));
        }
        // The largest blocks are the buttresses of a mountain, with couloirs between them.
        for (var o = first; o < 15u; o += 2u) {
            let cell = COARSEST * exp2(-f32(o));
            if (cell < 3.0 * spacing) { break; }
            let v = blocks(p, o, q) * cell * 0.20 * bold;
            fine += v * smoothstep(3.0, 7.0, cell / spacing);
            coarse += v * smoothstep(3.0, 7.0, cell / (2.0 * spacing));
        }
    }
    var rough = mix(0.012, 0.060, rocky) * mix(0.3, 1.0, dry)
        * mix(0.25, 1.0, calm) * mix(1.0, 0.35, iced) * mix(1.0, 0.04, sand);
    for (var o = max(first, 7u); o < OCTAVES; o++) {
        let wave = COARSEST * exp2(-f32(o));
        if (wave < 3.0 * spacing) { break; }
        let n = octave(p, o, q, 1.0, 1234).x;
        // Ledges and ribs where rock is bare.
        let v = mix(n, 0.5 - abs(n) * 2.0, rocky * 0.8);
        fine += v * rough * wave * smoothstep(3.0, 6.0, wave / spacing);
        coarse += v * rough * wave * smoothstep(3.0, 6.0, wave / (2.0 * spacing));
    }
    return vec2f(fine, coarse);
}

// Ice that fills valleys: how much it covers, its surface, what that changes as the next coarser level sees it,
// the rubble on it, and its ridges and cracks for both levels.
struct Ice { share: f32, top: f32, coarse: f32, streak: f32, hummock: vec2f };
fn icing(p: u32, q: vec3f, up: vec3f, h: f32, coarse: f32, floor_m: f32, thick: f32, rugged: f32, slope: vec3f, fall_line: vec3f) -> Ice {
    let spacing = patches[p].spacing;
    let ice_top = floor_m + thick;
    let bury = 6.0 + thick * 0.06;
    let iced = smoothstep(-bury, bury, ice_top - h) * smoothstep(8.0, 30.0, thick);
    let sunk = (ice_top - h) * (smoothstep(-bury, bury, ice_top - (h + coarse)) * smoothstep(8.0, 30.0, thick) - iced) * step(1e-3, iced);
    // Lines of equal depth run along a glacier, as the ice does, so rubble lies in bands along them: heaped
    // at the rim, and as a few dark ridges further in where two streams have met.
    var streak = 0.0;
    var hummock = vec2f(0.0);
    if (iced > 0.0 && rugged > 0.1) {
        let under = max(ice_top - h, 0.0);
        let drift = octave(p, 2u, q, 1.0, 6001);
        let wavy = octave(p, 4u, q, 1.0, 6007);
        let ripple = octave(p, 7u, q, 1.0, 6011).x;
        // How far in one is, 0 at the rim to 1 over the deepest ice, with bends of its own.
        let inward = under / (under + 320.0) + drift.x * 0.30 + wavy.x * 0.03;
        let across = drift.yzw * 0.30 + wavy.yzw * 0.03 - slope * (320.0 / ((under + 320.0) * (under + 320.0)));
        let quick = 9.0 * max(length(across - up * dot(across, up)), 2e-5);
        let lines = inward * 9.0;
        let id = floor(lines);
        let part = lines - id;
        let luck = hash3(vec3(i32(id), 17, 3)).x;
        // Metres to the middle of the band, so that all are some fifty wide.
        let aside = abs(part - 0.5) / quick;
        let ridge = (1.0 - smoothstep(6.0, 34.0 + ripple * 45.0, aside)) * step(0.35, luck) * smoothstep(-0.65, -0.20, wavy.x + ripple * 0.5);
        let rim = (1.0 - smoothstep(8.0, 50.0, under + ripple * 45.0)) * smoothstep(-0.75, -0.30, wavy.x + ripple * 0.4);
        let valley = smoothstep(0.1, 0.35, rugged) * (1.0 - smoothstep(900.0, 1500.0, thick));
        streak = clamp(max(ridge * (0.8 + ripple), rim * 0.9), 0.0, 1.0) * valley;
        // Rubble keeps the sun off, so it stands on ridges; between them the ice is furrowed along its way.
        let fine_lines = sin(inward * 260.0 + ripple * 3.0);
        hummock = vec2f(streak * 9.0 * smoothstep(3.0, 7.0, 60.0 / spacing) + fine_lines * 0.7 * valley * smoothstep(3.0, 7.0, 14.0 / spacing),
            streak * 9.0 * smoothstep(3.0, 7.0, 30.0 / spacing) + fine_lines * 0.7 * valley * smoothstep(3.0, 7.0, 7.0 / spacing));
        // Where it is stretched, over a steeper bed, the ice cracks across its way: along lines of equal height.
        let torn = smoothstep(-0.05, 0.20, octave(p, 4u, q, 1.0, 6021).x) * valley * (1.0 - rim) * smoothstep(0.25, 0.5, inward);
        if (torn > 0.0 && spacing < 4.0) {
            let grade = max(length(fall_line), 0.012);
            let bent = octave(p, 7u, q, 1.0, 6029);
            // One every 22 metres or so, each open for part of its way.
            let lines = ice_top / (grade_step(grade) * 22.0) + bent.x * 0.55;
            let id = floor(lines);
            let aside = abs(lines - id - 0.5) * grade_step(grade) * 22.0 / grade;
            let part = octave(p, 6u, q, 1.0, 6031 + (i32(id) & 7)).x;
            let wide = 2.6 * smoothstep(0.0, 0.25, part);
            let crack = (1.0 - smoothstep(wide * 0.5, wide + spacing, aside)) * step(0.02, wide);
            hummock -= vec2f(1.0, smoothstep(4.0, 2.0, spacing * 2.0)) * crack * torn * 7.0 * smoothstep(4.0, 2.0, spacing);
        }
    }
    return Ice(iced, ice_top, sunk, streak, hummock);
}

// Dunes where `share_` of the ground may be sand: what is, their height for both levels, and how high on one it is.
struct Sand { share: f32, heap: f32, waves: vec2f };
fn sanding(p: u32, q: vec3f, up: vec3f, share_: f32) -> Sand {
    let spacing = patches[p].spacing;
    var sand = share_;
    var heap = 0.0;
    var waves = vec2f(0.0);
    if (sand > 0.0) {
        let where_ = octave(p, 0u, q, 1.0, 4001).x + octave(p, 1u, q, 1.0, 4003).x * 0.5;
        sand *= smoothstep(-0.28, 0.02, where_);
        let deep = smoothstep(-0.20, 0.25, where_);
        let n2 = octave(p, 2u, q, 1.0, 4007).x;
        let n4 = octave(p, 4u, q, 1.0, 4013).x;
        let great = dune(p, 3u, q, up, vec3f(0.0, 0.0, 2.0), 0.19, deep * mix(0.30, 1.0, smoothstep(-0.30, 0.30, n2)), 4101);
        let open_ = 1.0 - great.lee;
        let middle = dune(p, 5u, q, up, vec3f(1.0, 0.0, 2.0), 0.27, open_ * smoothstep(-0.30, 0.30, n4 + 0.10) * mix(1.0, 0.65, great.tall), 4201);
        let n6 = octave(p, 6u, q, 1.0, 4019).x;
        let little = dune(p, 7u, q, up, vec3f(0.0, 1.0, 2.0), 0.13, open_ * (1.0 - middle.lee) * smoothstep(-0.05, 0.45, n6), 4301);
        let all = great.height + middle.height + little.height;
        waves = vec2f(great.height * shown(great.wave, spacing) + middle.height * shown(middle.wave, spacing) + little.height * shown(little.wave, spacing),
            great.height * shown(great.wave, 2.0 * spacing) + middle.height * shown(middle.wave, 2.0 * spacing) + little.height * shown(little.wave, 2.0 * spacing)) * sand;
        // Means of what is too small to show, so that far tiles stand as high as near ones.
        waves += (all * sand - waves) * 0.45;
        heap = clamp(great.tall * 0.55 + middle.tall * 0.45, 0.0, 1.0);
    }
    return Sand(sand, heap, waves);
}

// Weights of the four cells around a point that keep what the cells say, and with it a crest.
fn sharp(t: f32) -> vec4f {
    let t2 = t * t; let t3 = t2 * t;
    return vec4f(-t + 2.0 * t2 - t3, 2.0 - 5.0 * t2 + 3.0 * t3, t + 4.0 * t2 - 3.0 * t3, t3 - t2) * 0.5;
}
fn sharp_derivative(t: f32) -> vec4f {
    let t2 = t * t;
    return vec4f(-1.0 + 4.0 * t - 3.0 * t2, -10.0 * t + 9.0 * t2, 1.0 + 8.0 * t - 9.0 * t2, 3.0 * t2 - 2.0 * t) * 0.5;
}

// Worn ground: height, slope per metre along the face, how far it lies above its surroundings in cells, and
// log2 of the square metres drained.
struct Worn { height: f32, slope: vec2f, bulge: f32, drained: f32 };
fn worn_at(seat: vec4f, d: vec2f) -> Worn {
    var at = seat.xy + d * seat.w;
    // Samples that are meant to fall on a cell do.
    let near = round(at);
    at = select(at, near, abs(at - near) < vec2f(3e-3));
    let base = floor(at);
    let f = at - base;
    let wx = sharp(f.x); let wy = sharp(f.y);
    let dx = sharp_derivative(f.x); let dy = sharp_derivative(f.y);
    let bx = cubic(f.x); let by = cubic(f.y);
    var r = vec3f(0.0);
    var mean = 0.0;
    var drained = 0.0;
    for (var j = 0; j < 4; j++) {
        var row = vec4f(0.0);
        for (var i = 0; i < 4; i++) {
            let c = clamp(vec2<i32>(base) + vec2(i - 1, j - 1), vec2(0), vec2(WORN_KEPT - 1));
            let v = textureLoad(worn_cells, c, i32(seat.z), 0);
            row[i] = bitcast<f32>(v.x);
            drained += unpack2x16float(v.y).x * bx[i] * by[j];
        }
        r += vec3f(dot(row, wx) * wy[j], dot(row, dx) * wy[j], dot(row, wx) * dy[j]);
        mean += dot(row, bx) * by[j];
    }
    let cell = RADIUS / seat.w;
    return Worn(r.x, r.yz / cell, (r.x - mean) / cell, drained);
}

// Land the water has made. `base` is that of the maps, `far` what the next coarser level of tiles shows where
// that has no worn ground.
fn hewn(p: u32, d: vec2f, q: vec3f, up: vec3f, l: Lookup, base: vec3f, nature: Nature, far: f32) -> Surface {
    let spacing = patches[p].spacing;
    let climate = nature.climate;
    let rugged = clamp(climate.relief * 1.25 - 0.05, 0.0, 1.0);
    let dry = smoothstep(-80.0, 160.0, base.x);
    let texel_m = RADIUS * 2.0 * QUARTER_PI / patches[p].size;
    let tu = normalize(patches[p].u - up * dot(patches[p].u, up));
    let tv = normalize(patches[p].v - up * dot(patches[p].v, up));
    let here = worn_at(patches[p].worn, d);
    let given = patches[p].worn_above.z >= 0.0;
    var over = here;
    if (given) { over = worn_at(patches[p].worn_above, d); }
    var h = here.height;
    var coarse = select(0.0, over.height - h, given);
    var fine = 0.0;
    let slope = tu * here.slope.x + tv * here.slope.y;
    var river = river_at(p, q, up, l, h, rugged, clamp(climate.shaped, 0.0, 1.0), smoothstep(-60.0, -5.0, base.x));
    let ashore = smoothstep(-60.0, -5.0, base.x);
    river.own.pull *= ashore;
    river.above.pull *= ashore;
    // Where the land wore down below the river, the river went with it: see `wear.wgsl`.
    river.own.water = min(river.own.water, max(h + 2.0, 0.0));
    river.above.water = min(river.above.water, max(h + coarse + 2.0, 0.0));
    let calm = smoothstep(2.0, 40.0, river.bank);

    var stray = vec3f(0.0);
    for (var o = 0u; o < 5u; o++) { stray += octave(p, o, q, 1.0, 3301).yzw * (COARSEST * COARSEST * exp2(-f32(o) * 1.8)); }
    stray *= 0.16 / texel_m;
    let thick = ice_at(patches[p].face, l, vec2f(dot(stray, tu), dot(stray, tv))) * smoothstep(0.0, 400.0, river.bank);
    let fall_line = (tu * base.y + tv * base.z) / texel_m;
    let ice = icing(p, q, up, h, coarse, base.x, thick, rugged, slope, fall_line);
    let iced = ice.share;
    coarse = (coarse + ice.coarse) ;
    h = mix(h, ice.top, iced);

    let sands = sanding(p, q, up, (1.0 - smoothstep(0.12, 0.34, climate.rain)) * smoothstep(7.0, 13.0, climate.warmth)
        * (1.0 - smoothstep(0.06, 0.18, climate.relief)) * smoothstep(8.0, 30.0, base.x) * smoothstep(20.0, 500.0, river.bank) * (1.0 - iced));
    let sand = sands.share;

    // Finer than the cells the ground goes on as rock and soil do anywhere.
    let rough = grain(p, q, up, h, length(slope), vec4f(dry, calm, iced, sand), 9u);
    fine += rough.x + sands.waves.x + ice.hummock.x * iced;
    coarse += rough.y + sands.waves.y + ice.hummock.y * iced;
    // Hollows and the beds of brooks are damp, crests are bare.
    var crease = clamp(over.bulge * 6.0 - 0.8 * smoothstep(13.0, 18.0, here.drained), -1.0, 1.0) * dry;
    crease = mix(crease, -2.0 - sands.heap, smoothstep(0.35, 0.65, sand));
    crease = mix(crease, 3.0 + ice.streak, iced);
    let own = channel(h + fine, river.own);
    let above = channel(h + coarse, river.above);
    return Surface(own.x, select(far, above.x, given), crease, own.y);
}

fn vast(p: u32, d: vec2f, q: vec3f, up: vec3f) -> Surface {
    let l = lookup(p, d);
    let face = patches[p].face;
    let base = parent_height(face, l);
    let nature = nature_at(face, l);
    let climate = nature.climate;
    let soil = nature.soil;
    let relief = climate.relief;

    // Baked slope as a tangent vector. Texels are locally square to a few percent.
    let texel_m = RADIUS * 2.0 * QUARTER_PI / patches[p].size;
    let tu = normalize(patches[p].u - up * dot(patches[p].u, up));
    let tv = normalize(patches[p].v - up * dot(patches[p].v, up));
    var slope = (tu * base.y + tv * base.z) / texel_m;

    let spacing = patches[p].spacing;
    var h = base.x;
    // Detail each level resolves, relative to the full height.
    var fine = 0.0;
    var coarse = 0.0;

    // Hills and ranges. Amplitude follows baked relief and fades across the shoreline.
    let dry = smoothstep(-80.0, 160.0, base.x);
    var thick = 0.0;
    if (base.x > -500.0) {
        var stray = vec3f(0.0);
        for (var o = 0u; o < 5u; o++) { stray += octave(p, o, q, 1.0, 3301).yzw * (COARSEST * COARSEST * exp2(-f32(o) * 1.8)); }
        stray *= 0.16 / texel_m;
        thick = ice_at(face, l, vec2f(dot(stray, tu), dot(stray, tv))) * smoothstep(-500.0, -300.0, base.x);
    }
    let icy = smoothstep(150.0, 900.0, thick);
    let shaped = clamp(climate.shaped, 0.0, 1.0);
    let rugged = clamp(relief * 1.25 - 0.05, 0.0, 1.0);
    // Broad swells keep the plains from being flat.
    for (var o = 0u; o < 3u; o++) {
        let n = octave(p, o, q, 1.0, 0);
        let a = mix(45.0, 130.0, rugged) * mix(0.10, 1.0, dry) * mix(1.0, 0.45, icy) * exp2(-f32(o));
        h += n.x * a;
        slope += (n.yzw - up * dot(n.yzw, up)) * a;
        let wave = COARSEST * exp2(-f32(o));
        fine -= n.x * a * (1.0 - smoothstep(3.0, 6.0, wave / spacing));
        coarse -= n.x * a * (1.0 - smoothstep(3.0, 6.0, wave / (2.0 * spacing)));
    }

    // Low country is not one thing: here it rolls, with rounded hills between narrow hollows, there
    // it lies flat. The rivers then cut their valleys through whichever it is.
    let low = (1.0 - rugged) * (1.0 - icy) * smoothstep(10.0, 120.0, base.x);
    var hollow = 0.0;
    var crown = 0.0;
    if (low > 0.0) {
        let rolling = low * mix(0.10, 1.0, smoothstep(-0.30, 0.30, octave(p, 0u, q, 1.0, 2203).x));
        // Downs: knoll upon knoll a few hundred metres across. Their country is patchier than that of the great hills.
        let downs = low * smoothstep(-0.25, 0.12, octave(p, 0u, q, 1.6, 2211).x);
        // Height of the hills of each size, 8 km to 1 km across.
        var tall = array(480.0, 280.0, 170.0, 70.0, 30.0, 11.0);
        var knoll = array(0.0, 0.0, 120.0, 170.0, 60.0, 8.0);
        for (var o = 1u; o < 7u; o++) {
            let wave = COARSEST * exp2(-f32(o));
            let n = octave(p, o, q, 1.0, 2207);
            // Folded noise: round above, creased where it crosses zero, as running water leaves land.
            let soft = sqrt(n.x * n.x + 0.006);
            let shape = soft - 0.22;
            // Hollows dig shallower near the sea, or they would drown the coastal land. The change is gradual:
            // where the slope jumps, though the height does not, the gullies that follow it are torn.
            let a = max(rolling * tall[o - 1u], downs * knoll[o - 1u]) * mix(smoothstep(60.0, 350.0, base.x), 1.0, smoothstep(-0.10, 0.10, shape));
            h += shape * a;
            slope += (n.yzw - up * dot(n.yzw, up)) * (n.x / soft) * a;
            fine -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / spacing));
            coarse -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / (2.0 * spacing)));
            if (o == 2u || o == 3u) { hollow = max(hollow, (1.0 - smoothstep(0.08, 0.22, soft)) * rolling); }
            if (o == 4u) {
                hollow = max(hollow, (1.0 - smoothstep(0.08, 0.20, soft)) * downs);
                crown = smoothstep(0.14, 0.30, soft) * downs;
            }
        }
    }

    let none = Bed(0.0, 0.0, 0.0, -1.0);
    var river = River(h, 1.0, vec3f(0.0), 1.0, none, none, 1e9, 0.0, 0.0);
    let ashore = smoothstep(-60.0, -5.0, base.x);
    if (ashore > 0.0) {
        river = river_at(p, q, up, l, h, rugged, shaped, ashore);
        // Rivers let go of the ground where the sea takes over.
        river.height = mix(h, river.height, ashore);
        river.blend = mix(1.0, river.blend, ashore);
        river.pull *= ashore;
        river.clear = mix(1.0, river.clear, ashore);
        river.own.pull *= ashore;
        river.above.pull *= ashore;
        h = river.height;
        slope = slope * river.blend + river.pull - up * dot(river.pull, up);
        fine *= river.blend;
        coarse *= river.blend;
    }
    let calm = smoothstep(0.0, 0.25, river.blend);

    // Mountains stand on that base, so their valleys never sink below the rivers.
    let floor_m = h;
    let fall_line = slope;
    let kinds = kinds_at(p, q, climate);
    let relief_m = ranges(p, q, spacing, kinds, rugged, shaped);
    let scale = mix(0.02, 1.0, dry) * river.clear;
    h += relief_m.height * scale;
    slope += (relief_m.slope - up * dot(relief_m.slope, up)) * scale;
    coarse += (relief_m.coarse - relief_m.height) * scale;
    let flow = relief_m.flow;

    // Ice fills the valleys from their floors up; what stands higher stays rock. Where a river runs
    // in the open the ice has ended.
    thick *= river.clear;
    let ice = icing(p, q, up, h, coarse, floor_m, thick, rugged, slope, fall_line);
    let iced = ice.share;
    coarse += ice.coarse;
    h = mix(h, ice.top, iced);
    slope *= 1.0 - iced * 0.9;
    fine *= 1.0 - iced;

    // Seas of sand gather on level ground in the driest, warm country, with bare plains between them.
    let sands = sanding(p, q, up, (1.0 - smoothstep(0.12, 0.34, climate.rain)) * smoothstep(7.0, 13.0, climate.warmth)
        * (1.0 - smoothstep(0.10, 0.28, rugged)) * smoothstep(8.0, 30.0, base.x) * river.blend * (1.0 - iced));
    let sand = sands.share;

    // Erosion: each octave cuts gullies down the slope left by the previous ones.
    var crease = -smoothstep(5.0, 9.0, flow) * smoothstep(0.03, 0.3, scale * mix(0.035, 1.05, pow(rugged, 1.4)) * (1.0 + 2.4 * kinds.y)) * (1.0 - smoothstep(9.0, 13.0, flow) * 0.6);
    // Draws between low hills hold water a little longer, and trees find it.
    crease -= 0.7 * hollow * calm;
    // The tops of downs are dry and open.
    crease += 0.9 * crown * calm;
    var strength = 0.11 * mix(0.6, 1.0, soil.hardness) * mix(0.1, 1.0, dry) * calm * (1.0 - iced) * (1.0 - sand);
    for (var o = 6u; o < 11u; o++) {
        let wave = COARSEST * exp2(-f32(o));
        if (wave < 3.0 * spacing) { break; }
        let steep = length(slope);
        let across = cross(up, slope) / max(steep, 1e-5);
        let f = patches[p].fractions[o].xyz + q / wave;
        let whole = floor(f);
        let g = gullies(patches[p].cells[o].xyz + vec3<i32>(whole) + 77, f - whole, across);
        let fade = smoothstep(0.02, 0.5, steep) * (1.0 - 0.85 * smoothstep(0.6, 1.4, steep));
        // Broad gullies, sharp crests.
        let shape = 1.0 - 2.0 * sqrt(max(0.0, 0.5 - 0.5 * g.x + 0.004));
        let a = strength * wave * fade * 0.5;
        h += shape * a;
        slope += across * (-g.y * a * 6.2831853 / wave * 0.8);
        fine -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / spacing));
        coarse -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / (2.0 * spacing)));
        crease = mix(crease, shape, 0.45 * fade);
        strength *= 0.90;
    }

    let rubble = grain(p, q, up, h, length(slope), vec4f(dry, calm, iced, sand), 6u);
    fine += rubble.x;
    coarse += rubble.y;
    fine += sands.waves.x + ice.hummock.x * iced;
    coarse += sands.waves.y + ice.hummock.y * iced;
    // Below any gully: this is sand, and how high on its dune.
    crease = mix(crease, -2.0 - sands.heap, smoothstep(0.35, 0.65, sand));
    // Beyond any crease of the ground: this is ice, and how much rubble lies on it.
    crease = mix(crease, 3.0 + ice.streak, iced);
    let own = channel(h + fine, river.own);
    let above = channel(h + coarse, river.above);
    return Surface(own.x, above.x, crease, own.y);
}

// How much of a place is worn land: not the deep sea, not lakes, nor near the edges of the cube, where the
// cells of two faces do not meet.
fn hewn_share(p: u32, d: vec2f, q: vec3f, l: Lookup, base: f32) -> f32 {
    if (patches[p].worn.z < 0.0) { return 0.0; }
    let edge = (QUARTER_PI - max(abs(patches[p].au + d.x), abs(patches[p].av + d.y))) * RADIUS;
    return smoothstep(500.0, 8000.0, edge) * smoothstep(-160.0, -50.0, base);
}

fn surface(p: u32, d: vec2f) -> Surface {
    let q = sphere_offset(p, d);
    let up = normalize(patch_up(p) + q / RADIUS);
    let l = lookup(p, d);
    let base = parent_height(patches[p].face, l);
    let share = hewn_share(p, d, q, l, base.x);
    var far = Surface(0.0, 0.0, 0.0, 0.0);
    if (share < 1.0 || patches[p].worn_above.z < 0.0) { far = vast(p, d, q, up); }
    if (share <= 0.0) { return far; }
    let near = hewn(p, d, q, up, l, base, nature_at(patches[p].face, l), far.parent);
    return Surface(mix(far.height, near.height, share), mix(far.parent, near.parent, share), mix(far.crease, near.crease, share), mix(far.water, near.water, share));
}
