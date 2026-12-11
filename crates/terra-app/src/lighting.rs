//! Atmosphere, sun-following ambient fill and shadow-cascade anchoring.
//!
//! This module ties three presentation systems to one authority: the displayed
//! snapshot's sea datum. The atmosphere shell is centred on the *sea surface* (not
//! the planet radius), the aerial-view range and ambient fill are functions of the
//! camera's height above that surface, and the aircraft shadow cascades only exist
//! while the camera is in flight.
//!
//! # Atmosphere
//!
//! [`earth_medium`] keeps Bevy's Earth scattering medium but rescales its falloff
//! terms to 8 km and 1.2 km and adds a broad ozone tent 25 km above the datum.
//! [`atmosphere`] builds a shell from [`LOWER_BOUND_M`] below to [`TOP_M`] above the
//! surface: the lower bound is negative on purpose so rays near sea level are
//! covered, and the medium's parameter range spans exactly [`MEDIUM_HEIGHT_M`].
//! [`update`] moves that shell whenever the sea datum changes.
//!
//! # Rendering method (and the `Max` cut)
//!
//! `AtmosphereMode::Raymarched` is the normal path. At `Max` the camera switches to
//! `AtmosphereMode::LookupTexture`, and the aerial LUT distance becomes a fixed
//! 140 km rather than growing with altitude. [`install`] additionally
//! replaces Bevy's fullscreen sky fragment with `sky_composite.wesl`, which blends
//! the LUT into a raymarch near the shell boundary.
//!
//! # Sun, ambient and shadows
//!
//! The sun *direction* is owned by `main.rs`; this module reads it for ambient and
//! shadow decisions. [`sky_fill`] is a cheap local approximation of sky irradiance:
//! a twilight shoulder around the terminator and a fade with altitude so it cannot
//! light the far night side. Shadow cascades are swapped between [`local_shadows`]
//! (2 km) and [`aircraft_shadows`] (42 km) by mode and altitude, never at `Max`, and
//! [`anchor_cascades`] snaps each cascade centre to a planet-fixed texel grid so
//! shadows do not swim when [`Origin`] rebases.
//!
//! See `docs/05-rendering-app.md` §6 and `docs/02-architecture.md` (`Origin`).

use bevy::{
    asset::io::embedded::EmbeddedAssetRegistry,
    light::{
        Atmosphere, CascadeShadowConfig, CascadeShadowConfigBuilder, Cascades,
        SimulationLightSystems,
        atmosphere::{Falloff, ScatteringMedium},
    },
    pbr::{AtmosphereMode, AtmosphereSettings},
    prelude::*,
};
use terra_core::PLANET_RADIUS_M;

use crate::{
    Atlas, CameraRig, Origin, PlanetAtmosphere, PlayerCamera, RenderOptions, Speed, TerrainView,
};

/// How far the atmosphere shell starts below the sea datum, in metres.
///
/// Negative inset: a ray at sea level must still be inside the medium.
const LOWER_BOUND_M: f32 = 9_000.0;
/// Height of the shell top above the sea datum, in metres.
const TOP_M: f32 = 92_000.0;
/// Normalized parameter span of the medium: `TOP_M + LOWER_BOUND_M`.
const MEDIUM_HEIGHT_M: f32 = LOWER_BOUND_M + TOP_M;
/// First cascade far bound of the flight rig when long aircraft shadows are active.
const AIRCRAFT_FIRST_CASCADE_M: f32 = 128.0;

/// Earth-like scattering medium with Terra's metre-scale layers.
///
/// Terms 0 and 1 get exponential falloff at 8 km and 1.2 km; term 2 becomes the
/// ozone tent. Heights are clamped at zero below the datum, so the curve is defined
/// for every ray origin in the shell.
fn earth_medium() -> ScatteringMedium {
    let mut medium = ScatteringMedium::earth(256, 128);
    for (term, scale_m) in medium.terms.iter_mut().zip([8_000.0, 1_200.0]) {
        term.falloff = Falloff::from_curve(FunctionCurve::new(Interval::UNIT, move |p| {
            let height_m = TOP_M - p * MEDIUM_HEIGHT_M;
            (-height_m.max(0.0) / scale_m).exp()
        }));
    }
    // Clear survey air retains depth cues without obscuring the near ridges.
    medium.terms[0].scattering *= 0.75;
    medium.terms[1].scattering *= 0.62;
    medium.terms[1].absorption *= 0.62;
    // A broad ozone layer centred 25 km above the sea datum.
    medium.terms[2].falloff = Falloff::Tent {
        center: (TOP_M - 25_000.0) / MEDIUM_HEIGHT_M,
        width: 30_000.0 / MEDIUM_HEIGHT_M,
    };
    medium
}

/// Planetary [`Atmosphere`] for the spawn-time sea datum.
///
/// [`update`] re-fits the radii to the displayed sea datum every frame; this
/// function only supplies the initial shell, medium and ground albedo.
pub fn atmosphere(media: &mut Assets<ScatteringMedium>) -> Atmosphere {
    Atmosphere {
        inner_radius: PLANET_RADIUS_M as f32 - LOWER_BOUND_M,
        outer_radius: PLANET_RADIUS_M as f32 + TOP_M,
        ground_albedo: Vec3::new(0.20, 0.24, 0.16),
        ..Atmosphere::earth(media.add(earth_medium()))
    }
}

/// Short cascade range for orbit and ground: 2 km, 32 m first bound.
pub fn local_shadows() -> CascadeShadowConfig {
    CascadeShadowConfigBuilder {
        first_cascade_far_bound: 32.0,
        maximum_distance: 2_000.0,
        ..default()
    }
    .build()
}

/// Long cascade range for low flight: 42 km with 30% overlap between cascades.
fn aircraft_shadows() -> CascadeShadowConfig {
    CascadeShadowConfigBuilder {
        first_cascade_far_bound: AIRCRAFT_FIRST_CASCADE_M,
        maximum_distance: 42_000.0,
        overlap_proportion: 0.30,
        ..default()
    }
    .build()
}

/// The two atmosphere resources the frame view must touch.
///
/// The planetary shell (`Atmosphere`) and the camera's `AtmosphereSettings` are
/// separate components; bundling them keeps [`update`] to one system parameter.
#[derive(bevy::ecs::system::SystemParam)]
pub struct LightingView<'w, 's> {
    atmosphere: Query<'w, 's, &'static mut Atmosphere, With<PlanetAtmosphere>>,
    camera: Single<'w, 's, &'static mut AtmosphereSettings, With<PlayerCamera>>,
}

/// Re-fit atmosphere, ambient light and shadow cascades to the displayed frame.
///
/// Runs after `update_sun` in the chained `Update` sequence, so the light direction
/// it reads is this frame's. Returns early while nothing has been published; the
/// spawn-time shell and local cascades remain in effect until then.
pub fn update(
    options: Res<RenderOptions>,
    atlas: Res<Atlas>,
    rig: Res<CameraRig>,
    terrain: Res<TerrainView>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut light: Single<(&Transform, &mut CascadeShadowConfig), With<DirectionalLight>>,
    mut view: LightingView,
) {
    // The drawn cut is the authority for what the camera is actually above; before
    // the first cut exists, fall back to the newest publication so the sky is lit.
    let Some(world) = terrain.world().or(atlas.latest.snapshot.as_deref()) else {
        return;
    };
    let max = atlas.latest.speed == Speed::Max;
    // Atmosphere and altitude are measured from the sea surface, not mean radius.
    let sea_radius = PLANET_RADIUS_M + world.sea_level_m;
    if options.atmosphere {
        // Move the whole shell with the sea datum so sea-level rays stay inside it
        // for every world, including high-sea and glaciated ones.
        let inner_radius = sea_radius as f32 - LOWER_BOUND_M;
        for mut atm in &mut view.atmosphere {
            if atm.inner_radius != inner_radius {
                atm.inner_radius = inner_radius;
                atm.outer_radius = sea_radius as f32 + TOP_M;
            }
        }
    }

    let height = (rig.eye_m.length() - sea_radius).max(0.0);
    if options.atmosphere {
        let camera = &mut view.camera;
        // The sky composite blends into the shell-clipped integration before
        // the camera exits the atmosphere. Max requests the LUT at all heights.
        let method = if max {
            AtmosphereMode::LookupTexture
        } else {
            AtmosphereMode::Raymarched
        };
        if std::mem::discriminant(&camera.rendering_method) != std::mem::discriminant(&method) {
            camera.rendering_method = method;
        }
        // Higher cameras need a longer aerial-view range; the LUT has a fixed 140 km
        // range at Max because that path has no raymarched fallback.
        let range = if max {
            140_000.0
        } else {
            (110_000.0 + height * 28.0).min(420_000.0) as f32
        };
        // Reassign only on a real change: it is a component write that would
        // otherwise re-prepare the view every frame.
        if (camera.aerial_view_lut_max_distance - range).abs() > 2_000.0 {
            camera.aerial_view_lut_max_distance = range;
        }
    }

    let (transform, ref mut cascades) = *light;
    // Light `back()` points away from the sun, so this is the cosine of the sun's
    // elevation at the camera's site.
    let incidence = transform.back().as_dvec3().dot(rig.direction);
    let brightness = if options.ambient {
        sky_fill(incidence, height)
    } else {
        0.0
    };
    if ambient.brightness != brightness {
        ambient.brightness = brightness;
    }

    // The cascade config is identified by its first bound: 128 m means the aircraft
    // rig is installed, 32 m means the local rig. `want_long` needs shadows enabled,
    // the long-shadow option, not Max, flight mode, and a 1.2 km (or 1.8 km when
    // switching back) to 60 km altitude band. The asymmetric band is hysteresis.
    let long = cascades.bounds.first() == Some(&AIRCRAFT_FIRST_CASCADE_M);
    let want_long = options.shadows
        && options.long_shadows
        && !max
        && rig.mode == crate::Mode::Flight
        && ((if long { 1_200.0 } else { 1_800.0 })..60_000.0).contains(&rig.altitude_m);
    if long != want_long {
        **cascades = if want_long {
            aircraft_shadows()
        } else {
            local_shadows()
        };
    }
}

/// Diffuse sky fill from sun incidence and camera height, in Bevy light units.
///
/// A smooth twilight shoulder plus a daytime diffuse fill. Fade the local
/// approximation with altitude so it cannot illuminate the far night side: it
/// reaches zero at 145 km, above the aircraft band.
fn sky_fill(incidence: f64, height_m: f64) -> f32 {
    let daylight = ((incidence + 0.065) / 0.50).clamp(0.0, 1.0);
    let near = 1.0 - ((height_m - 25_000.0) / 120_000.0).clamp(0.0, 1.0);
    (daylight * daylight * (3.0 - 2.0 * daylight) * near * 13_500.0) as f32
}

/// Install the sky-composite shader override and the cascade anchor system.
///
/// The shader is registered under Bevy's own `render_sky.wesl` path, which replaces
/// only that fullscreen fragment while every binding, LUT and render-graph node
/// stays Bevy's. It must be inserted before the render pipeline loads the asset.
/// `anchor_cascades` must run between Bevy's cascade update and its frustum update,
/// otherwise the moved centres would not be used for this frame's culling.
pub fn install(app: &mut App) {
    // Reuse Bevy's sky pass, LUTs and bindings. Replace its fullscreen
    // fragment only, before the render pipeline loads the embedded asset.
    app.world()
        .resource::<EmbeddedAssetRegistry>()
        .insert_asset(
            std::path::PathBuf::from(file!()).with_file_name("sky_composite.wesl"),
            std::path::Path::new("bevy_pbr/atmosphere/render_sky.wesl"),
            include_bytes!("sky_composite.wesl").as_slice(),
        );
    app.add_systems(
        PostUpdate,
        anchor_cascades
            .after(SimulationLightSystems::UpdateDirectionalLightCascades)
            .before(SimulationLightSystems::UpdateLightFrusta),
    );
}

/// Snap every shadow cascade's centre to a planet-fixed texel grid.
///
/// Runs in `PostUpdate` (see [`install`]). The camera-relative centre comes from
/// Bevy; the snap grid is expressed in absolute planet coordinates, so a rebase
/// changes `Origin` and the relative centre together and the world-space texel grid
/// stays put. Without this, shadows swim by a texel on every rebase.
fn anchor_cascades(
    origin: Res<Origin>,
    options: Res<RenderOptions>,
    atlas: Res<Atlas>,
    view: Single<(Entity, &GlobalTransform, &Projection), With<PlayerCamera>>,
    light: Single<(&CascadeShadowConfig, &mut Cascades), With<DirectionalLight>>,
) {
    if !options.shadows || atlas.latest.speed == Speed::Max {
        return;
    }
    let (entity, transform, projection) = *view;
    let (config, mut cascades) = light.into_inner();
    let Some(cascades) = cascades.cascades.get_mut(&entity) else {
        return;
    };
    let camera = transform.to_matrix();
    let mut near = config.minimum_distance;
    for (cascade, &far) in cascades.iter_mut().zip(&config.bounds) {
        let basis = cascade.world_from_cascade;
        let axes = [basis.x_axis.truncate(), basis.y_axis.truncate()];
        let mut low = Vec2::splat(f32::INFINITY);
        let mut high = Vec2::splat(f32::NEG_INFINITY);
        for corner in projection.get_frustum_corners(-near, -far) {
            let relative = camera.transform_vector3(corner.into());
            let xy = Vec2::new(relative.dot(axes[0]), relative.dot(axes[1]));
            low = low.min(xy);
            high = high.max(xy);
        }
        let midpoint = (low + high) * 0.5;
        let eye = camera.w_axis.truncate().as_dvec3();
        for (axis_index, axis) in axes.into_iter().enumerate() {
            let absolute_origin = axis.as_dvec3().dot(origin.0);
            let center_relative = axis.as_dvec3().dot(eye) + f64::from(midpoint[axis_index]);
            let center = anchored_center(center_relative, absolute_origin, cascade.texel_size);
            let old_center = -cascade.clip_from_world.w_axis[axis_index]
                / cascade.clip_from_cascade.col(axis_index)[axis_index];
            cascade.world_from_cascade.w_axis += (axis * (center - old_center)).extend(0.0);
            cascade.clip_from_world.w_axis[axis_index] =
                -center * cascade.clip_from_cascade.col(axis_index)[axis_index];
        }
        near = far * (1.0 - config.overlap_proportion);
    }
}

/// Round a camera-relative cascade centre onto the planet-fixed texel grid.
///
/// `relative` is the centre in render coordinates, `origin` the planar component of
/// the absolute [`Origin`] along the same axis, and `texel` the cascade texel size.
/// Adding the origin before rounding and subtracting it afterwards expresses the grid
/// in planet coordinates; the result is returned in render coordinates as `f32`.
/// `rem_euclid` keeps the phase non-negative for origins on the far side.
fn anchored_center(relative: f64, origin: f64, texel: f32) -> f32 {
    let texel = f64::from(texel);
    let phase = origin.rem_euclid(texel);
    (((relative + phase) / texel).floor() * texel - phase) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_air_profile_has_metre_scale_heights_and_finite_transmittance() {
        let medium = earth_medium();
        let density = |term: usize, height: f32| {
            medium.terms[term]
                .falloff
                .sample((TOP_M - height) / MEDIUM_HEIGHT_M)
        };
        assert!((density(0, 8_000.0) - (-1.0_f32).exp()).abs() < 1e-5);
        assert!((density(1, 1_200.0) - (-1.0_f32).exp()).abs() < 1e-5);
        assert_eq!(density(0, -2_000.0), density(0, 0.0));

        // Zenith at sea level and a horizontal ray with curvature. This is a
        // CPU reference for optical trends using the same medium coefficients.
        let optical_depth = |elevation: f64, steps: usize| {
            let mut tau = Vec3::ZERO;
            for k in 0..steps {
                let distance = 250.0 * (k as f64 + 0.5);
                let height = (PLANET_RADIUS_M.powi(2)
                    + distance * distance
                    + 2.0 * PLANET_RADIUS_M * distance * elevation.sin())
                .sqrt()
                    - PLANET_RADIUS_M;
                if height >= f64::from(TOP_M) {
                    break;
                }
                for (j, term) in medium.terms.iter().enumerate() {
                    tau += (term.absorption + term.scattering) * density(j, height as f32) * 250.0;
                }
            }
            (-tau).exp()
        };
        let zenith = optical_depth(std::f64::consts::FRAC_PI_2, 400);
        let halfway = optical_depth(0.0, 400);
        let horizon = optical_depth(0.0, 2_000);
        assert!(horizon.is_finite() && horizon.cmpge(Vec3::ZERO).all());
        assert!(zenith.cmple(Vec3::ONE).all() && halfway.cmple(zenith).all());
        assert!(horizon.cmple(halfway).all() && horizon.z < horizon.x);
    }

    #[test]
    fn shadow_texel_stays_in_planet_coordinates() {
        let texel = 83.0 / 2048.0;
        let point = 4_067_993.21;
        let first = 4_068_000.0;
        let second = first + 87.57;
        let a = first + f64::from(anchored_center(point - first, first, texel));
        let b = second + f64::from(anchored_center(point - second, second, texel));
        assert!((a - b).abs() < 0.000_01);
    }

    #[test]
    fn sky_fill_decreases_at_sunset_and_vanishes_at_night_and_in_orbit() {
        assert!(sky_fill(0.8, 0.0) > sky_fill(0.14, 0.0));
        assert!(sky_fill(0.14, 0.0) > sky_fill(0.0, 0.0));
        assert_eq!(sky_fill(-0.1, 0.0), 0.0);
        assert_eq!(sky_fill(1.0, 450_000.0), 0.0);
    }
}
