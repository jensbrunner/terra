// Noise fixed to the rock, painted once: what shapes coasts, ranges and hills below the
// simulation's cells. Every plate reads the same sphere of it, from its own turned frame.
//!include noise

const QUARTER_PI: f32 = 0.78539816339;

@group(0) @binding(0) var shape_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(1) var ground_out: texture_storage_2d_array<rgba16float, write>;

fn noise(p: vec3f, seed: i32) -> f32 {
    let c = floor(p);
    return noised(vec3<i32>(c) + seed * 57, p - c).x;
}

fn fbm(p: vec3f, octaves: i32, seed: i32) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < octaves; i++) {
        s += noise(q, seed + i) * a;
        a *= 0.5;
        q *= 2.03;
    }
    return s;
}

// Sharp at crests, 0..1.
fn ridged(p: vec3f, octaves: i32, seed: i32) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var w = 1.0;
    var q = p;
    for (var i = 0; i < octaves; i++) {
        let n = clamp(1.0 - abs(noise(q, seed + i)) * 1.6, 0.0, 1.0);
        let v = n * n * w;
        s += v * a;
        w = clamp(v * 1.8, 0.0, 1.0);
        a *= 0.5;
        q *= 2.07;
    }
    return s;
}

fn vector(p: vec3f, octaves: i32, seed: i32) -> vec3f {
    return vec3f(fbm(p, octaves, seed), fbm(p + 31.7, octaves, seed + 20), fbm(p - 17.3, octaves, seed + 40));
}

fn face_direction(face: u32, uv: vec2f) -> vec3f {
    let t = tan(uv * QUARTER_PI);
    switch face {
        case 0u: { return normalize(vec3f(1.0, t.x, t.y)); }
        case 1u: { return normalize(vec3f(-1.0, -t.x, t.y)); }
        case 2u: { return normalize(vec3f(-t.x, 1.0, t.y)); }
        case 3u: { return normalize(vec3f(t.x, -1.0, t.y)); }
        case 4u: { return normalize(vec3f(-t.y, t.x, 1.0)); }
        default: { return normalize(vec3f(t.y, t.x, -1.0)); }
    }
}

@compute @workgroup_size(8, 8)
fn paint(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = f32(textureDimensions(shape_out).x);
    let d = face_direction(id.z, (vec2f(id.xy) - 1.5) / (size - 4.0) * 2.0 - 1.0);
    let bend = vector(d * 9.0, 7, 7);
    let ranges = ridged(d * 34.0 + vector(d * 14.0, 3, 91) * 1.6, 6, 11);
    let hills = fbm(d * 60.0, 6, 131);
    // Some shores are ragged with bays and islands, others run smooth for a thousand kilometres.
    let ragged = smoothstep(-0.25, 0.30, noise(d * 6.0, 201));
    let coast = fbm(d * 17.0 + bend * 0.5, 9, 151) * mix(0.55, 2.1, ragged);
    // Provinces of one kind of rock, with bands and patches inside them.
    let hard = fbm(d * 9.0 + bend * 1.2, 4, 211) * 1.15 + fbm(d * 75.0, 5, 171) * 0.45;
    let swell = noise(d * 11.0, 191);
    textureStore(shape_out, id.xy, id.z, vec4f(bend, ranges));
    textureStore(ground_out, id.xy, id.z, vec4f(hills, coast, hard, swell));
}
