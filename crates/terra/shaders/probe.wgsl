// Ground height at a few points, read back by the CPU for the camera.
//!include terrain
@group(1) @binding(0) var<storage, read_write> result: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = surface(id.x, vec2f(0.0));
    result[id.x] = vec4f(s.height, s.slope, s.crease, 0.0);
}
