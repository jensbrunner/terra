// The sky above the camera, clouds and all, as small as a reflection can afford.
//!include billows
//!include dome

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let ray = dome_ray(in.uv);
    let a = air(ray, 0.0, 6.0e4, 14, 0.5);
    let c = sky(ray, 6.0e4, 14.0, 0.5);
    return vec4f(a.light * c.light.a + c.light.rgb, 1.0);
}
