//!include scene
@group(1) @binding(0) var hdr: texture_2d<f32>;
@group(1) @binding(1) var<storage, read> exposure: array<f32>;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

// AgX approximation (Benjamin Wrensch), with a slight contrast and saturation lift.
fn agx(c: vec3f) -> vec3f {
    let m = mat3x3f(0.842479062253094, 0.0423282422610123, 0.0423756549057051,
        0.0784335999999992, 0.878468636469772, 0.0784336,
        0.0792237451477643, 0.0791661274605434, 0.879142973793104);
    let v = clamp((log2(max(m * c, vec3f(1e-10))) + 12.47393) / 16.5, vec3f(0.0), vec3f(1.0));
    let v2 = v * v; let v4 = v2 * v2;
    var r = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
    let l = dot(r, vec3f(0.2126, 0.7152, 0.0722));
    r = l + (pow(max(r, vec3f(0.0)), vec3f(1.12)) - l) * 1.25;
    let i = mat3x3f(1.19687900512017, -0.0528968517574562, -0.0529716355144438,
        -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
        -0.0990297440797205, -0.0989611768448433, 1.15107367264116);
    return pow(max(i * r, vec3f(0.0)), vec3f(2.2));
}

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let c = textureLoad(hdr, vec2<i32>(in.position.xy), 0).rgb * exposure[0];
    // Even in the steps of the 8-bit picture, or smooth glows break into rings.
    let grain = (interleaved(in.position.xy, frame.frame) - 0.5) * 1.4 / 255.0;
    return vec4f(pow(max(pow(agx(c), vec3f(1.0 / 2.2)) + grain, vec3f(0.0)), vec3f(2.2)), 1.0);
}
