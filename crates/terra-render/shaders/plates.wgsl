// Plates and the edges between them, laid over the finished picture.
//!include scene
@group(1) @binding(0) var strata: texture_2d_array<f32>;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let ray = view_ray(in.uv);
    let mu = dot(ray, frame.up);
    let altitude = frame.altitude * 0.001;
    let t = hit_level(altitude, mu, 0.0).x;
    if (t <= 0.0) { discard; }
    let d = normalize(frame.up * (GROUND_KM + altitude) + ray * t);
    let at = face_uv(d);
    // Lines thin out toward the limb instead of piling up there.
    let facing = smoothstep(0.02, 0.25, -dot(ray, d));
    return textureSampleLevel(strata, linear, at.uv, at.face, 0.0) * facing * frame.show.y;
}
