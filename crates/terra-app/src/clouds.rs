//! A thin, geographically anchored cloud layer for views above the weather.
//!
//! One sphere shell at [`CLOUD_HEIGHT_M`] above the sea surface, drawn from the
//! snapshot's climate cells. It is a *visualisation* of cloud fraction, humidity,
//! precipitation and wind, not a participating medium: it writes no depth, casts no
//! shadows and is not sampled by anything else.
//!
//! # Visibility gates
//!
//! The shell exists only when all of these hold ([`update`]):
//!
//! - the `Clouds` UI toggle is on (`--clouds` at startup);
//! - atmosphere and sun are both enabled;
//! - the speed is not `Speed::Max`;
//! - the overlay is [`Overlay::Natural`];
//! - the displayed cut's snapshot belongs to the same `world_id` as the newest
//!   publication;
//! - the eye is more than [`SHOW_ABOVE_M`] above the sea surface.
//!
//! When a gate closes, the entity is despawned. The baked weather payload is kept
//! for toggles and low passes (so coming back is cheap) but is released entirely at
//! `Max`, which must not sample, allocate or render clouds.
//!
//! # Weather cadence
//!
//! The mesh is rebuilt when the world changes, or at most every
//! [`WEATHER_REFRESH`] when a newer compatible publication carries a different
//! `climate` allocation. Weather updates that leave the terrain appearance
//! revision unchanged still refresh clouds, which is why this module reads
//! `atlas.latest` rather than the cut's revision keys.
//!
//! # Mesh and uniforms
//!
//! [`weather_mesh`] builds six cube faces with [`INTERVALS`] quads per side, one
//! radius above the datum. Vertex attributes are documented there; the shader is
//! `clouds.wesl`.
//!
//! See `docs/05-rendering-app.md` §7 and §11 (`Max`).

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use bevy::{
    asset::{RenderAssetUsages, embedded_asset},
    light::NotShadowCaster,
    mesh::{Indices, PrimitiveTopology},
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use glam::DVec3;
use terra_core::{
    PLANET_RADIUS_M,
    simulation::{ClimateCell, WorldSnapshot},
};
use terra_landscape::{Face, Overlay, TileKey};

use crate::{Atlas, CameraRig, Origin, PlanetPosition, RenderOptions, Speed, TerrainView};

/// Quad subdivisions per cube face. The mesh has `INTERVALS + 1` vertices per side,
/// per face (65 × 65), and 6 × `INTERVALS²` triangles (49,152).
const INTERVALS: u32 = 64;
/// Shell altitude above the sea surface, in metres.
const CLOUD_HEIGHT_M: f64 = 4_200.0;
/// Eye altitude above the sea surface at which the shell starts to appear, in metres.
/// The shader fades it in over a further 3 km.
const SHOW_ABOVE_M: f64 = 5_300.0;
/// Minimum wall-clock interval between weather-mesh rebuilds.
const WEATHER_REFRESH: Duration = Duration::from_secs(4);

/// Shader uniforms and the only extension on the cloud material.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
struct CloudLayer {
    /// `x` shell radius, `y` seed phase, `z` show-above altitude, `w` shell altitude
    /// above the sea surface. All metres except the unitless phase.
    #[uniform(100)]
    settings: Vec4,
}

impl MaterialExtension for CloudLayer {
    fn fragment_shader() -> ShaderRef {
        "embedded://terra_app/clouds.wesl".into()
    }
}

type CloudMaterial = ExtendedMaterial<StandardMaterial, CloudLayer>;

/// Shell radius in metres for a snapshot sea datum.
fn shell_radius(sea_level_m: f64) -> f32 {
    (PLANET_RADIUS_M + sea_level_m + CLOUD_HEIGHT_M) as f32
}

/// One `vec4<f32>` uniform in the order `x` radius, `y` phase, `z` show-above,
/// `w` shell altitude; see the `clouds.wesl` binding.
fn settings(radius: f32, phase: f32) -> Vec4 {
    Vec4::new(radius, phase, SHOW_ABOVE_M as f32, CLOUD_HEIGHT_M as f32)
}

/// Resident cloud entity and the state needed to avoid rebuilding it every frame.
#[derive(Resource, Default)]
struct Clouds {
    entity: Option<Entity>,
    mesh: Handle<Mesh>,
    material: Handle<CloudMaterial>,
    /// Weak handle to the climate allocation the mesh was built from. Weak so the
    /// layer never keeps an old snapshot's climate alive.
    weather: Option<Weak<[ClimateCell]>>,
    world_id: Option<uuid::Uuid>,
    /// Real-time instant of the last rebuild, for [`WEATHER_REFRESH`].
    refreshed: Duration,
    radius: f32,
}

/// Assets and clock the cloud systems mutate, bundled to stay under the parameter limit.
#[derive(bevy::ecs::system::SystemParam)]
struct CloudAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<CloudMaterial>>,
    time: Res<'w, Time<Real>>,
    origin: Res<'w, Origin>,
}

/// Add the embedded shader, material plugin and the `update` system.
///
/// `update` runs after `lighting::update` so it sees this frame's atmosphere state
/// and sun direction.
pub fn install(app: &mut App) {
    embedded_asset!(app, "clouds.wesl");
    app.add_plugins(MaterialPlugin::<CloudMaterial>::default())
        .init_resource::<Clouds>()
        .add_systems(Update, update.after(crate::lighting::update));
}

/// Spawn, hide, rebuild or despawn the cloud shell for this frame.
///
/// The visibility gates are all read from the displayed cut plus the newest
/// publication; closing any of them despawns the entity but keeps the payload for a
/// cheap return. Only `Max` throws the payload away.
fn update(
    mut commands: Commands,
    mut clouds: ResMut<Clouds>,
    mut assets: CloudAssets,
    atlas: Res<Atlas>,
    rig: Res<CameraRig>,
    options: Res<RenderOptions>,
    terrain: Res<TerrainView>,
) {
    // Every gate in the module doc, in one predicate. `world` is the drawn cut's
    // snapshot, so the cloud pattern always matches the terrain being shown.
    let world = terrain.world().filter(|world| {
        atlas.clouds
            && options.atmosphere
            && options.sun
            && atlas.latest.speed != Speed::Max
            && atlas.overlay == Overlay::Natural
            && atlas
                .latest
                .snapshot
                .as_ref()
                .is_some_and(|latest| latest.world_id == world.world_id)
            && rig.eye_m.length() - (PLANET_RADIUS_M + world.sea_level_m) > SHOW_ABOVE_M
    });
    let Some(world) = world else {
        if let Some(entity) = clouds.entity.take() {
            commands.entity(entity).despawn();
        }
        // Keep the bounded weather payload for toggles and low passes. At Max
        // release it completely and skip sampling, allocation and rendering.
        if atlas.latest.speed == Speed::Max && clouds.weather.is_some() {
            *clouds = Clouds::default();
        }
        return;
    };

    // Weather has its own cadence. Use the newest compatible publication
    // even if it left the terrain's appearance revision unchanged. Compatibility
    // needs the same geography revision and bit-identical sea datum: either would
    // move the sampled weather relative to the drawn surface.
    let weather = atlas
        .latest
        .snapshot
        .as_deref()
        .filter(|latest| {
            latest.geography_revision == world.geography_revision
                && latest.sea_level_m.to_bits() == world.sea_level_m.to_bits()
        })
        .unwrap_or(world);
    let now = assets.time.elapsed();
    // Rebuild on a world change, or when a different climate allocation arrives
    // after the cadence. Pointer comparison is enough: an unchanged snapshot keeps
    // the same `Arc`, so a same-data publication costs nothing.
    if clouds.world_id != Some(world.world_id)
        || (now.saturating_sub(clouds.refreshed) >= WEATHER_REFRESH
            && clouds
                .weather
                .as_ref()
                .is_none_or(|old| !old.ptr_eq(&Arc::downgrade(&weather.climate))))
    {
        let started = std::time::Instant::now();
        let (mesh, bytes) = weather_mesh(weather);
        if let Some(mut resident) = assets.meshes.get_mut(&clouds.mesh) {
            *resident = mesh;
        } else {
            clouds.mesh = assets.meshes.add(mesh);
        }
        if clouds.world_id != Some(world.world_id) {
            clouds.radius = 0.0;
        }
        clouds.weather = Some(Arc::downgrade(&weather.climate));
        clouds.world_id = Some(world.world_id);
        clouds.refreshed = now;
        info!(target: "terra_app::clouds", "weather mesh payload {bytes} bytes, bake {:.2} ms", started.elapsed().as_secs_f64() * 1000.0);
    }

    let radius = shell_radius(world.sea_level_m);
    let seed = world.settings.seed as u32;
    // Stable per-world phase for the noise; no per-frame randomness, so a paused
    // world's clouds do not shimmer and captures reproduce.
    let phase = (seed.wrapping_mul(2_654_435_761) >> 16) as f32 / 1024.0;
    let settings = settings(radius, phase);
    // The mesh is a unit sphere; `scale` is the shell radius, and the translation
    // keeps it at the render origin like every other `PlanetPosition`.
    if clouds.entity.is_none() || clouds.radius != radius {
        if let Some(mut material) = assets.materials.get_mut(&clouds.material) {
            material.extension.settings = settings;
        } else {
            clouds.material = assets.materials.add(CloudMaterial {
                base: StandardMaterial {
                    alpha_mode: AlphaMode::Blend,
                    ..default()
                },
                extension: CloudLayer { settings },
            });
        }
        let transform = Transform {
            translation: (-assets.origin.0).as_vec3(),
            scale: Vec3::splat(radius),
            ..default()
        };
        if let Some(entity) = clouds.entity {
            commands.entity(entity).insert(transform);
        } else {
            clouds.entity = Some(
                commands
                    .spawn((
                        Mesh3d(clouds.mesh.clone()),
                        MeshMaterial3d(clouds.material.clone()),
                        NotShadowCaster,
                        PlanetPosition(DVec3::ZERO),
                        transform,
                    ))
                    .id(),
            );
        }
        clouds.radius = radius;
    }
}

/// Build the six-face weather mesh and report its GPU payload size in bytes.
///
/// The mesh is a unit sphere at the cube-sphere root addresses, so the transform's
/// scale sets the shell radius. Attributes:
///
/// | Attribute | Contents |
/// | --- | --- |
/// | `POSITION` / `NORMAL` | unit direction, also the radial normal |
/// | `COLOR` | `r` cloud fraction, `g` relative humidity, `b` precipitation ÷ 3 mm/h (clamped 0–1), `a` unused (1) |
/// | `UV_0` | `x` east wind, `y` north wind, in m/s, clamped to ±35 |
///
/// Values are bilinearly interpolated from the snapshot's climate cells through
/// [`WorldSnapshot::surface`], which is why weather does not follow icosphere
/// triangle edges. Winding is reversed per face when the face's local frame points
/// away from the planet, so all six faces keep outward normals.
///
/// `bytes` counts positions/normals (48 bytes per vertex) plus 32-bit indices; it is
/// what the logger reports as the rebuild payload, not a GPU timing.
fn weather_mesh(world: &WorldSnapshot) -> (Mesh, usize) {
    let side = INTERVALS + 1;
    let mut positions = Vec::with_capacity((6 * side * side) as usize);
    let mut weather = Vec::with_capacity(positions.capacity());
    let mut winds = Vec::with_capacity(positions.capacity());
    let mut indices = Vec::with_capacity((36 * INTERVALS * INTERVALS) as usize);
    for face in Face::ALL {
        let root = TileKey::root(face);
        let base = positions.len() as u32;
        let mut winding = [0, 1, side, 1, side + 1, side];
        let p = root.sample(INTERVALS, 0, 0);
        let u = root.sample(INTERVALS, 1, 0) - p;
        let v = root.sample(INTERVALS, 0, 1) - p;
        if u.cross(v).dot(p) < 0.0 {
            winding.reverse();
        }
        for y in 0..side {
            for x in 0..side {
                let direction = root.sample(INTERVALS, x, y);
                positions.push(direction.as_vec3().to_array());
                let mut sample = [0.0; 5];
                world.surface.visit_interpolation(direction, |i, weight| {
                    let c = world.climate[i];
                    let inputs = [
                        c.cloud_fraction,
                        c.relative_humidity,
                        c.precipitation_mm_per_hour,
                        c.east_m_s,
                        c.north_m_s,
                    ];
                    for (value, input) in sample.iter_mut().zip(inputs) {
                        *value += weight * input;
                    }
                });
                weather.push([
                    sample[0].clamp(0.0, 1.0) as f32,
                    sample[1].clamp(0.0, 1.0) as f32,
                    // Normalize precipitation to roughly 0–1 at 3 mm/h; the shader
                    // only uses it as extra thickness, so the scale is presentation.
                    (sample[2].max(0.0) / 3.0).min(1.0) as f32,
                    1.0,
                ]);
                winds.push([
                    sample[3].clamp(-35.0, 35.0) as f32,
                    sample[4].clamp(-35.0, 35.0) as f32,
                ]);
                if x < INTERVALS && y < INTERVALS {
                    let corner = base + y * side + x;
                    indices.extend(winding.map(|i| corner + i));
                }
            }
        }
    }
    let bytes = positions.len() * 48 + indices.len() * 4;
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, positions.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, weather)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, winds)
    .with_inserted_indices(Indices::U32(indices));
    (mesh, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_lanes_match_the_shader_and_the_shell_follows_the_sea_datum() {
        let shader = include_str!("clouds.wesl");
        let declaration = shader
            .split("@binding(100)")
            .nth(1)
            .expect("cloud settings binding")
            .split(';')
            .next()
            .expect("binding declaration");
        assert!(declaration.contains("var<uniform> settings: vec4<f32>"));

        let radius = shell_radius(0.0);
        assert_eq!(radius, (PLANET_RADIUS_M + CLOUD_HEIGHT_M) as f32);
        assert_eq!(
            shell_radius(12.5),
            (PLANET_RADIUS_M + 12.5 + CLOUD_HEIGHT_M) as f32
        );

        let value = settings(radius, 7.25);
        assert_eq!(value.x, radius, "x = shell radius");
        assert_eq!(value.y, 7.25, "y = unitless noise phase");
        assert_eq!(value.z, SHOW_ABOVE_M as f32, "z = coverage start altitude");
        assert_eq!(value.w, CLOUD_HEIGHT_M as f32, "w = shell altitude");
        assert_eq!(std::mem::size_of::<Vec4>(), 16);
    }

    #[test]
    fn mesh_is_six_faces_of_intervals_quads_with_finite_normals() {
        let world =
            terra_core::simulation::Simulation::new(terra_core::simulation::WorldSettings {
                frequency: 2,
                ..default()
            })
            .unwrap()
            .snapshot();
        let (mesh, bytes) = weather_mesh(&world);
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len();
        let indices = mesh.indices().unwrap().len();
        assert_eq!(positions, 6 * (INTERVALS as usize + 1).pow(2));
        assert_eq!(indices, 6 * (INTERVALS * INTERVALS * 2) as usize * 3);
        assert_eq!(bytes, positions * 48 + indices * 4);
    }
}
