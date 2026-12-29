// How the planet lies on six cube faces; `terra_core::cube` is the same mapping for the CPU.
//!include constants

// GPU sine is only accurate in absolute terms, so small angles use the series.
fn small_sin(d: f32) -> f32 { return select(sin(d), d * (1.0 - d * d / 6.0), abs(d) < 0.02); }
fn tan_delta(a: f32, d: f32) -> f32 { return small_sin(d) / (cos(a) * cos(a + d)); }

// Offset in metres, on the sea-level sphere, from the point at angles `au`, `av` of a face to the
// point `d` further on. Exact however small `d` is.
fn face_offset(normal: vec3f, u: vec3f, v: vec3f, au: f32, av: f32, d: vec2f) -> vec3f {
    let c = normal + u * tan(au) + v * tan(av);
    let e = u * tan_delta(au, d.x) + v * tan_delta(av, d.y);
    let lc = length(c);
    let lp = length(c + e);
    let grow = (2.0 * dot(c, e) + dot(e, e)) / (lp + lc);
    return (e - c / lc * grow) / lp * RADIUS;
}

// The direction of face coordinates in -1..1.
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

struct Spot { uv: vec2f, face: u32 };   // uv in -1..1
fn locate(d: vec3f) -> Spot {
    let a = abs(d);
    if (a.x >= a.y && a.x >= a.z) {
        return Spot(atan(vec2f(select(d.y, -d.y, d.x < 0.0), d.z) / a.x) / QUARTER_PI, select(0u, 1u, d.x < 0.0));
    } else if (a.y >= a.z) {
        return Spot(atan(vec2f(select(-d.x, d.x, d.y < 0.0), d.z) / a.y) / QUARTER_PI, select(2u, 3u, d.y < 0.0));
    }
    return Spot(atan(vec2f(d.y, select(-d.x, d.x, d.z < 0.0)) / a.z) / QUARTER_PI, select(4u, 5u, d.z < 0.0));
}
