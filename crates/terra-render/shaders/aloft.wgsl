// Looking up what the air carries. Whoever includes this binds `winds`, `linear` and `repeat`.
//!include noise
//!include sphere
//!include maps

// Where a direction lies in a map of six faces with gutter.
fn gutter_uv(d: vec3f, size: f32) -> vec3f {
    let at = locate(d);
    return vec3f(((at.uv * 0.5 + 0.5) * (size - 2.0 * f32(GUTTER)) + f32(GUTTER)) / size, f32(at.face));
}

// `high` picks the upper layer; see `tell` in `air.wgsl`. Smooth, for the cells are large.
fn wind_at(d: vec3f, high: bool) -> vec4f {
    let size = f32(textureDimensions(winds).x);
    let at = gutter_uv(d, size);
    let layer = u32(at.z) + select(0u, 6u, high);
    let t = cubic_taps(at.xy * size);
    let low = mix(textureSampleLevel(winds, linear, t.low / size, layer, 0.0),
        textureSampleLevel(winds, linear, vec2f(t.high.x, t.low.y) / size, layer, 0.0), t.share.x);
    let up = mix(textureSampleLevel(winds, linear, vec2f(t.low.x, t.high.y) / size, layer, 0.0),
        textureSampleLevel(winds, linear, t.high / size, layer, 0.0), t.share.x);
    return mix(low, up, t.share.y);
}

// Water that air of this warmth can hold, against 1 at 15 °C.
fn holds(warmth: f32) -> f32 { return exp(0.062 * (clamp(warmth, -45.0, 40.0) - 15.0)); }

fn wetness(rain: f32) -> f32 { return smoothstep(0.10, 1.7, rain); }
