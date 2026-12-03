import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> phase_m: vec4<f32>;

fn lattice(p: vec3<i32>, wrap: u32) -> f32 {
    let q = vec3<u32>(p) & vec3<u32>(wrap - 1u);
    var h = q.x * 1698816193u + q.y * 661821073u + q.z * 1103515245u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32(h >> 8u) / 16777216.0;
}

// Height and its analytical derivatives. The grid period is a divisor of the origin phase.
fn detail(p: vec3<f32>, period: u32) -> vec4<f32> {
    let i = vec3<i32>(floor(p));
    let t = fract(p);
    let f = t * t * (vec3<f32>(3.0) - 2.0 * t);
    let df = 6.0 * t * (vec3<f32>(1.0) - t);
    let a = lattice(i, period);
    let b = lattice(i + vec3<i32>(1, 0, 0), period);
    let c = lattice(i + vec3<i32>(0, 1, 0), period);
    let d = lattice(i + vec3<i32>(1, 1, 0), period);
    let e = lattice(i + vec3<i32>(0, 0, 1), period);
    let g = lattice(i + vec3<i32>(1, 0, 1), period);
    let h = lattice(i + vec3<i32>(0, 1, 1), period);
    let j = lattice(i + vec3<i32>(1, 1, 1), period);
    let ab = mix(a, b, f.x);
    let cd = mix(c, d, f.x);
    let eg = mix(e, g, f.x);
    let hj = mix(h, j, f.x);
    let lower = mix(ab, cd, f.y);
    let upper = mix(eg, hj, f.y);
    let grad_x = mix(mix(b - a, d - c, f.y), mix(g - e, j - h, f.y), f.z);
    let grad_y = mix(cd - ab, hj - eg, f.z);
    let grad_z = upper - lower;
    return vec4<f32>(mix(lower, upper, f.z) - 0.5, vec3<f32>(grad_x, grad_y, grad_z) * df);
}

fn band(position_m: vec3<f32>, pixels_m: f32, period: u32, height_m: f32) -> vec4<f32> {
    let frequency = f32(period) / 65536.0;
    let weight = 1.0 - smoothstep(0.28, 0.92, pixels_m * frequency);
    let sampled = detail(position_m * frequency, period);
    return weight * vec4<f32>(sampled.x, sampled.yzw * frequency * height_m);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var surface = pbr_input_from_standard_material(in, front);
    let p = in.world_position.xyz + phase_m.xyz;
    let pixels_m = max(length(dpdx(p)), length(dpdy(p)));
    let broad = band(p, pixels_m, 64u, 108.0);
    let rock = band(p, pixels_m, 256u, 42.0);
    let grit = band(p, pixels_m, 2048u, 4.3);
    let grains = band(p, pixels_m, 32768u, 0.24);
    let gradient = (broad + rock + grit + grains).yzw;
    let normal = surface.N;
    let tangent_gradient = gradient - normal * dot(normal, gradient);
    surface.N = normalize(normal - tangent_gradient);
    let grain = 1.0 + 0.36 * broad.x + 0.24 * rock.x + 0.17 * grit.x + 0.13 * grains.x;
    surface.material.base_color *= vec4<f32>(vec3<f32>(grain), 1.0);
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(surface, apply_pbr_lighting(surface));
    return out;
}
