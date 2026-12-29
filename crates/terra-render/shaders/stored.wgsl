// The stored clouds, for whoever draws or shades: group 2.
//!include cloud
//!include volume

@group(2) @binding(0) var<uniform> volumes: Volumes;
@group(2) @binding(1) var voxels: texture_3d<f32>;
@group(2) @binding(2) var bricks: texture_3d<f32>;
@group(2) @binding(3) var glow: texture_3d<f32>;
@group(2) @binding(4) var detail: texture_3d<f32>;
@group(2) @binding(5) var shade: texture_3d<f32>;

fn glow_at(d: vec2f, h: f32, b: u32) -> vec4f {
    let layer = clamp((h - FLOOR) / high(b) * GLOW_LAYERS, 0.5, GLOW_LAYERS - 0.5) + f32(b) * GLOW_LAYERS;
    return textureSampleLevel(glow, repeat, vec3f(wrapped(d, b), layer / (f32(LAST + 1u) * GLOW_LAYERS)), 0.0);
}

// The share of sunlight that clouds let through to a point.
fn cloud_shade(at: vec3f, h: f32, up: vec3f) -> f32 {
    let mu = max(dot(up, frame.sun), 0.06);
    let rise = max(FLOOR - h, 0.0);
    let p = at + frame.sun * (rise / mu);
    let d = vec2f(dot(p, volumes.east), dot(p, volumes.north));
    let given = handed(d);
    var lit = 1.0;
    if (given < 1.0) {
        // Where the way to the sun enters the boxes.
        let b = box_of(d, h + rise, 0.5);
        if (b <= LAST) {
            if (rise > 0.0) {
                lit = textureSampleLevel(shade, repeat, vec3f(wrapped(d, b), (f32(b) + 0.5) / f32(LAST + 1u)), 0.0).x;
            } else {
                lit = exp(-glow_at(d, h, b).x * SPREAD);
            }
            lit = mix(lit, 1.0, given);
        }
    }
    if (given > 0.0) { lit *= cloud_shadow(at, h, up, given); }
    return lit;
}
