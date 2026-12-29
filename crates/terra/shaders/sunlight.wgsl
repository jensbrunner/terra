// Cascaded sun shadows. Bound by passes that light surfaces.
@group(1) @binding(0) var shadow_map: texture_depth_2d_array;

const DISC: array<vec2f, 8> = array<vec2f, 8>(
    vec2f(-0.7071, 0.7071), vec2f(0.0, -0.875), vec2f(0.5303, 0.5303), vec2f(-0.625, 0.0),
    vec2f(0.3536, -0.3536), vec2f(0.0, 0.375), vec2f(-0.1768, -0.1768), vec2f(0.125, 0.0));

fn sun_visibility(at: vec3f, normal: vec3f, dither: f32) -> f32 {
    let distance = length(at);
    if (dot(normal, frame.sun) <= 0.0) { return 0.0; }
    let a = dither * 6.2831853;
    let turn = mat2x2f(cos(a), sin(a), -sin(a), cos(a));
    for (var c = 0; c < 4; c++) {
        let texel = frame.shadow_texel[c];
        // Push along the normal so slopes do not shade themselves.
        let grazing = 1.0 - dot(normal, frame.sun);
        let p = frame.shadow_clip[c] * vec4f(at + normal * texel * (1.0 + 3.0 * grazing) + frame.sun * texel, 1.0);
        let edge = max(abs(p.x), abs(p.y));
        // Dithered hand-over between cascades.
        if (edge > 0.97 - dither * 0.08 || p.z < 0.0 || p.z > 1.0) { continue; }
        let uv = p.xy * vec2f(0.5, -0.5) + 0.5;
        var lit = 0.0;
        for (var k = 0; k < 8; k++) {
            let o = turn * DISC[k] * 1.7 / f32(textureDimensions(shadow_map).x);
            lit += textureSampleCompareLevel(shadow_map, compare, uv + o, c, p.z);
        }
        return lit / 8.0;
    }
    return 1.0;
}
