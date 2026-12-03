use bevy::{
    asset::embedded_asset,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use glam::DVec3;

use crate::Origin;

pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, GroundSurface>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct GroundSurface {
    #[uniform(100)]
    phase_m: Vec4,
}

impl Default for GroundSurface {
    fn default() -> Self {
        Self {
            phase_m: Vec4::ZERO,
        }
    }
}

impl MaterialExtension for GroundSurface {
    fn fragment_shader() -> ShaderRef {
        "embedded://terra_app/ground_surface.wesl".into()
    }
}

pub struct GroundMaterialPlugin;

impl Plugin for GroundMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "ground_surface.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default());
    }
}

/// Keep the texture coordinate phase fixed when the camera changes render origin.
pub fn update_material_origin(origin: Res<Origin>, mut materials: ResMut<Assets<TerrainMaterial>>) {
    if origin.is_changed() {
        let phase = origin.0.rem_euclid(DVec3::splat(65_536.0)).as_vec3();
        for (_, material) in materials.iter_mut() {
            material.extension.phase_m = phase.extend(0.0);
        }
    }
}
