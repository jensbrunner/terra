//!include geometry
struct Cascade { index: vec4<u32> };
@group(1) @binding(0) var<uniform> cascade: Cascade;

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) tile: u32) -> @builtin(position) vec4f {
    return frame.shadow_clip[cascade.index.x] * vec4f(vertex_position(i, tile, false).at, 1.0);
}
