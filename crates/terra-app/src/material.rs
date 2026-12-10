//! Terrain material extension: shader uniforms, feature flags and atlas binding.
//!
//! The terrain is Bevy's [`StandardMaterial`] extended with [`GroundSurface`],
//! whose fragment stage is the embedded `ground_surface.wesl`. The extension
//! supplies only what vertex and view data cannot carry: the moving render
//! [`Origin`], the per-material feature switches and the orbital inspection light.
//! Lighting, albedo and roughness still go through Bevy's PBR path unless the
//! shader substitutes inspection shading.
//!
//! # Uniform block
//!
//! All three `#[uniform(100)]` fields share one binding and must stay in this
//! declaration order: the WESL side reads them as one `SurfaceSettings` struct of
//! three `vec4<f32>` (48 bytes). The `.w` lanes are **feature flags fixed in
//! [`GroundSurface::new`]**, never written per frame; [`update_material_origin`]
//! replaces only `.xyz` and copies `.w` back unchanged. Changing a lane's meaning
//! or order breaks the shader silently, so treat the layout as a contract.
//!
//! | Field | `.xyz` | `.w` |
//! | --- | --- | --- |
//! | `phase_m` | render origin modulo 65,536 m | material normals enabled (cleared by `--no-material-normals`) |
//! | `planet_origin_m` | absolute render origin, in metres | this material is for water meshes |
//! | `inspection_light` | inspection light × view weight; zero when inactive | procedural detail enabled (cleared by `--no-detail`) |
//!
//! `65,536` is a multiple of every detail lattice period in the shader, so wrapping
//! the phase cannot swing the procedural pattern.
//!
//! # Atlas
//!
//! `atlas` is the 12-layer cube array baked by [`crate::orbital`]: six land layers
//! (linear RGB reflectance, alpha = squared roughness) then six water layers
//! (linear RGB, alpha = sea-ice fraction). It is `Option` only because the material
//! exists before the first bake; `terrain_render::commit` installs the atlas into
//! both natural materials before it un-hides any tile, so drawn natural terrain
//! always has one. Diagnostic overlays and `--nearest` use plain `StandardMaterial`
//! instead and never read this extension.
//!
//! # Visibility conditions
//!
//! There is a single natural terrain material; appearance differences come from
//! the committed cut and its atlas, not from swapping materials. `Max` paints a
//! coarse atlas on the same material. Water meshes exist only when `--no-water` is
//! absent; non-natural overlays bypass the extension entirely.
//!
//! See `docs/05-rendering-app.md` §5 and `docs/02-architecture.md`.

use bevy::{
    asset::embedded_asset,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use glam::DVec3;

use crate::{Atlas, CameraRig, Illumination, Origin, RenderOptions};

/// The natural terrain material: Bevy standard PBR plus [`GroundSurface`].
pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, GroundSurface>;

/// Per-material uniforms and atlas handle consumed by `ground_surface.wesl`.
///
/// Build it with [`GroundSurface::new`] so the flag lanes match the `RenderOptions`
/// the rest of the frame was configured with; `terrain_render` keeps one instance
/// for solid and one for water meshes.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct GroundSurface {
    /// Render origin modulo 65,536 m in `.xyz`; `.w` = material normals enabled.
    #[uniform(100)]
    phase_m: Vec4,
    /// Absolute render origin in `.xyz`; `.w` = water mesh (selects water optics).
    #[uniform(100)]
    planet_origin_m: Vec4,
    /// Inspection light in `.xyz`; `.w` = procedural detail enabled.
    #[uniform(100)]
    inspection_light: Vec4,
    /// Orbital atlas: six land layers, then six water layers (see [`crate::orbital`]).
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub atlas: Option<Handle<Image>>,
}

impl GroundSurface {
    /// Create the extension with zeroed origins and flags fixed for this run.
    ///
    /// `water` selects the shader's water branch; `options` supplies the detail and
    /// material-normal switches. The origin lanes are filled in every frame by
    /// [`update_material_origin`], so the passed-in zeros are only a valid value for
    /// the first frame before any terrain is drawn.
    pub fn new(options: RenderOptions, water: bool) -> Self {
        Self {
            phase_m: Vec3::ZERO.extend(f32::from(u8::from(options.material_normals))),
            planet_origin_m: Vec3::ZERO.extend(f32::from(u8::from(water))),
            inspection_light: Vec3::ZERO.extend(f32::from(u8::from(options.detail))),
            atlas: None,
        }
    }
}

impl MaterialExtension for GroundSurface {
    fn fragment_shader() -> ShaderRef {
        "embedded://terra_app/ground_surface.wesl".into()
    }
}

/// Installs the embedded fragment shader and Bevy's material plugin.
pub struct GroundMaterialPlugin;

impl Plugin for GroundMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "ground_surface.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default());
    }
}

/// Copy the current render origin and inspection light into every terrain material.
///
/// Runs after `terrain_render::move_origin` in the frame chain, so the material and
/// the meshes describe the same [`Origin`]. The `.w` flag lanes are preserved from
/// construction. The early-out keyed on a `Local` cache keeps this free on frames
/// where neither the origin nor the inspection light changed; `origin.is_changed()`
/// is still consulted so a restart of the same numeric value is not missed.
///
/// The inspection light is only injected while the atlas is in
/// [`Illumination::Inspection`] and the camera reports a nonzero orbital weight;
/// otherwise the lane stays zero and the shader uses normal PBR lighting.
pub fn update_material_origin(
    origin: Res<Origin>,
    camera: Res<CameraRig>,
    atlas: Res<Atlas>,
    mut last: Local<Option<(DVec3, Vec3)>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let weight = camera.orbital_inspection_weight() as f32;
    let light = if weight > 0.0 && atlas.illumination == Illumination::Inspection {
        camera.orbital_inspection_light().as_vec3() * weight
    } else {
        Vec3::ZERO
    };
    if *last == Some((origin.0, light)) && !origin.is_changed() {
        return;
    }
    *last = Some((origin.0, light));
    // Near detail uses metres modulo its period; the global atlas uses the
    // interpolated planet direction with the current render origin restored.
    let phase = origin.0.rem_euclid(DVec3::splat(65_536.0)).as_vec3();
    for (_, material) in materials.iter_mut() {
        let e = &mut material.extension;
        e.phase_m = phase.extend(e.phase_m.w);
        e.planet_origin_m = origin.0.as_vec3().extend(e.planet_origin_m.w);
        e.inspection_light = light.extend(e.inspection_light.w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invocation::Args;

    fn parse(tokens: &[&str]) -> RenderOptions {
        RenderOptions::parse(&Args::from_values(
            tokens.iter().map(|token| (*token).to_owned()),
        ))
    }

    /// Names of the uniform fields inside `struct SurfaceSettings` in source order.
    fn shader_uniform_fields() -> Vec<&'static str> {
        let shader = include_str!("ground_surface.wesl");
        let body = shader
            .split("struct SurfaceSettings {")
            .nth(1)
            .expect("SurfaceSettings struct")
            .split('}')
            .next()
            .expect("struct body");
        body.lines()
            .map(str::trim)
            .filter(|line| line.ends_with(','))
            .map(|line| line.split(':').next().expect("field name").trim())
            .collect()
    }

    /// Uniform fields of `GroundSurface` in declaration order.
    fn rust_uniform_fields() -> Vec<&'static str> {
        let source = include_str!("material.rs");
        let body = source
            .split("pub struct GroundSurface {")
            .nth(1)
            .expect("GroundSurface struct")
            .split("#[texture")
            .next()
            .expect("uniform fields")
            .split('}')
            .next()
            .expect("struct body");
        body.lines()
            .map(str::trim)
            .filter(|line| line.ends_with(',') && !line.starts_with('#'))
            .map(|line| line.split(':').next().expect("field name").trim())
            .collect()
    }

    #[test]
    fn uniform_fields_and_flag_lanes_match_the_shader_block() {
        // The three `#[uniform(100)]` fields are uploaded in declaration order as
        // one 48-byte SurfaceSettings block of three vec4 lanes.
        assert_eq!(
            rust_uniform_fields(),
            ["phase_m", "planet_origin_m", "inspection_light"]
        );
        assert_eq!(rust_uniform_fields(), shader_uniform_fields());
        assert_eq!(std::mem::size_of::<[Vec4; 3]>(), 48);

        let shader = include_str!("ground_surface.wesl");
        for binding in ["@binding(100)", "@binding(101)", "@binding(102)"] {
            assert!(shader.contains(binding), "missing {binding}");
        }

        let options = parse(&[]);
        let solid = GroundSurface::new(options, false);
        assert_eq!(solid.phase_m.w, 1.0, "material normals default on");
        assert_eq!(solid.inspection_light.w, 1.0, "detail default on");
        assert_eq!(solid.planet_origin_m.w, 0.0, "solid mesh");
        let water = GroundSurface::new(options, true);
        assert_eq!(water.planet_origin_m.w, 1.0, "water mesh");

        let bare = GroundSurface::new(parse(&["--no-material-normals", "--no-detail"]), false);
        assert_eq!(bare.phase_m.w, 0.0);
        assert_eq!(bare.inspection_light.w, 0.0);
    }
}
