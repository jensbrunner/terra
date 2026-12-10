// `--check-gpu` compute probe only. Not part of the terrain, water or sky pipeline.
//
// `gpu_check::verify_height_texture` uploads four known `R32Float` samples to
// binding 0 (one per row), dispatches one workgroup per sample and reads binding 1
// back as a storage buffer. The affine `sample * 0.5 + 2.0` is chosen so the Rust
// side can assert exact f32 equality: the probe exists to prove the format survives
// upload, unfiltered sampling and compute storage without fallback, denormal
// clamping or precision loss. A failure panics in Rust; there is no tolerance here.
//
// Bindings are fixed by that Rust caller and must match it.

@group(0) @binding(0) var height: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> transformed: array<f32>;

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) index: vec3<u32>) {
    let metres = textureLoad(height, vec2<i32>(i32(index.x), 0), 0).r;
    transformed[index.x] = metres * 0.5 + 2.0;
}
