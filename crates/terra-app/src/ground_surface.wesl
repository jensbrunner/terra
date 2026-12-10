// Terrain fragment for the `GroundSurface` material extension (see `material.rs`).
//
// Inputs
//   binding 100  SurfaceSettings { phase_m, planet_origin_m, inspection_light }
//   binding 101  the 12-layer orbital cube atlas (see `orbital.rs`)
//   binding 102  linear sampler used for every atlas fetch
//   vertex       world position, world normal, and, when present, two UV weight
//                sets and a colour set carrying local albedo/roughness
//
// Atlas addressing
//   The planet direction is `normalize(world_position + planet_origin_m.xyz)`: the
//   render origin is added back before it is used, so f32 render coordinates never
//   decide the sample. Face choice, plane axes and the `>=` tie order are identical
//   to `terra_landscape::Face::coordinates`; changing either side breaks the seam.
//   Plane coordinates are mapped to `0.5 + 0.5 * p` and the per-mip transform
//   `(0.5 + (n - 1) * uv) / n` accounts for first/last texels holding the shared
//   edge centres (`orbital.rs::share_boundaries`). Adjacent mips are blended by the
//   fractional level, because that transform differs per level.
//
// Atlas layers (six faces in `Face::ALL` order, land then water)
//   0-5   land:  rgb = linear reflectance (sRGB-decoded by the format), a = squared
//                perceptual roughness
//   6-11  water: rgb = liquid colour, a = sea-ice fraction (0-1)
//   Water meshes add 6 to the face layer; `planet_origin_m.w > 0.5` selects that path.
//
// Flag lanes (uniform `.w`)
//   phase_m.w          material normals enabled (`--no-material-normals`)
//   planet_origin_m.w  this is a water mesh
//   inspection_light.w procedural detail enabled (`--no-detail`)
//   `length(inspection_light.xyz)` is the inspection weight (0 = normal PBR).
//
// Vertex data contract (supplied by `terra_landscape` painting, when the mesh has it)
//   uv     rock and vegetation cover weights
//   uv_b   soil and ice cover weights
//   color  rgb local albedo, a local roughness (water: water-body roughness, and
//          alpha < 0.49 marks rivers/lakes whose optics must stay local)
//
// The shader degrades by capability, not by option flag: without the vertex
// attributes it draws atlas colour only, and without detail it skips all procedural
// bands. Nothing here reads simulation state directly.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
    mesh_view_bindings::view,
};

struct SurfaceSettings {
    phase_m: vec4<f32>,
    planet_origin_m: vec4<f32>,
    inspection_light: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> settings: SurfaceSettings;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var orbital_atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var orbital_sampler: sampler;

struct AtlasAddress {
    uv: vec2<f32>,
    layer: i32,
}

// Same axis and tie convention as terra_landscape::Face::coordinates.
fn atlas_address(p: vec3<f32>) -> AtlasAddress {
    let a = abs(p);
    var uv: vec2<f32>;
    var layer: i32;
    if a.x >= a.y && a.x >= a.z {
        uv = vec2<f32>(select(-p.y, p.y, p.x >= 0.0), p.z) / a.x;
        layer = select(1, 0, p.x >= 0.0);
    } else if a.y >= a.z {
        uv = vec2<f32>(select(p.x, -p.x, p.y >= 0.0), p.z) / a.y;
        layer = select(3, 2, p.y >= 0.0);
    } else {
        uv = vec2<f32>(select(-p.x, p.x, p.z >= 0.0), p.y) / a.z;
        layer = select(5, 4, p.z >= 0.0);
    }
    return AtlasAddress(0.5 + 0.5 * uv, layer);
}

fn sample_level(address: AtlasAddress, mip: f32) -> vec4<f32> {
    // The edge coordinates are the shared first/last texel centers at each
    // level. This affine transform differs per mip, so blend levels explicitly.
    let n = f32(textureDimensions(orbital_atlas, i32(mip)).x);
    let uv = (0.5 + (n - 1.0) * address.uv) / n;
    return textureSampleLevel(orbital_atlas, orbital_sampler, uv, address.layer, mip);
}

fn sample_atlas(direction: vec3<f32>, footprint: f32, water: bool) -> vec4<f32> {
    // `footprint` is the angular size of one pixel, so multiplying by texels per
    // face gives texels per pixel; the log2 is the ideal mip level.
    let n = f32(textureDimensions(orbital_atlas).x);
    let last = f32(textureNumLevels(orbital_atlas) - 1u);
    let level = clamp(log2(max(footprint * n, 1.0)), 0.0, last);
    var address = atlas_address(direction);
    // Land layers 0-5, water layers 6-11.
    address.layer += select(0, 6, water);
    let lower = floor(level);
    return mix(sample_level(address, lower), sample_level(address, min(lower + 1.0, last)), fract(level));
}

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

// The footprint is taken before material branches to keep derivatives uniform.
fn band(p: vec3<f32>, pixels_m: f32, period: u32, stretch: vec3<f32>, height_m: f32) -> vec4<f32> {
    let frequency = f32(period) / 65536.0;
    let max_axis = max(stretch.x, max(stretch.y, stretch.z));
    let keep = 1.0 - smoothstep(0.22, 0.75, pixels_m * frequency * max_axis);
    if keep == 0.0 {
        return vec4<f32>(0.0);
    }
    let scale = frequency * stretch;
    let sampled = detail(p * scale, period);
    return keep * vec4<f32>(sampled.x, sampled.yzw * scale * height_m);
}

fn ecological_detail(p: vec3<f32>, pixels_m: f32, w: vec4<f32>) -> vec4<f32> {
    let isotropic = vec3<f32>(1.0);
    var signal = vec4<f32>(0.0);
    if w.x > 0.015 {
        // Long fractures, with finer mineral surfaces at walking distance.
        let ledges = band(p, pixels_m, 512u, vec3<f32>(1.0, 1.0, 4.0), 0.18);
        let fractures = band(p + vec3<f32>(23.0, 41.0, 87.0), pixels_m, 16384u,
                             vec3<f32>(1.0, 2.0, 4.0), 0.13);
        signal += w.x * (vec4<f32>(0.58, 1.0, 1.0, 1.0) * ledges
                       + vec4<f32>(0.43, 1.0, 1.0, 1.0) * fractures);
    }
    if w.y > 0.015 {
        // Canopy clumps at survey scale, broken litter and turf at eye height.
        let canopy = band(p + vec3<f32>(183.0, 97.0, 11.0), pixels_m, 4096u, isotropic, 1.35);
        let litter = band(p, pixels_m, 131072u, isotropic, 0.11);
        signal += w.y * (vec4<f32>(0.66, 1.0, 1.0, 1.0) * canopy
                       + vec4<f32>(0.54, 1.0, 1.0, 1.0) * litter);
    }
    if w.z > 0.015 {
        // Ground aggregates have colour variation at larger scales and shallow grit.
        let deposits = band(p + vec3<f32>(99.0, 43.0, 21.0), pixels_m, 2048u, isotropic, 0.0);
        let gravel = band(p + vec3<f32>(53.0, 21.0, 91.0), pixels_m, 65536u,
                          vec3<f32>(1.0, 2.0, 2.0), 0.025);
        let grit = band(p + vec3<f32>(7.0, 19.0, 33.0), pixels_m, 262144u, isotropic, 0.023);
        signal += w.z * (0.31 * deposits + vec4<f32>(0.46, 1.0, 1.0, 1.0) * gravel
                      + vec4<f32>(0.85, 1.0, 1.0, 1.0) * grit);
    }
    if w.w > 0.015 {
        let ice = band(p, pixels_m, 2048u, vec3<f32>(2.0, 1.0, 4.0), 0.014);
        signal += w.w * vec4<f32>(0.12, 1.0, 1.0, 1.0) * ice;
    }
    return signal;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var surface = pbr_input_from_standard_material(in, front);
    let position = in.world_position.xyz;
    let radial = normalize(position + settings.planet_origin_m.xyz);
    let footprint = max(length(dpdx(radial)), length(dpdy(radial)));
    let water = settings.planet_origin_m.w > 0.5;
    let texel = sample_atlas(radial, footprint, water);
    let unlit = (surface.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) != 0u;
    let inspection = clamp(length(settings.inspection_light.xyz), 0.0, 1.0);
    let distance_m = length(position - view.world_position.xyz);
    let has_detail = settings.inspection_light.w > 0.5;
    let p = position + settings.phase_m.xyz;
    let pixels_m = max(length(dpdx(p)), length(dpdy(p)));

    if water {
        let local = (1.0 - inspection) * (1.0 - smoothstep(2000.0, 18000.0, distance_m));
        var liquid = texel.rgb;
        var sea_ice = texel.a;
        var roughness = 0.57;
        @if(VERTEX_COLORS) {
            // Vertex alpha carries the water-body roughness. For rivers and
            // lakes keep local optics even where the ocean atlas has no support.
            let inland = in.color.a < 0.49;
            liquid = mix(liquid, in.color.rgb, select(local, 1.0, inland));
            roughness = mix(roughness, in.color.a, select(local, 1.0, inland));
            sea_ice *= select(1.0, 0.0, inland);
        }
        surface.material.base_color = vec4<f32>(mix(liquid, vec3<f32>(0.63, 0.75, 0.81), sea_ice), 1.0);
        surface.material.perceptual_roughness = mix(roughness, 0.84, sea_ice);
        if has_detail && local > 0.0 && !unlit {
            // Filter separate, irregular slope bands in metric world coordinates.
            let broad = band(p, pixels_m, 2048u, vec3<f32>(1.0, 2.0, 1.0), 0.60).yzw;
            let fine = band(p + vec3<f32>(19.0, 37.0, 71.0), pixels_m, 16384u,
                            vec3<f32>(2.0, 1.0, 1.0), 0.07).yzw;
            let slope = (broad + fine) * (1.0 - sea_ice);
            surface.N = normalize(surface.N - settings.phase_m.w * local * (slope - dot(slope, radial) * radial));
        }
    } else {
        var albedo = texel.rgb;
        // The atlas stores squared roughness so colour and roughness can be mixed
        // with the same linear weights; undo the square once, at the end.
        var roughness_sq = texel.a;
        @if(VERTEX_UVS_A && VERTEX_UVS_B && VERTEX_COLORS) {
            let local = (1.0 - inspection) * (1.0 - smoothstep(35000.0, 105000.0, distance_m))
                * (1.0 - smoothstep(70.0, 200.0, pixels_m));
            albedo = mix(albedo, in.color.rgb, local);
            roughness_sq = mix(roughness_sq, in.color.a, local);
            if has_detail && local > 0.0 {
                let weights = vec4<f32>(in.uv, in.uv_b);
                let signal = ecological_detail(p, pixels_m, weights);
                albedo *= 1.0 + local * signal.x;
                let unresolved = smoothstep(0.06, 0.32, pixels_m);
                roughness_sq += 0.022 * local * unresolved * dot(weights.xyz, weights.xyz);
                // One world-space gradient projected onto the geometric tangent plane.
                // The cap bounds fine-detail tilt even at the shadow terminator.
                let n = surface.N;
                let tangent = signal.yzw - dot(signal.yzw, n) * n;
                let capped = tangent * min(1.0, 0.16 / max(length(tangent), 0.00001));
                surface.N = normalize(n - settings.phase_m.w * local * capped);
            }
        }
        surface.material.base_color = vec4<f32>(albedo, 1.0);
        surface.material.perceptual_roughness = sqrt(clamp(roughness_sq, 0.08, 1.0));
    }

    var color = surface.material.base_color;
    if !unlit {
        if inspection > 0.0 {
            // Orbital inspection shading: a fixed studio key light plus local relief
            // from the perturbed normal. The relief term is clamped so fine detail
            // cannot punch through the terminator.
            let light = normalize(settings.inspection_light.xyz);
            let incidence = dot(radial, light);
            let relief = clamp(1.55 * dot(surface.N - radial, light), -0.21, 0.21);
            let shade = 0.72 + 0.40 * max(incidence, 0.0) + relief;
            color = vec4<f32>(shade * color.rgb, color.a);
            if inspection < 0.999 {
                color = mix(apply_pbr_lighting(surface), color, inspection);
            }
        } else {
            color = apply_pbr_lighting(surface);
        }
    }
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(surface, color);
    return out;
}
