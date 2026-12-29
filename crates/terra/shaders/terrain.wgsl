// The one definition of the planet's solid surface below the bake resolution.
//!include noise

const RADIUS: f32 = 6371000.0;
const OCTAVES: u32 = 18u;
const COARSEST: f32 = 16384.0;       // wavelength of octave 0, metres
const GUTTER: i32 = 2;
const QUARTER_PI: f32 = 0.78539816339;

// Everything a compute pass needs to evaluate the surface near one point.
struct Patch {
    normal: vec3f, half: f32,        // face normal; half extent in radians
    u: vec3f, au: f32,               // face u axis; centre angle
    v: vec3f, av: f32,
    texel: vec2<i32>, layer: u32, face: u32,
    fraction: vec2f, spacing: f32, bake: f32,
    cells: array<vec4<i32>, OCTAVES>,
    fractions: array<vec4f, OCTAVES>,
};

@group(0) @binding(0) var bake_height: texture_2d_array<f32>;
@group(0) @binding(1) var bake_climate: texture_2d_array<f32>;
@group(0) @binding(2) var bake_ground: texture_2d_array<f32>;
@group(0) @binding(3) var<storage, read> patches: array<Patch>;

struct Surface { height: f32, parent: f32, crease: f32, slope: f32 };

// GPU sine is only accurate in absolute terms, so small angles use the series.
fn small_sin(d: f32) -> f32 { return select(sin(d), d * (1.0 - d * d / 6.0), abs(d) < 0.02); }
fn tan_delta(a: f32, d: f32) -> f32 { return small_sin(d) / (cos(a) * cos(a + d)); }

// Offset in metres from the patch centre to the sphere point at angular offset `d`.
fn sphere_offset(p: u32, d: vec2f) -> vec3f {
    let c = patches[p].normal + patches[p].u * tan(patches[p].au) + patches[p].v * tan(patches[p].av);
    let e = patches[p].u * tan_delta(patches[p].au, d.x) + patches[p].v * tan_delta(patches[p].av, d.y);
    let lc = length(c);
    let lp = length(c + e);
    let grow = (2.0 * dot(c, e) + dot(e, e)) / (lp + lc);
    return (e - c / lc * grow) / lp * RADIUS;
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
    let q = patches[p].fraction + d / QUARTER_PI * 0.5 * patches[p].bake;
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
            row[i] = textureLoad(bake_height, l.base + vec2(i - 1, j - 1) + GUTTER, face, 0).x;
        }
        r += vec3f(dot(row, wx) * wy[j], dot(row, dx) * wy[j], dot(row, wx) * dy[j]);
    }
    return r;
}

fn climate_at(face: u32, l: Lookup) -> vec4f {
    let b = l.base + GUTTER;
    return mix(
        mix(textureLoad(bake_climate, b, face, 0), textureLoad(bake_climate, b + vec2(1, 0), face, 0), l.f.x),
        mix(textureLoad(bake_climate, b + vec2(0, 1), face, 0), textureLoad(bake_climate, b + vec2(1, 1), face, 0), l.f.x), l.f.y);
}

fn ground_at(face: u32, l: Lookup) -> vec4f {
    let b = l.base + GUTTER;
    return mix(
        mix(textureLoad(bake_ground, b, face, 0), textureLoad(bake_ground, b + vec2(1, 0), face, 0), l.f.x),
        mix(textureLoad(bake_ground, b + vec2(0, 1), face, 0), textureLoad(bake_ground, b + vec2(1, 1), face, 0), l.f.x), l.f.y);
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

fn surface(index: u32, d: vec2f) -> Surface {
    let p = index;
    let q = sphere_offset(p, d);
    let up = normalize(patch_up(p) + q / RADIUS);
    let l = lookup(p, d);
    let face = patches[p].face;
    let base = parent_height(face, l);
    let climate = climate_at(face, l);
    let ground = ground_at(face, l);
    let relief = climate.w;

    // Baked slope as a tangent vector. Texels are locally square to a few percent.
    let texel_m = RADIUS * 2.0 * QUARTER_PI / patches[p].bake;
    let tu = normalize(patches[p].u - up * dot(patches[p].u, up));
    let tv = normalize(patches[p].v - up * dot(patches[p].v, up));
    var slope = (tu * base.y + tv * base.z) / texel_m;

    let spacing = patches[p].spacing;
    var h = base.x;
    var fine = base.x;
    var coarse = base.x;

    // Hills. Amplitude follows baked relief and fades across the shoreline.
    let dry = smoothstep(-60.0, 140.0, base.x);
    let rugged = mix(0.05, 1.0, relief * relief) * mix(0.12, 1.0, dry);
    var amplitude = 1500.0 * rugged;
    for (var o = 0u; o < 4u; o++) {
        let n = octave(p, o, q, 1.0, 0);
        let g = n.yzw - up * dot(n.yzw, up);
        let damp = 1.0 / (1.0 + dot(slope, slope) * 3.0);
        h += n.x * amplitude * damp;
        slope += g * amplitude * damp;
        let wave = COARSEST * exp2(-f32(o));
        fine += n.x * amplitude * damp * smoothstep(3.0, 6.0, wave / spacing);
        coarse += n.x * amplitude * damp * smoothstep(3.0, 6.0, wave / (2.0 * spacing));
        amplitude *= 0.46;
    }

    // Erosion: each octave cuts gullies down the slope left by the previous ones.
    var crease = 0.0;
    var weight = 0.0;
    var strength = 0.125 * mix(0.55, 1.0, ground.w) * mix(0.1, 1.0, dry);
    for (var o = 1u; o < 9u; o++) {
        let wave = COARSEST * exp2(-f32(o));
        if (wave < 3.0 * spacing) { break; }
        let steep = length(slope);
        let across = cross(up, slope) / max(steep, 1e-5);
        let f = patches[p].fractions[o].xyz + q / wave;
        let whole = floor(f);
        let g = gullies(patches[p].cells[o].xyz + vec3<i32>(whole) + 77, f - whole, across);
        let fade = smoothstep(0.02, 0.45, steep) * (1.0 - 0.35 * smoothstep(0.9, 1.8, steep));
        // Broad gullies, sharp crests.
        let shape = 1.0 - 2.0 * sqrt(max(0.0, 0.5 - 0.5 * g.x + 0.004));
        let a = strength * wave * fade * 0.5;
        h += shape * a;
        slope += across * (-g.y * a * 6.2831853 / wave * 0.8);
        fine += shape * a * smoothstep(3.0, 6.0, wave / spacing);
        coarse += shape * a * smoothstep(3.0, 6.0, wave / (2.0 * spacing));
        crease = mix(crease, shape, 0.45 * fade);
        weight += a;
        strength *= 0.93;
    }

    // Soil and rock roughness.
    let steep = length(slope);
    var rough = mix(0.012, 0.05, smoothstep(0.35, 0.9, steep)) * mix(0.3, 1.0, dry);
    for (var o = 7u; o < OCTAVES; o++) {
        let wave = COARSEST * exp2(-f32(o));
        if (wave < 3.0 * spacing) { break; }
        let n = octave(p, o, q, 1.0, 1234);
        fine += n.x * rough * wave * smoothstep(3.0, 6.0, wave / spacing);
        coarse += n.x * rough * wave * smoothstep(3.0, 6.0, wave / (2.0 * spacing));
    }
    return Surface(fine, coarse, crease, steep);
}
