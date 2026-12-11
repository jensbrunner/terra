// Bevy-derived sky composite — MIT, adapted from Bevy 0.20.1 `render_sky.wesl`.
//
// Provenance and license
//   This file is NOT original Terra code. It is a modification of Bevy's
//   `bevy_pbr/src/atmosphere/render_sky.wesl` (Bevy 0.20.1), distributed under the
//   MIT license; the license text ships beside it as `sky_composite.LICENSE-MIT`.
//   Keep this notice and that file with any copy or edit.
//
// Scope
//   This replaces ONLY Bevy's fullscreen sky fragment. `lighting::install` registers
//   it over the `bevy_pbr/atmosphere/render_sky.wesl` embedded-asset path, so the
//   render graph node, scattering model, sky/aerial/transmittance LUTs, bind group
//   layouts, fullscreen vertex shader, depth conventions and dual-source blending
//   all remain Bevy's and must keep matching Bevy's Rust side. Terra-specific visuals
//   belong in `ground_surface.wesl` or `clouds.wesl`, not here.
//
// Terra's change
//   Near the top of the shell the LUT result is blended into
//   `raymarch_atmosphere` (`ray_weight`). The camera-linear LUT would spend slices
//   outside the scattering medium once the eye is close to `atmosphere.outer_radius`,
//   so from 14 km below that radius to 2 km below it, raymarched integration takes
//   over when `rendering_method == 1` (`AtmosphereMode::Raymarched`). The LUT remains
//   the only path at `Max`. Offsets are deliberately negative: `shell_offset` is
//   measured towards the planet centre. A second blend straddles the inner
//   tangent, where the transmittance ratio changes LUT branches.
//
// Derivative note: the sun radiance is sampled outside the branches so derivative-
// based filtering happens in uniform control flow.
import package::atmosphere::{
    bindings::{atmosphere, settings, view},
    bruneton_functions::sample_transmittance_lut_segment,
    functions::{
        direction_world_to_atmosphere, get_view_position, max_atmosphere_distance,
        ndc_to_camera_dist, raymarch_atmosphere, sample_aerial_view_lut,
        sample_sky_view_lut, sample_sun_radiance, sample_transmittance_lut,
        uv_to_ndc, uv_to_ray_direction,
    },
};
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

@if(DUAL_SOURCE_BLENDING)
enable dual_source_blending;

@if(MULTISAMPLED)
@group(0) @binding(13) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(13) var depth_texture: texture_depth_2d;

struct SkyOutput {
    @if(DUAL_SOURCE_BLENDING)
    @location(0) @blend_src(0) inscattering: vec4<f32>,
    @if(DUAL_SOURCE_BLENDING)
    @location(0) @blend_src(1) transmittance: vec4<f32>,
    @if(!DUAL_SOURCE_BLENDING)
    @location(0) inscattering: vec4<f32>,
}

@fragment
fn main(in: FullscreenVertexOutput) -> SkyOutput {
    let depth = textureLoad(depth_texture, vec2<i32>(in.position.xy), 0);
    let sky = depth == 0.0;
    let direction = uv_to_ray_direction(in.uv);
    let eye = get_view_position();
    let radius = length(eye);
    let cosine = dot(direction, eye / radius);
    // Finish the blend within the tenuous upper air. Above the shell the
    // camera-linear LUT would spend slices outside the scattering medium.
    // Smoothstep is 0 at 14 km below the outer radius and 1 at 2 km below it.
    let shell_offset = radius - atmosphere.outer_radius;
    let shell_weight = smoothstep(-14000.0, -2000.0, shell_offset);
    let inner_ratio = min(atmosphere.inner_radius / radius, 1.0);
    let ground_tangent = -sqrt(1.0 - inner_ratio * inner_ratio);
    // The LUT ratio switches integration direction here. The discretized
    // branches can leave a thin coloured stripe across opaque terrain.
    let horizon_weight = 1.0 - smoothstep(0.020, 0.045, abs(cosine - ground_tangent));
    let ray_weight = select(0.0, max(shell_weight, horizon_weight), settings.rendering_method == 1u);
    var distance: f32;
    if sky {
        distance = max_atmosphere_distance(radius, cosine);
    } else {
        distance = ndc_to_camera_dist(vec3(uv_to_ndc(in.uv), depth));
    }
    var scattered = vec3(0.0);
    var transmitted = vec3(1.0);
    if ray_weight < 1.0 {
        if sky {
            scattered = sample_sky_view_lut(radius, direction_world_to_atmosphere(direction));
            transmitted = sample_transmittance_lut(radius, cosine);
        } else {
            scattered = sample_aerial_view_lut(in.uv, distance);
            transmitted = sample_transmittance_lut_segment(radius, cosine, distance);
        }
    }
    if ray_weight > 0.0 {
        let integrated = raymarch_atmosphere(eye, direction, distance, settings.sky_max_samples, in.uv, sky);
        scattered = mix(scattered, integrated.inscattering, ray_weight);
        transmitted = mix(transmitted, integrated.transmittance, ray_weight);
    }
    // Keep derivative-based sun filtering in uniform control flow.
    let sun = sample_sun_radiance(direction);
    scattered = (scattered + select(vec3(0.0), sun * transmitted, sky)) * view.exposure;

    @if(DUAL_SOURCE_BLENDING)
    return SkyOutput(vec4(scattered, 0.0), vec4(transmitted, 1.0));
    @else
    return SkyOutput(vec4(scattered, dot(transmitted, vec3(1.0 / 3.0))));
}
