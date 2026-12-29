// Terrain fragment for the `GroundSurface` material extension (see `material.rs`).
//
// Inputs
//   binding 100  SurfaceSettings (origin, lighting and atlas metadata)
//   binding 101  the 12-layer orbital cube atlas (see `orbital.rs`)
//   binding 102  linear sampler used for every atlas fetch
//   binding 103  the regional land clipmap
//   binding 104/105  periodic ground detail layers and repeating sampler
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
//   cut_m.x            refined terrain is resident
//   cut_m.y            committed atlas texel size in metres
//
// Solid vertices carry linear albedo and squared roughness in colour, plus
// rock/vegetation and soil/sample spacing in the two UV interpolators.
// Water vertices carry liquid colour and water-body roughness in colour.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
    mesh_view_bindings::{view, lights},
};

struct SurfaceSettings {
    phase_m: vec4<f32>,
    planet_origin_m: vec4<f32>,
    inspection_light: vec4<f32>,
    cut_m: vec4<f32>,
    region_uv: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> settings: SurfaceSettings;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var orbital_atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var orbital_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103)
var regional_atlas: texture_2d<f32>;

@group(constants::MATERIAL_BIND_GROUP) @binding(104)
var ground_detail_atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var ground_detail_sampler: sampler;

struct AtlasAddress {
    uv: vec2<f32>,
    layer: i32,
    face: i32,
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
    return AtlasAddress(0.5 + 0.5 * uv, layer, layer);
}

fn sample_level(address: AtlasAddress, mip: f32) -> vec4<f32> {
    // The edge coordinates are the shared first/last texel centers at each
    // level. This affine transform differs per mip, so blend levels explicitly.
    let n = f32(textureDimensions(orbital_atlas, i32(mip)).x);
    let uv = (0.5 + (n - 1.0) * address.uv) / n;
    return textureSampleLevel(orbital_atlas, orbital_sampler, uv, address.layer, mip);
}

fn sample_global(direction: vec3<f32>, footprint: f32, water: bool) -> vec4<f32> {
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

fn sample_atlas(direction: vec3<f32>, footprint: f32, distance_m: f32, water: bool) -> vec4<f32> {
    let global = sample_global(direction, footprint, water);
    // The clipmap holds land only; water meshes always use the global atlas.
    if water {
        return global;
    }
    // `cut_m.z == face + 1` enables the regional clipmap for that face. Outside
    // the window, on another face, or with no clipmap committed, use the global
    // 512 atlas; this is the Max/horizon fallback.
    // At wide range the global mip already resolves the visible detail. Leaving
    // the regional window out also avoids marking its footprint on the globe.
    let near = 1.0 - smoothstep(140000.0, 420000.0, distance_m);
    if settings.cut_m.z < 0.5 || near <= 0.0 {
        return global;
    }
    let face = i32(settings.cut_m.z) - 1;
    var address = atlas_address(direction);
    if address.face != face {
        return global;
    }
    let min_uv = settings.region_uv.xy;
    let max_uv = settings.region_uv.zw;
    if any(address.uv < min_uv) || any(address.uv > max_uv) {
        return global;
    }
    let local = (address.uv - min_uv) / (max_uv - min_uv);
    let last = f32(textureNumLevels(regional_atlas) - 1u);
    let texel_angle = max(settings.cut_m.w, 0.00000001);
    let mip = clamp(log2(max(footprint / texel_angle, 1.0)), 0.0, last);
    let regional = textureSampleLevel(regional_atlas, orbital_sampler, local, mip);
    // Feather a few percent of the window into the global atlas so the clipmap
    // boundary does not draw a hard square.
    let edge = min(min(local.x, 1.0 - local.x), min(local.y, 1.0 - local.y));
    return mix(global, regional, near * smoothstep(0.0, 0.07, edge));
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
        // Broad rock faces, fractured blocks and centimetre mineral grain.
        let outcrop = band(p, pixels_m, 256u, isotropic, 2.6);
        let fractures = band(p + vec3<f32>(23.0, 41.0, 87.0), pixels_m, 8192u,
                             isotropic, 0.39);
        let crystals = band(p, pixels_m, 524288u, isotropic, 0.020);
        signal += w.x * (vec4<f32>(0.62, 1.0, 1.0, 1.0) * outcrop
                       + vec4<f32>(0.85, 1.0, 1.0, 1.0) * fractures
                       + vec4<f32>(0.70, 1.0, 1.0, 1.0) * crystals);
    }
    if w.y > 0.015 {
        // Woodland clumps at survey scale and mottled turf at eye height.
        let groves = band(p, pixels_m, 128u, isotropic, 23.0);
        let canopy = band(p + vec3<f32>(183.0, 97.0, 11.0), pixels_m, 4096u, isotropic, 1.35);
        let litter = band(p, pixels_m, 131072u, isotropic, 0.12);
        let blades = band(p + vec3<f32>(7.0, 19.0, 33.0), pixels_m, 1048576u, isotropic, 0.010);
        signal += w.y * (vec4<f32>(0.51, 1.0, 1.0, 1.0) * groves
                       + vec4<f32>(0.83, 1.0, 1.0, 1.0) * canopy
                       + vec4<f32>(0.57, 1.0, 1.0, 1.0) * litter
                       + vec4<f32>(0.54, 1.0, 1.0, 1.0) * blades);
    }
    if w.z > 0.015 {
        let deposits = band(p + vec3<f32>(99.0, 43.0, 21.0), pixels_m, 512u, isotropic, 0.9);
        let soil = band(p, pixels_m, 8192u, isotropic, 0.22);
        let gravel = band(p + vec3<f32>(53.0, 21.0, 91.0), pixels_m, 131072u, isotropic, 0.050);
        let grit = band(p + vec3<f32>(7.0, 19.0, 33.0), pixels_m, 1048576u, isotropic, 0.012);
        signal += w.z * (vec4<f32>(0.38, 1.0, 1.0, 1.0) * deposits
                       + vec4<f32>(0.56, 1.0, 1.0, 1.0) * soil
                       + vec4<f32>(0.77, 1.0, 1.0, 1.0) * gravel
                       + vec4<f32>(0.64, 1.0, 1.0, 1.0) * grit);
    }
    if w.w > 0.015 {
        let ice = band(p, pixels_m, 2048u, vec3<f32>(2.0, 1.0, 4.0), 0.29);
        let crust = band(p, pixels_m, 262144u, isotropic, 0.012);
        signal += w.w * (vec4<f32>(0.22, 1.0, 1.0, 1.0) * ice + 0.44 * crust);
    }
    return signal;
}

struct GroundDetail {
    // Relative colour in RGB and contact occlusion in alpha.
    surface: vec4<f32>,
    // World-space height gradient in XYZ, perceptual roughness in alpha.
    relief: vec4<f32>,
}

fn ground_layer(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, layer: i32, variation: f32) -> GroundDetail {
    // The two projections tile at 4 and 8 m. Rotate the larger projection by
    // 90 degrees and offset it to break up repeated clast silhouettes.
    let uv = p * 0.25;
    let coarse_uv = vec2<f32>(-p.y, p.x) * 0.125 + vec2<f32>(0.43, 0.72);
    let fine = textureSampleGrad(ground_detail_atlas, ground_detail_sampler, uv,
                                 layer, dx * 0.25, dy * 0.25);
    let relief = textureSampleGrad(ground_detail_atlas, ground_detail_sampler, uv,
                                   layer + 1, dx * 0.25, dy * 0.25);
    let coarse_dx = vec2<f32>(-dx.y, dx.x) * 0.125;
    let coarse_dy = vec2<f32>(-dy.y, dy.x) * 0.125;
    let coarse = textureSampleGrad(ground_detail_atlas, ground_detail_sampler, coarse_uv,
                                   layer, coarse_dx, coarse_dy);
    let broad_relief = textureSampleGrad(ground_detail_atlas, ground_detail_sampler, coarse_uv,
                                         layer + 1, coarse_dx, coarse_dy);
    let fine_gradient = 4.0 * (relief.xy - 0.5);
    let broad_gradient = 2.0 * vec2<f32>(broad_relief.y - 0.5, 0.5 - broad_relief.x);
    return GroundDetail(
        mix(fine, coarse, variation),
        vec4<f32>(mix(fine_gradient, broad_gradient, variation), 0.0,
                  mix(relief.z, broad_relief.z, variation)),
    );
}

fn ground_plane(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>,
                materials: vec4<f32>, variation: f32) -> GroundDetail {
    var result = GroundDetail(vec4<f32>(0.0), vec4<f32>(0.0));
    for (var i = 0; i < 4; i += 1) {
        let weight = materials[i];
        if weight > 0.0 {
            let layer = ground_layer(p, dx, dy, 2 * i, variation);
            result.surface += weight * layer.surface;
            result.relief += weight * layer.relief;
        }
    }
    return result;
}

fn ground_material(p: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, normal: vec3<f32>,
                   weights: vec4<f32>, variation: f32) -> GroundDetail {
    var faces = pow(abs(normal), vec3<f32>(6.0));
    faces = max(faces - 0.024, vec3<f32>(0.0));
    faces /= dot(faces, vec3<f32>(1.0));
    var materials = max(weights - 0.04, vec4<f32>(0.0));
    materials /= dot(materials, vec4<f32>(1.0));
    var result = GroundDetail(vec4<f32>(0.0), vec4<f32>(0.0));
    if faces.x > 0.0 {
        let yz = ground_plane(p.yz, dx.yz, dy.yz, materials, variation);
        result.surface += faces.x * yz.surface;
        result.relief += faces.x * yz.relief.zxyw;
    }
    if faces.y > 0.0 {
        let zx = ground_plane(p.zx, dx.zx, dy.zx, materials, variation);
        result.surface += faces.y * zx.surface;
        result.relief += faces.y * zx.relief.yzxw;
    }
    if faces.z > 0.0 {
        let xy = ground_plane(p.xy, dx.xy, dy.xy, materials, variation);
        result.surface += faces.z * xy.surface;
        result.relief += faces.z * xy.relief;
    }
    return result;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var surface = pbr_input_from_standard_material(in, front);
    let position = in.world_position.xyz;
    let radial = normalize(position + settings.planet_origin_m.xyz);
    // Capped anisotropic footprint: the geometric mean filters at least the
    // minor screen axis, while the 2x clamp stops the major axis from aliasing
    // where the surface is strongly foreshortened.
    let fx = max(length(dpdx(radial)), 0.00000001);
    let fy = max(length(dpdy(radial)), 0.00000001);
    let footprint = min(sqrt(fx * fy), min(fx, fy) * 2.0);
    let water = settings.planet_origin_m.w > 0.5;
    let distance_m = length(position - view.world_position.xyz);
    let texel = sample_atlas(radial, footprint, distance_m, water);
    let unlit = (surface.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) != 0u;
    let inspection = clamp(length(settings.inspection_light.xyz), 0.0, 1.0);
    let has_detail = settings.inspection_light.w > 0.5 && settings.cut_m.x > 0.5;
    // Procedural normal bands are world-space contours; at grazing incidence
    // they read as corduroy. Fade relief detail, not albedo, as N·V falls.
    let view_dir = normalize(view.world_position.xyz - position);
    let normal_facing = smoothstep(0.15, 0.45, abs(dot(surface.N, view_dir)));
    let p = position + settings.phase_m.xyz;
    let position_dx = dpdx(position);
    let position_dy = dpdy(position);
    let pixels_m = max(length(position_dx), length(position_dy));

    if water {
        let local = (1.0 - inspection) * (1.0 - smoothstep(2000.0, 18000.0, distance_m));
        var liquid = texel.rgb;
        var sea_ice = texel.a;
        var roughness = 0.46;
        @if(VERTEX_COLORS) {
            // Vertex alpha carries the water-body roughness. For rivers and
            // lakes keep local optics even where the ocean atlas has no support.
            let inland = in.color.a < 0.49;
            liquid = mix(liquid, in.color.rgb, select(local, 1.0, inland));
            roughness = mix(roughness, in.color.a, select(local, 1.0, inland));
            sea_ice *= select(1.0, 0.0, inland);
        }
        if has_detail && !unlit {
            let sun = lights.directional_lights[0];
            let daylight = smoothstep(-0.05, 0.25, dot(radial, sun.direction_to_light))
                * step(0.001, length(sun.color.rgb));
            if local > 0.0 {
                // Separate swell and ripple scales, both anchored across rebases.
                let swell = band(p, pixels_m, 1024u, vec3<f32>(1.0, 2.0, 1.0), 1.25).yzw;
                let ripples = band(p + vec3<f32>(19.0, 37.0, 71.0), pixels_m, 16384u,
                                   vec3<f32>(2.0, 1.0, 1.0), 0.15).yzw;
                let slope = (swell + ripples) * (1.0 - sea_ice);
                surface.N = normalize(surface.N - settings.phase_m.w * local * (slope - dot(slope, radial) * radial));
            }
            // An analytical sky reflection brings out water at grazing angles.
            // Standard PBR still supplies the directional sun reflection.
            let specular = step(0.001, length(surface.material.reflectance));
            let grazing = pow(1.0 - clamp(dot(surface.N, view_dir), 0.0, 1.0), 5.0);
            let reflected = reflect(-view_dir, surface.N);
            let sky = mix(vec3<f32>(0.21, 0.33, 0.43), vec3<f32>(0.05, 0.15, 0.29),
                          smoothstep(0.0, 0.63, dot(radial, reflected)));
            liquid = mix(liquid, sky, specular * daylight * (1.0 - sea_ice) * (0.09 + 0.75 * grazing));
        }
        surface.material.base_color = vec4<f32>(mix(liquid, vec3<f32>(0.58, 0.71, 0.80), sea_ice), 1.0);
        surface.material.perceptual_roughness = mix(roughness, 0.84, sea_ice);
    } else {
        var albedo = texel.rgb;
        // The atlas stores squared roughness so colour and roughness can be mixed
        // with the same linear weights; undo the square once, at the end.
        var roughness_sq = texel.a;
        @if(VERTEX_UVS_A && VERTEX_UVS_B && VERTEX_COLORS) {
            // Stitched vertices share the same sampling tier. Use that spacing
            // instead of the finest patch in the entire view.
            let spacing_m = in.uv_b.y;
            let near = 1.0 - smoothstep(85000.0, 410000.0, distance_m);
            let atlas_density = near * (1.0 - smoothstep(0.75, 1.8, spacing_m / settings.cut_m.y));
            let visible_detail = 1.0 - smoothstep(1.1, 3.0, pixels_m / spacing_m);
            let local = atlas_density * visible_detail;
            albedo = mix(albedo, in.color.rgb, local);
            roughness_sq = mix(roughness_sq, in.color.a, local);

            if has_detail && atlas_density > 0.0 {
                let exposed = vec3<f32>(in.uv, in.uv_b.x);
                let cold = clamp(1.0 - dot(exposed, vec3<f32>(1.0)), 0.0, 1.0);
                let weights = vec4<f32>(exposed, cold);
                let ground_weight = 1.0 - smoothstep(90.0, 340.0, distance_m);
                let signal = ecological_detail(p, pixels_m, weights);
                albedo *= 1.0 + atlas_density * signal.x * (1.0 - 0.72 * ground_weight);
                // Soil, litter and exposed stone retain contrast when finer
                // material features are filtered out by the footprint.
                let patches = band(p + vec3<f32>(61.0, 93.0, 79.0), pixels_m, 1024u,
                                   vec3<f32>(1.0), 0.0).x;
                let warmth = 0.78 * exposed.z + 0.51 * exposed.y + 0.24 * exposed.x;
                albedo *= vec3<f32>(1.0) + atlas_density * warmth * patches * vec3<f32>(0.64, 0.32, -0.31);
                let n = surface.N;
                let geometric_slope = 1.0 - dot(n, radial);
                let bare_face = smoothstep(0.008, 0.09, geometric_slope) * (1.0 - cold);
                albedo = mix(albedo, albedo * vec3<f32>(0.84, 0.87, 0.94), atlas_density * bare_face);
                let tangent = signal.yzw - dot(signal.yzw, n) * n;
                let capped = tangent * min(1.0, 0.39 / max(length(tangent), 0.00001));
                surface.N = normalize(n - settings.phase_m.w * atlas_density * normal_facing * capped);
                surface.diffuse_occlusion *= 1.0 + atlas_density * min(0.0, signal.x) * 0.48;

                if ground_weight > 0.0 {
                    // Wrap the origin before adding it to the render position to
                    // preserve millimetre precision at walking height.
                    let origin_phase = settings.phase_m.xyz - 8.0 * floor(settings.phase_m.xyz * 0.125);
                    let material_p = position + origin_phase;
                    let variation = 0.42 + band(p, pixels_m, 2048u, vec3<f32>(1.0), 0.0).x * 0.67;
                    let patches_m = band(p + vec3<f32>(41.0, 57.0, 79.0), pixels_m, 8192u,
                                         vec3<f32>(1.0), 0.0).x;
                    let turf_patch = smoothstep(-0.21, 0.24, patches_m);
                    // Keep small patches of turf and exposed earth legible
                    // within the broader ecological mixture.
                    let mosaic = max(weights * vec4<f32>(1.08, 0.38 + 2.25 * turf_patch, 1.74 - 1.27 * turf_patch, 1.0),
                                     vec4<f32>(0.00001));
                    let detail = ground_material(material_p, position_dx, position_dy, n,
                                                 mosaic / dot(mosaic, vec4<f32>(1.0)), variation);
                    let blend = ground_weight * atlas_density;
                    let tint = max(vec3<f32>(0.25), vec3<f32>(1.0) + 2.88 * (detail.surface.rgb - 0.45));
                    let filled = mix(albedo * tint, detail.surface.rgb * 0.43, (1.0 - cold) * 0.45);
                    albedo = mix(albedo, filled * mix(0.53, 1.0, detail.surface.a), blend);
                    surface.diffuse_occlusion *= mix(1.0, detail.surface.a, blend);
                    roughness_sq = mix(roughness_sq, detail.relief.w * detail.relief.w, blend);
                    let gradient = detail.relief.xyz - dot(detail.relief.xyz, n) * n;
                    let bump = gradient * min(1.0, 0.73 / max(length(gradient), 0.00001));
                    let incidence = smoothstep(0.025, 0.20, abs(dot(n, view_dir)));
                    surface.N = normalize(surface.N - settings.phase_m.w * blend * incidence * bump);
                }
            }
        }
        if has_detail {
            // Orbital-scale detail is independent of the colour source: the
            // 32.8 km / 8.2 km / 2.05 km bands (powers of two keep the lattice
            // wrap valid) add coherent midsize structure even where the atlas
            // supplies albedo.
            let b2 = band(p + vec3<f32>(11.0, 29.0, 47.0), pixels_m, 2u,
                          vec3<f32>(1.0), 0.0);
            let b8 = band(p + vec3<f32>(101.0, 7.0, 53.0), pixels_m, 8u,
                          vec3<f32>(1.0, 1.0, 1.0), 420.0);
            let b32 = band(p + vec3<f32>(31.0, 71.0, 13.0), pixels_m, 32u,
                           vec3<f32>(1.0, 1.0, 1.0), 260.0);
            // 0.25–4 km mid-scale: this is the band the 290 km and 10 km views
            // were missing. The footprint filter drops each band as it goes below
            // Nyquist, so the 12,000 km view keeps only b2/b8/b32.
            let m16 = band(p + vec3<f32>(17.0, 3.0, 61.0), pixels_m, 16u,
                           vec3<f32>(1.0, 1.0, 1.0), 620.0);
            let m64 = band(p + vec3<f32>(67.0, 23.0, 5.0), pixels_m, 64u,
                           vec3<f32>(1.0, 1.0, 1.0), 320.0);
            let m128 = band(p + vec3<f32>(37.0, 89.0, 41.0), pixels_m, 128u,
                            vec3<f32>(1.0, 1.0, 1.0), 190.0);
            let m256 = band(p + vec3<f32>(7.0, 53.0, 97.0), pixels_m, 256u,
                            vec3<f32>(1.0, 1.0, 1.0), 90.0);
            albedo *= 1.0 + 0.15 * (b2.x + 0.70 * b8.x + 0.50 * b32.x)
                + 0.08 * (m16.x + 0.8 * m64.x + 0.6 * m128.x + 0.3 * m256.x);
            // The 2-cell level-2 lattice gives a visible axis-aligned shade grid
            // at the 12,000 km footprint, so only the finer bands tilt normals.
            // Mid-scale normals are for coarse footprints (290 km and wider).
            // At 10 km the pixel footprint is a few metres and these world-space
            // bands would read as horizontal contour stripes at grazing angles.
            let mid_weight = smoothstep(25.0, 120.0, pixels_m);
            let orbital_normal_weight = smoothstep(20.0, 80.0, pixels_m);
            let relief = orbital_normal_weight * (0.70 * b8 + 0.50 * b32)
                + mid_weight * (0.9 * m16 + 0.7 * m64 + 0.5 * m128 + 0.25 * m256);
            let n = surface.N;
            let tangent = relief.yzw - dot(relief.yzw, n) * n;
            let capped = tangent * min(1.0, 0.14 / max(length(tangent), 0.00001));
            surface.N = normalize(n - settings.phase_m.w * normal_facing * capped);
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
            let relief = clamp(1.70 * dot(surface.N - radial, light), -0.26, 0.26);
            let day = smoothstep(-0.20, 0.24, incidence);
            let shade = 0.43 + 0.71 * sqrt(max(incidence, 0.0)) + relief * day;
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
