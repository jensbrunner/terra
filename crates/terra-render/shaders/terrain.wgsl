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
};

struct Reach {
    a: vec3f, level_a: f32,
    b: vec3f, level_b: f32,
    width: vec2f, valley: f32, spare: f32,
};

@group(0) @binding(0) var land_height: texture_2d_array<f32>;
@group(0) @binding(1) var land_climate: texture_2d_array<f32>;
@group(0) @binding(2) var land_ground: texture_2d_array<f32>;
@group(0) @binding(3) var<storage, read> patches: array<Patch>;
@group(0) @binding(4) var<storage, read> reaches: array<Reach>;
@group(0) @binding(5) var<storage, read> river_bins: array<u32>;
@group(0) @binding(6) var<storage, read> river_lists: array<u32>;
@group(0) @binding(7) var massif: texture_2d<f32>;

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

fn cubic(t: f32) -> vec4f {
    let s = 1.0 - t;
    return vec4f(s * s * s, 3.0 * t * t * t - 6.0 * t * t + 4.0,
        3.0 * s * s * s - 6.0 * s * s + 4.0, t * t * t) / 6.0;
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

fn climate_at(face: u32, l: Lookup) -> Climate {
    let b = l.base + GUTTER;
    return climate_of(mix(
        mix(textureLoad(land_climate, b, face, 0), textureLoad(land_climate, b + vec2(1, 0), face, 0), l.f.x),
        mix(textureLoad(land_climate, b + vec2(0, 1), face, 0), textureLoad(land_climate, b + vec2(1, 1), face, 0), l.f.x), l.f.y));
}

fn soil_at(face: u32, l: Lookup) -> Soil {
    let b = l.base + GUTTER;
    return soil_of(mix(
        mix(textureLoad(land_ground, b, face, 0), textureLoad(land_ground, b + vec2(1, 0), face, 0), l.f.x),
        mix(textureLoad(land_ground, b + vec2(0, 1), face, 0), textureLoad(land_ground, b + vec2(1, 1), face, 0), l.f.x), l.f.y));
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
fn massif_at(whole: vec2f, part: vec2f, level: i32) -> vec4f {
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
            let t = textureLoad(massif, ((c % n) + n) % n, level).xy;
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
fn relief_at(p: u32, q: vec3f, spacing: f32) -> Relief {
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
        let here = massif_at(start, m, level);
        var above = here.x;
        if (next != level) { above = massif_at(start, m, next).x; }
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

struct River {
    height: f32,                     // the land with every valley cut into it
    blend: f32,                      // 0 on a river, 1 outside its valley
    pull: vec3f,                     // slope of the valley sides
    clear: f32,                      // 0 on a valley floor, 1 where mountains stand free
    bank: f32,                       // distance outside the nearest channel, metres
    water: f32,                      // its water level
    width: f32,
};

fn river_at(p: u32, q: vec3f, up: vec3f, l: Lookup, land: f32, rugged: f32, shaped: f32) -> River {
    var r = River(land, 1.0, vec3f(0.0), 1.0, 1e9, 0.0, 0.0);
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
    for (var o = 1u; o < 8u; o++) {
        let wave = COARSEST * exp2(-f32(o));
        let g = octave(p, o, q, 1.0, 501).yzw;
        // Along the ground only.
        loops[o - 1u] = (g - up * dot(g, up)) * wave * wave;
        if (o < 4u) { at += loops[o - 1u] * 0.036; }
    }
    // Every term is continuous in position, whichever river happens to be nearest.
    var cut = 0.0;
    var open = 1.0;
    var raise = 0.0;
    for (var i = begin; i < end; i++) {
        let reach = reaches[river_lists[i]];
        let a = (reach.a - patches[p].center.xyz) - patches[p].center_low.xyz;
        let run = reach.b - reach.a;
        let t = clamp(dot(at - a, run) / max(dot(run, run), 1.0), 0.0, 1.0);
        let width = mix(reach.width.x, reach.width.y, t);
        let scale = clamp(log2(COARSEST / (width * 13.0)), 2.0, 7.0);
        let low = min(u32(scale), 6u);
        // Steep country holds its rivers straight.
        // The large bends of wide rivers are already in their course; more would tear off pools.
        let swing = mix(0.20, 0.05, rugged) * (1.0 - smoothstep(90.0, 260.0, width));
        let bent = at - a + mix(loops[low - 1u], loops[low], scale - f32(low)) * swing;
        let away = bent - run * clamp(dot(bent, run) / max(dot(run, run), 1.0), 0.0, 1.0);
        let distance = length(away);
        let level = mix(reach.level_a, reach.level_b, t);
        let bank = distance - width * 0.5;
        if (bank < r.bank) {
            r.bank = bank;
            r.water = level;
            r.width = width;
        }
        // Valley walls keep to about thirty degrees. Where the land lies lower it rises to the river over
        // a wide skirt. The width must not jump between the two, or a line shows where they meet.
        let gap = land - level;
        let valley = clamp(select(gap * 2.1, -gap * 60.0 + 1e5 * (1.0 - smoothstep(5.0, 40.0, level)), gap < 0.0), reach.valley * 0.22, reach.valley);
        let x = max(bank, 0.0) / valley;
        if (x < 1.0) {
            // Ice leaves a broad floor between walls that steepen all the way up.
            let floor_part = mix(mix(0.16, 0.015, rugged), 0.20, shaped * rugged);
            let u = max(0.0, x - floor_part) / (1.0 - floor_part);
            // Broad and flat in lowlands, V-shaped in mountains.
            let smooth_u = u * u * (3.0 - 2.0 * u);
            let steep_u = 1.0 - pow(1.0 - u, 1.6);
            let s = mix(mix(smooth_u, steep_u, rugged * 0.8), u * u, shaped * rugged);
            r.blend = min(r.blend, s);
            if (gap > 0.0) {
                open = min(open, s);
                if (gap * (1.0 - s) > cut) {
                    cut = gap * (1.0 - s);
                    let ds = mix(mix(6.0 * u * (1.0 - u), 1.6 * pow(1.0 - u, 0.6), rugged * 0.8), 2.0 * u, shaped * rugged);
                    r.pull = away / max(distance, 1.0) * ds / valley * step(floor_part, x) * gap;
                }
            } else {
                // Ground lower than the river rises to meet it over the whole valley, not as a dike.
                raise = max(raise, -gap * (1.0 - s));
            }
        }
        let floor_width = 150.0 + width * 1.5;
        r.clear = min(r.clear, smoothstep(floor_width, floor_width + 1500.0 + width * 2.0, bank));
    }
    r.height = land - cut + raise * open;
    r.water = min(r.water, r.height);
    return r;
}

// Height with its channel cut at one sample spacing. x: solid or water surface, y: water depth.
fn channel(h: f32, r: River, spacing: f32) -> vec2f {
    // Rivers thinner than a sample are widened a little, then fade out.
    let shown = smoothstep(0.10, 0.28, r.width / spacing);
    let half = max(r.width, 1.4 * spacing * shown) * 0.5;
    let bank = r.bank + r.width * 0.5 - half;
    let reach = half * 2.0 + 40.0;
    if (bank > reach || shown <= 0.0) { return vec2f(h, -1.0); }
    if (bank > 0.0) {
        let shore = r.water + min(bank * 0.10, 2.5);
        let g = mix(shore, max(h, shore * step(bank, reach * 0.5) + h * step(reach * 0.5, bank)), smoothstep(0.0, reach, bank));
        // Bars of sand and gravel, but only where a sample is small enough to show them.
        let bar = min(2.0 + r.width * 0.12, 14.0);
        return vec2f(g, -clamp(max(bank / bar, (spacing - 2.0) / 12.0), 0.001, 1.0));
    }
    let across = clamp(1.0 + bank / half, 0.0, 1.0);
    let depth = min(0.6 + half * 0.05, 14.0) * (1.0 - across * across) * shown;
    return vec2f(r.water, depth);
}

fn surface(index: u32, d: vec2f) -> Surface {
    let p = index;
    let q = sphere_offset(p, d);
    let up = normalize(patch_up(p) + q / RADIUS);
    let l = lookup(p, d);
    let face = patches[p].face;
    let base = parent_height(face, l);
    let climate = climate_at(face, l);
    let soil = soil_at(face, l);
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
    let thick = select(0.0, soil.ice, base.x > -500.0);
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
    if (low > 0.0) {
        let rolling = low * mix(0.10, 1.0, smoothstep(-0.30, 0.30, octave(p, 0u, q, 1.0, 2203).x));
        // Height of the hills of each size, 8 km to 1 km across.
        var tall = array(480.0, 280.0, 170.0, 70.0);
        for (var o = 1u; o < 5u; o++) {
            let wave = COARSEST * exp2(-f32(o));
            let n = octave(p, o, q, 1.0, 2207);
            // Folded noise: round above, creased where it crosses zero, as running water leaves land.
            let soft = sqrt(n.x * n.x + 0.006);
            let shape = soft - 0.22;
            // Hollows dig shallower near the sea, or they would drown the coastal land.
            let a = rolling * tall[o - 1u] * select(1.0, smoothstep(60.0, 350.0, base.x), shape < 0.0);
            h += shape * a;
            slope += (n.yzw - up * dot(n.yzw, up)) * (n.x / soft) * a;
            fine -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / spacing));
            coarse -= shape * a * (1.0 - smoothstep(3.0, 6.0, wave / (2.0 * spacing)));
            if (o == 2u || o == 3u) { hollow = max(hollow, (1.0 - smoothstep(0.08, 0.22, soft)) * rolling); }
        }
    }

    var river = River(h, 1.0, vec3f(0.0), 1.0, 1e9, 0.0, 0.0);
    if (base.x > -40.0) {
        river = river_at(p, q, up, l, h, rugged, shaped);
        h = river.height;
        slope = slope * river.blend + river.pull - up * dot(river.pull, up);
        fine *= river.blend;
        coarse *= river.blend;
    }
    let calm = smoothstep(0.0, 0.25, river.blend);

    // Mountains stand on that base, so their valleys never sink below the rivers.
    let floor_m = h;
    var relief_m = relief_at(p, q, spacing);
    // Glaciers dig their valleys broad and leave the crests between them sharp.
    let dug = 380.0 * shaped;
    let m2 = relief_m.height * relief_m.height;
    let c2 = relief_m.coarse * relief_m.coarse;
    let d2 = dug * dug + 1e-3;
    relief_m.slope *= m2 * (m2 + 3.0 * d2) / ((m2 + d2) * (m2 + d2));
    relief_m.height *= m2 / (m2 + d2);
    relief_m.coarse *= c2 / (c2 + d2);
    let scale = mix(0.035, 1.05, pow(rugged, 1.4)) * mix(0.02, 1.0, dry) * river.clear;
    h += relief_m.height * scale;
    slope += (relief_m.slope - up * dot(relief_m.slope, up)) * scale;
    coarse += (relief_m.coarse - relief_m.height) * scale;
    let flow = relief_m.flow;

    // Ice fills the valleys from their floors up; what stands higher stays rock.
    let ice_top = floor_m + thick;
    let bury = 6.0 + thick * 0.06;
    let iced = smoothstep(-bury, bury, ice_top - h) * smoothstep(8.0, 30.0, thick);
    coarse += (ice_top - h) * (smoothstep(-bury, bury, ice_top - (h + coarse)) * smoothstep(8.0, 30.0, thick) - iced) * step(1e-3, iced);
    h = mix(h, ice_top, iced);
    slope *= 1.0 - iced * 0.9;
    fine *= 1.0 - iced;

    // Erosion: each octave cuts gullies down the slope left by the previous ones.
    var crease = -smoothstep(5.0, 9.0, flow) * smoothstep(0.03, 0.3, scale) * (1.0 - smoothstep(9.0, 13.0, flow) * 0.6);
    // Draws between low hills hold water a little longer, and trees find it.
    crease -= 0.7 * hollow * calm;
    var strength = 0.11 * mix(0.6, 1.0, soil.hardness) * mix(0.1, 1.0, dry) * calm * (1.0 - iced);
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

    // Soil and rock roughness.
    let steep = length(slope);
    let rocky = smoothstep(0.45, 0.85, steep);
    var rough = mix(0.012, 0.085, rocky) * mix(0.3, 1.0, dry)
        * mix(0.25, 1.0, calm) * mix(1.0, 0.35, iced);
    for (var o = 7u; o < OCTAVES; o++) {
        let wave = COARSEST * exp2(-f32(o));
        if (wave < 3.0 * spacing) { break; }
        let n = octave(p, o, q, 1.0, 1234).x;
        // Ledges and ribs where rock is bare.
        let v = mix(n, 0.5 - abs(n) * 2.0, rocky * 0.8);
        fine += v * rough * wave * smoothstep(3.0, 6.0, wave / spacing);
        coarse += v * rough * wave * smoothstep(3.0, 6.0, wave / (2.0 * spacing));
    }
    // Beyond any crease of the ground: this is ice.
    crease = mix(crease, 3.0, iced);
    let own = channel(h + fine, river, spacing);
    let above = channel(h + coarse, river, 2.0 * spacing);
    return Surface(own.x, above.x, crease, own.y);
}
