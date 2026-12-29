// Halves the impostor atlas. Colour is weighted by coverage so edges do not darken.
@group(0) @binding(0) var from_color: texture_2d_array<f32>;
@group(0) @binding(1) var from_normal: texture_2d_array<f32>;
@group(0) @binding(2) var to_color: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(3) var to_normal: texture_storage_2d_array<rgba8unorm, write>;

@compute @workgroup_size(8, 8)
fn halve(@builtin(global_invocation_id) id: vec3<u32>) {
    var color = vec4f(0.0);
    var normal = vec3f(0.0);
    for (var k = 0; k < 4; k++) {
        let at = vec2<i32>(id.xy) * 2 + vec2(k & 1, k >> 1u);
        let c = textureLoad(from_color, at, id.z, 0);
        color += vec4f(c.rgb * c.a, c.a);
        normal += textureLoad(from_normal, at, id.z, 0).xyz * c.a;
    }
    let w = max(color.a, 1e-3);
    textureStore(to_color, id.xy, id.z, vec4f(color.rgb / w, min(color.a * 0.25 * 1.12, 1.0)));
    textureStore(to_normal, id.xy, id.z, vec4f(normal / w, 1.0));
}
