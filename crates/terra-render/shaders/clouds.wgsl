// The cloud layer at half resolution.
//!include march
@group(1) @binding(0) var depth: texture_depth_2d;

fn lit_at(at: vec3f, h: f32) -> f32 {
    return cloud_shadow(at, h, normalize(frame.up * (RADIUS + frame.altitude) + at));
}

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

@fragment
fn fragment(in: Screen) -> Sheet {
    let full = vec2<i32>(textureDimensions(depth));
    let pixel = min(vec2<i32>(in.position.xy) * 2, full - 1);
    let steady = (vec2f(pixel) + 0.5 - frame.jitter) / frame.size;
    let ray = view_ray(steady);
    let z = textureLoad(depth, pixel, 0);
    var scene = 6.0e4;
    if (z > 0.0) {
        let clip = frame.view_from_clip * vec4f(steady.x * 2.0 - 1.0, 1.0 - steady.y * 2.0, z, 1.0);
        scene = length(clip.xyz / clip.w) * 0.001;
    }
    let sea = hit_level(frame.altitude * 0.001, dot(ray, frame.up), 0.0);
    if (sea.x > 0.0) { scene = min(scene, sea.x); }
    return march(ray, scene, 2000.0 / frame.focal, interleaved(in.position.xy, frame.frame));
}
