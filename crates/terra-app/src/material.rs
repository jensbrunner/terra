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
//! All five `#[uniform(100)]` fields share one binding and must stay in this
//! declaration order: the WESL side reads them as one `SurfaceSettings` struct of
//! five `vec4<f32>` (80 bytes). The `.w` lanes are **feature flags or spare
//! tuning lanes fixed in [`GroundSurface::new`]**, never written per frame;
//! [`update_material_origin`] replaces the dynamic lanes and copies every flag
//! back unchanged. Changing a lane's meaning or order breaks the shader silently,
//! so treat the layout as a contract.
//!
//! | Field | `.xyz` | `.w` |
//! | --- | --- | --- |
//! | `phase_m` | render origin modulo 65,536 m | material normals enabled (cleared by `--no-material-normals`) |
//! | `planet_origin_m` | absolute render origin, in metres | this material is for water meshes |
//! | `inspection_light` | inspection light × view weight; zero when inactive | procedural detail enabled (cleared by `--no-detail`) |
//! | `cut_m` | refined detail flag, atlas texel size, region face+1, region texel angle | spare |
//! | `region_uv` | regional clipmap face-local `u0, v0, u1, v1` | spare |
//!
//! `65,536` is a multiple of every detail lattice period in the shader, so wrapping
//! the phase cannot swing the procedural pattern. Solid mesh vertices carry
//! their own spacing for the local colour blend.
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
use terra_core::PLANET_RADIUS_M;

use crate::{Atlas, CameraRig, Illumination, Origin, RenderOptions, TerrainView};

mod ground_detail;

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
    /// Refined detail flag, atlas texel, region face+1 and region texel angle.
    #[uniform(100)]
    cut_m: Vec4,
    /// Regional clipmap face-local `u0, v0, u1, v1`.
    #[uniform(100)]
    region_uv: Vec4,
    /// Orbital atlas: six land layers, then six water layers (see [`crate::orbital`]).
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub atlas: Option<Handle<Image>>,
    /// Regional clipmap land texture: one face-aligned window.
    /// Reuses the atlas sampler at binding 102.
    #[texture(103)]
    pub region: Option<Handle<Image>>,
    /// Procedural colour/cavity and relief/roughness for the four ground substrates.
    #[texture(104, dimension = "2d_array")]
    #[sampler(105)]
    ground_detail: Option<Handle<Image>>,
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
            cut_m: Vec4::ZERO,
            region_uv: Vec4::ZERO,
            atlas: None,
            region: None,
            ground_detail: None,
        }
    }
}

pub(super) fn prepare_ground_detail(surface: &mut GroundSurface, images: &mut Assets<Image>) {
    surface.ground_detail = Some(images.add(ground_detail::bake()));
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

/// Cache key for the uniform lanes that change with origin and cut state.
type MaterialOriginKey = Option<(DVec3, Vec3, bool, f32, Option<crate::orbital::RegionMeta>)>;

/// Copy the current render origin, inspection light and cut density into every
/// terrain material.
///
/// Runs after `terrain_render::move_origin` in the frame chain, so the material and
/// the meshes describe the same [`Origin`]. The `.w` flag lanes are preserved from
/// construction. The cut lanes describe whether a refined cut is resident,
/// the committed atlas texel size and the regional clipmap. The
/// early-out keyed on a `Local` cache keeps this free on frames where none of the
/// inputs changed; `origin.is_changed()` is still consulted so a restart of the
/// same numeric value is not missed.
///
/// The inspection light is only injected while the atlas is in
/// [`Illumination::Inspection`] and the camera reports a nonzero orbital weight;
/// otherwise the lane stays zero and the shader uses normal PBR lighting.
pub fn update_material_origin(
    origin: Res<Origin>,
    camera: Res<CameraRig>,
    atlas: Res<Atlas>,
    terrain: Res<TerrainView>,
    mut last: Local<MaterialOriginKey>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let weight = camera.orbital_inspection_weight() as f32;
    let light = if weight > 0.0 && atlas.illumination == Illumination::Inspection {
        camera.orbital_inspection_light().as_vec3() * weight
    } else {
        Vec3::ZERO
    };
    let refined = terrain.deepest_level().is_some_and(|level| level > 0);
    // The atlas face spans a quarter great circle sampled at shared edge centres.
    let atlas_texel_m = terrain.orbital_size().map_or(f32::MAX, |n| {
        (std::f64::consts::FRAC_PI_2 * PLANET_RADIUS_M / (n.max(2) - 1) as f64) as f32
    });
    let region = terrain.region_meta();
    if *last == Some((origin.0, light, refined, atlas_texel_m, region)) && !origin.is_changed() {
        return;
    }
    *last = Some((origin.0, light, refined, atlas_texel_m, region));
    // Near detail uses metres modulo its period; the global atlas uses the
    // interpolated planet direction with the current render origin restored.
    let phase = origin.0.rem_euclid(DVec3::splat(65_536.0)).as_vec3();
    for (_, material) in materials.iter_mut() {
        let e = &mut material.extension;
        e.phase_m = phase.extend(e.phase_m.w);
        e.planet_origin_m = origin.0.as_vec3().extend(e.planet_origin_m.w);
        e.inspection_light = light.extend(e.inspection_light.w);
        let (face, region_uv, region_texel) = region.map_or((0.0, Vec4::ZERO, 0.0), |region| {
            (
                region.face as u8 as f32 + 1.0,
                Vec4::from_array(region.uv),
                region.texel_angle,
            )
        });
        e.cut_m = Vec4::new(
            f32::from(u8::from(refined)),
            atlas_texel_m,
            face,
            region_texel,
        );
        e.region_uv = region_uv;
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
        // The five `#[uniform(100)]` fields are uploaded in declaration order as
        // one 80-byte SurfaceSettings block of five vec4 lanes.
        assert_eq!(
            rust_uniform_fields(),
            [
                "phase_m",
                "planet_origin_m",
                "inspection_light",
                "cut_m",
                "region_uv"
            ]
        );
        assert_eq!(rust_uniform_fields(), shader_uniform_fields());
        assert_eq!(std::mem::size_of::<[Vec4; 5]>(), 80);

        let shader = include_str!("ground_surface.wesl");
        for binding in [
            "@binding(100)",
            "@binding(101)",
            "@binding(102)",
            "@binding(103)",
            "@binding(104)",
            "@binding(105)",
        ] {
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
