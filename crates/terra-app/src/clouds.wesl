// Cloud shell fragment for `clouds.rs`: weather density, lighting and transmittance.
//
// Inputs
//   binding 100  settings { x shell radius (m), y noise phase, z show-above altitude
//                (m above the sea surface), w shell altitude above that surface (m) }
//   vertex       world position, world normal (= planet direction), colour
//                (r cloud fraction, g humidity, b precipitation, a unused) and
//                uv (x east wind, y north wind in m/s)
//   view/lights  current camera and the first directional light (the sun)
//   ATMOSPHERE   optional transmittance LUT, present when atmosphere is enabled
//
// Conventions
//   `up` is the unit radial direction, so the shell is addressed by direction and
//   follows the planet, not the camera. Noise is sampled in a 3D field on that
//   direction and sheared by the climate wind in a local east/north frame; the
//   east vector is length-limited near the poles so the frame never flips.
//
// Visibility and blending
//   The material is alpha-blended and never writes depth. Every rejected fragment
//   returns alpha 0 so the pass stays transparent; this lets Metal discard
//   terrain-occluded fragments before the weather maths runs. Coverage fades in
//   above `settings.z` and at grazing view angles, so the shell disappears when the
//   eye is inside or just above it and has no hard edge at the limb.
//
// Radiance
//   `cloud_light` is a thin-layer approximation. When the atmosphere is on,
//   `direct` is the sun transmittance at the shell and `transmission` is the
//   ratio of shell to eye transmittance, which darkens clouds seen through more
//   air. The result is HDR and is scaled by `view.exposure` exactly once; the
//   `1/pi` factor is the Lambertian normalization of the directional light.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::{view, lights},
};

@if(ATMOSPHERE)
import bevy_pbr::render::pbr_lighting::sample_transmittance_lut;

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> settings: vec4<f32>;

const HASH_X: u32 = 1698816193u;
const HASH_Y: u32 = 661821073u;
const HASH_Z: u32 = 1103515245u;

fn hash(key: u32) -> f32 {
    let h = (key ^ (key >> 16u)) * 2246822519u;
    return f32(h >> 8u) / 16777216.0;
}

fn noise(p: vec3<f32>) -> f32 {
    let i = vec3<u32>(vec3<i32>(floor(p)));
    let f = smoothstep(vec3(0.0), vec3(1.0), fract(p));
    let key = i.x * HASH_X + i.y * HASH_Y + i.z * HASH_Z;
    let a = mix(hash(key), hash(key + HASH_X), f.x);
    let b = mix(hash(key + HASH_Y), hash(key + HASH_Y + HASH_X), f.x);
    let c = mix(hash(key + HASH_Z), hash(key + HASH_Z + HASH_X), f.x);
    let d = mix(hash(key + HASH_Z + HASH_Y), hash(key + HASH_Z + HASH_Y + HASH_X), f.x);
    return mix(mix(a, b, f.y), mix(c, d, f.y), f.z);
}

@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    // This blend pass never writes depth. A transparent return lets Metal
    // reject terrain-occluded fragments before running the weather shader.
    var out: FragmentOutput;
    out.color = vec4(0.0);
    let up = normalize(in.world_normal);
    let footprint = 38.0 * max(length(dpdx(up)), length(dpdy(up)));
    let toward_eye = view.world_position.xyz - in.world_position.xyz;
    let distance = length(toward_eye);
    let ray = toward_eye / max(distance, 1.0);
    let cosine = dot(up, ray);
    // Eye altitude above the sea surface: eye radius minus the shell radius plus the
    // shell altitude. `settings.z` is the altitude at which coverage starts to appear.
    let eye_radius = length(up * settings.x + toward_eye);
    let clearance = eye_radius - settings.x + settings.w;
    let visible = smoothstep(settings.z, settings.z + 3000.0, clearance)
        * smoothstep(0.035, 0.18, cosine);
    if visible <= 0.0 || lights.n_directional_lights == 0u {
        return out;
    }

    // Geographic weather plus a hierarchy of structure below the climate grid.
    // Limit the polar east vector smoothly and let the coarse wind shear the bands.
    // East is +Z cross the radial at the equator; the 0.08 floor keeps the frame
    // finite at the poles instead of letting the direction explode.
    let raw_east = cross(vec3(0.0, 0.0, 1.0), up);
    let east = raw_east / max(length(raw_east), 0.08);
    let wind = east * in.uv.x + cross(up, east) * in.uv.y;
    let p = up * 38.0 + vec3(settings.y, -0.7 * settings.y, 1.1 * settings.y);
    let folded = noise(p * 0.42 - wind * 0.045);
    let bands = noise(p * vec3(0.65, 0.65, 1.8) + folded * 3.2 - wind * 0.06);
    let clusters = noise(p * 3.4 + folded * 3.6 - wind * 0.1);
    let weather = clamp(0.76 * in.color.r + 0.20 * in.color.g + 0.10 * in.color.b, 0.0, 1.0);
    let coarse = 0.52 * bands + 0.40 * clusters + 0.42 * weather;
    // The finer octaves can add at most 0.16 to the coverage signal.
    if coarse < 0.49 {
        return out;
    }
    var details = 0.5;
    if footprint < 0.075 {
        let keep = 1.0 - smoothstep(0.018, 0.075, footprint);
        details = mix(0.5, noise(p * 15.0 + clusters * 1.4), keep);
    }
    var wisps = 0.5;
    if footprint < 0.016 {
        let keep = 1.0 - smoothstep(0.004, 0.016, footprint);
        wisps = mix(0.5, noise(p * 64.0 + details * 2.3), keep);
    }
    let density = smoothstep(0.65, 0.97, coarse + 0.12 * details + 0.04 * wisps);
    let thickness = density * (0.12 + 1.48 * weather + 0.5 * in.color.b);
    let opacity = 0.87 * visible * (1.0 - exp(-thickness / max(cosine, 0.57)));
    if opacity < 0.004 {
        return out;
    }

    let sun = lights.directional_lights[0].direction_to_light;
    let incidence = dot(up, sun);
    let day = smoothstep(-0.035, 0.12, incidence);
    let relief = 0.46 + 0.24 * density + 0.19 * details + 0.11 * wisps;
    var direct = vec3(1.0);
    var transmission = vec3(1.0);
    @if(ATMOSPHERE) {
        direct = sample_transmittance_lut(settings.x, max(0.0, incidence));
        let top = sample_transmittance_lut(eye_radius, dot(normalize(up * settings.x + toward_eye), ray));
        let base = sample_transmittance_lut(settings.x, cosine);
        transmission = clamp(base / max(top, vec3(0.001)), vec3(0.0), vec3(1.0));
    }
    // Thin-layer radiance in HDR. Approximate foreground path radiance as
    // daylight scattered out of the view beam before alpha compositing.
    let cloud_light = day * relief * (0.20 + 0.80 * max(0.0, incidence));
    let haze = day * (1.0 - transmission) * vec3(0.08, 0.19, 0.38);
    let radiance = (direct * transmission * cloud_light + haze)
        * lights.directional_lights[0].color.rgb * 0.3183099;
    out.color = vec4(radiance * view.exposure, opacity);
    return out;
}
