// The sky above the camera, clouds and all, as small as a reflection can afford.
//!include march
//!include dome

fn lit_at(at: vec3f, h: f32) -> f32 {
    return cloud_shadow(at, h, normalize(frame.up * (RADIUS + frame.altitude) + at));
}

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let ray = dome_ray(in.uv);
    let a = air(ray, 0.0, 6.0e4, 14, 0.5);
    let c = march(ray, 6.0e4, 14.0, 0.5);
    return vec4f(a.light * c.light.a + c.light.rgb, 1.0);
}
