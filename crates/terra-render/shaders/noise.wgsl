// Integer-lattice noise. Callers pass the lattice cell and the fraction separately,
// so detail stays exact at any distance from the planet's centre.

fn pcg3(v: vec3<u32>) -> vec3<u32> {
    var h = v * 1664525u + 1013904223u;
    h.x += h.y * h.z; h.y += h.z * h.x; h.z += h.x * h.y;
    h ^= h >> vec3(16u);
    h.x += h.y * h.z; h.y += h.z * h.x; h.z += h.x * h.y;
    return h;
}

fn hash3(c: vec3<i32>) -> vec3f {
    return vec3f(pcg3(bitcast<vec3<u32>>(c)) >> vec3(8u)) / 16777216.0;
}

// Gradient noise of a point, its lattice shifted for every seed.
fn noise(p: vec3f, seed: i32) -> f32 {
    let c = floor(p);
    return noised(vec3<i32>(c) + seed * 57, p - c).x;
}

// Gradient noise: value in roughly [-1, 1] in x, derivative in yzw.
fn noised(cell: vec3<i32>, f: vec3f) -> vec4f {
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let ga = hash3(cell) * 2.0 - 1.0;
    let gb = hash3(cell + vec3(1, 0, 0)) * 2.0 - 1.0;
    let gc = hash3(cell + vec3(0, 1, 0)) * 2.0 - 1.0;
    let gd = hash3(cell + vec3(1, 1, 0)) * 2.0 - 1.0;
    let ge = hash3(cell + vec3(0, 0, 1)) * 2.0 - 1.0;
    let gf = hash3(cell + vec3(1, 0, 1)) * 2.0 - 1.0;
    let gg = hash3(cell + vec3(0, 1, 1)) * 2.0 - 1.0;
    let gh = hash3(cell + vec3(1, 1, 1)) * 2.0 - 1.0;
    let va = dot(ga, f);
    let vb = dot(gb, f - vec3f(1, 0, 0));
    let vc = dot(gc, f - vec3f(0, 1, 0));
    let vd = dot(gd, f - vec3f(1, 1, 0));
    let ve = dot(ge, f - vec3f(0, 0, 1));
    let vf = dot(gf, f - vec3f(1, 0, 1));
    let vg = dot(gg, f - vec3f(0, 1, 1));
    let vh = dot(gh, f - vec3f(1, 1, 1));
    let k1 = va - vb - vc + vd;
    let k2 = va - vc - ve + vg;
    let k3 = va - vb - ve + vf;
    let k4 = -va + vb + vc - vd + ve - vf - vg + vh;
    let v = va + u.x * (vb - va) + u.y * (vc - va) + u.z * (ve - va)
        + u.x * u.y * k1 + u.y * u.z * k2 + u.z * u.x * k3 + u.x * u.y * u.z * k4;
    let d = ga + u.x * (gb - ga) + u.y * (gc - ga) + u.z * (ge - ga)
        + u.x * u.y * (ga - gb - gc + gd) + u.y * u.z * (ga - gc - ge + gg)
        + u.z * u.x * (ga - gb - ge + gf)
        + u.x * u.y * u.z * (-ga + gb + gc - gd + ge - gf - gg + gh)
        + du * (vec3f(vb - va, vc - va, ve - va)
            + u.yzx * vec3f(k1, k2, k3) + u.zxy * vec3f(k3, k1, k2)
            + u.yzx * u.zxy * k4);
    return vec4f(v, d) * 1.15;
}

// The beds of the rock lie square to this and are folded over kilometres. Its whole numbers let one count
// beds in cells of any octave, or in metres repeating every 1024, without losing track.
const BEDDING: vec3f = vec3f(1.0, 3.0, 2.0);
const BEDDINGS: f32 = 3.7416574;     // its length

// How far the folds have moved the beds, metres. `at` counts cells of the coarsest octave.
fn folded(at: vec3f) -> f32 {
    let a = 6.2831853 * vec3f(dot(at, vec3f(1.0, 1.0, -1.0)), dot(at, vec3f(2.0, -1.0, 1.0)), dot(at, vec3f(1.0, -3.0, 2.0)));
    let b = sin(a + 0.9 * sin(a.yzx));
    return dot(b, vec3f(430.0, 230.0, 100.0));
}

// Normals are stored as two components in a frame every pass can rebuild.
fn tangent_frame(up: vec3f, u: vec3f) -> mat3x3f {
    let x = normalize(u - up * dot(u, up));
    return mat3x3f(x, cross(up, x), up);
}
