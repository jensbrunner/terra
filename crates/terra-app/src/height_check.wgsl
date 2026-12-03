@group(0) @binding(0) var height: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> transformed: array<f32>;

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) index: vec3<u32>) {
    let metres = textureLoad(height, vec2<i32>(i32(index.x), 0), 0).r;
    transformed[index.x] = metres * 0.5 + 2.0;
}
