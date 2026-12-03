mod camera;
mod gpu_check;
mod material;
mod photo;
mod replay;
mod terrain_render;
mod ui;
mod worker;

use std::path::PathBuf;

use bevy::{
    asset::embedded_asset,
    camera::{Exposure, Hdr},
    core_pipeline::tonemapping::Tonemapping,
    diagnostic::FrameTimeDiagnosticsPlugin,
    light::{Atmosphere, CascadeShadowConfigBuilder, SunDisk, atmosphere::ScatteringMedium},
    pbr::AtmosphereSettings,
    prelude::*,
    render::diagnostic::RenderDiagnosticsPlugin,
    window::PresentMode,
};
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSettings};
use terra_landscape::Overlay;

use camera::{CameraRig, Mode, Origin, PlayerCamera};
use photo::{Photo, PhotoPlugin};
use terrain_render::{PlanetPosition, TerrainPlugin, TerrainView};
use worker::{Latest, Speed, Worker};

const SUN_DIRECTION: DVec3 = DVec3::new(0.7, -0.48, 0.53);

#[derive(Resource)]
struct SunPosition(DVec3);

fn update_sun(sun: Res<SunPosition>, mut light: Single<&mut Transform, With<DirectionalLight>>) {
    if sun.is_changed() {
        light.rotation = Transform::IDENTITY
            .looking_to((-sun.0).as_vec3(), Vec3::Z)
            .rotation;
    }
}

#[derive(Resource)]
struct Atlas {
    latest: Latest,
    overlay: Overlay,
    cancel_pointer: bool,
    cancel_keyboard: bool,
    selected: Option<DVec3>,
    panel_open: bool,
    settings: WorldSettings,
    save_path: String,
    status: Option<String>,
}

impl Default for Atlas {
    fn default() -> Self {
        Self {
            latest: Latest::default(),
            overlay: Overlay::Natural,
            cancel_pointer: false,
            cancel_keyboard: false,
            selected: None,
            panel_open: true,
            settings: WorldSettings::default(),
            save_path: String::from("terra-world.checkpoint"),
            status: None,
        }
    }
}

#[derive(Component)]
enum LocalObject {
    Marker,
    Shelter,
}

#[derive(Resource)]
struct MarkerAnimation {
    graph: Handle<AnimationGraph>,
    node: AnimationNodeIndex,
}

#[derive(Component)]
struct PlanetAtmosphere;

fn main() {
    let mut app = App::new();
    let mut settings = WorldSettings::default();
    if let Some(seed) = argument_value("--seed") {
        settings.seed = seed.parse().expect("--seed must be a signed integer");
    }
    if let Some(frequency) = argument_value("--frequency") {
        settings.frequency = frequency
            .parse()
            .expect("--frequency must be a positive integer");
    }
    let start_year = argument_value("--age").map_or(0, |value| {
        value
            .parse()
            .expect("--age must be a nonnegative number of years")
    });
    let capture_resolution = std::env::args().any(|arg| {
        matches!(
            arg.as_str(),
            "--capture" | "--flight-replay" | "--benchmark-window"
        )
    });
    let mut resolution = bevy::window::WindowResolution::new(1080, 760);
    if capture_resolution {
        resolution = resolution.with_scale_factor_override(1.0);
    }
    app.add_plugins((
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Terra".into(),
                resolution,
                present_mode: PresentMode::AutoVsync,
                ..default()
            }),
            ..default()
        }),
        EguiPlugin::default(),
        material::GroundMaterialPlugin,
        TerrainPlugin,
        PhotoPlugin,
        FrameTimeDiagnosticsPlugin::default(),
    ))
    .insert_resource(ClearColor(Color::linear_rgb(0.0, 0.0, 0.002)))
    .insert_resource(Worker::start(settings, start_year))
    .init_resource::<Atlas>()
    .init_resource::<CameraRig>()
    .init_resource::<Origin>()
    .insert_resource(SunPosition(SUN_DIRECTION))
    .add_systems(Startup, setup)
    .add_systems(EguiPrimaryContextPass, ui::controls)
    .add_systems(
        Update,
        (
            receive_snapshot,
            ui::shortcuts,
            camera::update,
            terrain_render::animate_refinement,
            terrain_render::update_terrain,
            place_fixture,
            terrain_render::move_origin,
            material::update_material_origin,
        )
            .chain(),
    )
    .add_systems(Update, (play_marker, update_sun));
    embedded_asset!(app, "survey-marker.gltf");
    if std::env::args().any(|argument| argument == "--check-gpu") {
        app.add_systems(Startup, gpu_check::verify_height_texture);
        app.add_plugins(RenderDiagnosticsPlugin);
    }
    if let Some(directory) = std::env::args().skip_while(|arg| arg != "--capture").nth(1) {
        let directory = PathBuf::from(directory);
        std::fs::create_dir_all(&directory).expect("create capture directory");
        app.insert_resource(Capture {
            directory,
            samples: Vec::new(),
            stage: 0,
            started: None,
            site: argument_value("--site"),
            audit: std::env::args().any(|arg| arg == "--audit"),
        })
        .add_systems(Update, capture.after(terrain_render::move_origin));
    }
    if let Some(replay) = replay::Replay::parse() {
        app.insert_resource(replay)
            .add_systems(Update, replay::drive.after(terrain_render::move_origin));
    }
    app.run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut medium: ResMut<Assets<ScatteringMedium>>,
    assets: Res<AssetServer>,
) {
    commands.spawn((
        Camera3d::default(),
        PlayerCamera,
        Hdr,
        Tonemapping::AgX,
        Exposure { ev100: 15.0 },
        AtmosphereSettings {
            aerial_view_lut_max_distance: 140_000.0,
            ..default()
        },
        Msaa::Off,
    ));
    let atmosphere = Atmosphere {
        inner_radius: PLANET_RADIUS_M as f32 - 9000.0,
        outer_radius: PLANET_RADIUS_M as f32 + 92_000.0,
        ground_albedo: Vec3::new(0.20, 0.24, 0.16),
        ..Atmosphere::earth(medium.add(ScatteringMedium::earth(128, 128)))
    };
    commands.spawn((
        atmosphere,
        PlanetAtmosphere,
        PlanetPosition(DVec3::ZERO),
        Transform::IDENTITY,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 82_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        CascadeShadowConfigBuilder {
            first_cascade_far_bound: 32.0,
            maximum_distance: 2000.0,
            ..default()
        }
        .build(),
        Transform::IDENTITY.looking_to((-SUN_DIRECTION).as_vec3(), Vec3::Z),
        SunDisk::EARTH,
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.64, 0.78, 1.0),
        brightness: 170.0,
        ..default()
    });

    let (graph, node) =
        AnimationGraph::from_clip(assets.load(
            GltfAssetLabel::Animation(0).from_asset("embedded://terra_app/survey-marker.gltf"),
        ));
    commands.insert_resource(MarkerAnimation {
        graph: graphs.add(graph),
        node,
    });
    commands.spawn((
        WorldAssetRoot(
            assets.load(
                GltfAssetLabel::Scene(0).from_asset("embedded://terra_app/survey-marker.gltf"),
            ),
        ),
        LocalObject::Marker,
        Transform::IDENTITY,
        Visibility::Hidden,
    ));
    let timber = materials.add(Color::srgb(0.38, 0.26, 0.18));
    let roof = materials.add(Color::srgb(0.15, 0.19, 0.17));
    commands
        .spawn((
            LocalObject::Shelter,
            Transform::default(),
            Visibility::Hidden,
        ))
        .with_children(|parent| {
            parent.spawn((
                Mesh3d(meshes.add(Cuboid::new(2.4, 1.9, 2.2))),
                MeshMaterial3d(timber),
                Transform::from_xyz(0.0, 0.8, 0.0),
            ));
            parent.spawn((
                Mesh3d(meshes.add(Cuboid::new(2.85, 0.18, 2.65))),
                MeshMaterial3d(roof),
                Transform::from_xyz(0.0, 1.83, 0.0).with_rotation(Quat::from_rotation_z(0.11)),
            ));
        });
}

fn receive_snapshot(mut atlas: ResMut<Atlas>, worker: Res<Worker>) {
    let status = worker.latest();
    if let Some(new) = &status.snapshot
        && atlas
            .latest
            .snapshot
            .as_ref()
            .is_none_or(|old| old.world_id != new.world_id)
    {
        atlas.selected = None;
        atlas.settings = new.settings;
    }
    atlas.latest = status;
}

fn place_fixture(
    atlas: Res<Atlas>,
    rig: Res<CameraRig>,
    origin: Res<Origin>,
    terrain: Res<TerrainView>,
    mut objects: Query<(&LocalObject, &mut Transform, &mut Visibility)>,
) {
    let world = atlas.latest.snapshot.as_ref();
    for (kind, mut transform, mut visible) in &mut objects {
        *visible = Visibility::Hidden;
        if rig.mode != Mode::Ground || !rig.ground_ready || atlas.latest.speed == Speed::Max {
            continue;
        }
        let Some(world) = world.filter(|world| {
            terrain
                .world()
                .is_some_and(|shown| shown.world_id == world.world_id)
        }) else {
            continue;
        };
        let radial = world.marker.direction;
        let position = match kind {
            LocalObject::Marker if !world.marker.deployed => continue,
            LocalObject::Marker => radial,
            LocalObject::Shelter => camera::shelter_direction(radial),
        };
        if let Some(ground) = terrain.ground_at(position, 16) {
            transform.translation = (ground.position_m - origin.0).as_vec3();
            transform.rotation = camera::marker_rotation(position);
            *visible = Visibility::Visible;
        }
    }
}

fn play_marker(
    mut commands: Commands,
    marker: Res<MarkerAnimation>,
    additions: Query<(Entity, &mut AnimationPlayer), Added<AnimationPlayer>>,
) {
    for (entity, mut player) in additions {
        commands
            .entity(entity)
            .insert(AnimationGraphHandle(marker.graph.clone()));
        player.play(marker.node).repeat();
    }
}

#[derive(Resource)]
struct Capture {
    directory: PathBuf,
    samples: Vec<f32>,
    stage: usize,
    started: Option<f64>,
    site: Option<String>,
    audit: bool,
}

#[derive(bevy::ecs::system::SystemParam)]
struct CaptureScene<'w, 's> {
    window: Single<'w, 's, &'static mut Window>,
    sun: ResMut<'w, SunPosition>,
}

fn capture(
    mut shots: MessageWriter<Photo>,
    mut capture: ResMut<Capture>,
    mut rig: ResMut<CameraRig>,
    terrain: Res<TerrainView>,
    clock: Res<Time<Real>>,
    mut scene: CaptureScene,
    mut exit: MessageWriter<AppExit>,
) {
    let now = clock.elapsed_secs_f64();
    if terrain.tiles() == 0 {
        return;
    }
    let started = *capture.started.get_or_insert(now);
    let elapsed = now - started;
    let stages = [1.8, 3.0, 5.6, 7.0, 9.8, 11.0, 12.8, 14.2];
    if elapsed < stages[capture.stage] {
        if capture.stage > 0 {
            capture.samples.push(clock.delta_secs() * 1000.0);
        }
        return;
    }
    match capture.stage {
        0 | 2 | 4 | 6 => {
            println!(
                "capture stage {}: {} patches, ground ready {}, altitude {:.1} m",
                capture.stage,
                terrain.tiles(),
                rig.ground_ready,
                rig.altitude_m
            );
            if capture.audit && capture.stage == 2 {
                audit_flight_geometry(&terrain, &rig);
            }
            let name = ["orbit", "", "flight", "", "ground", "", "rebased", ""][capture.stage];
            shots.write(Photo(capture.directory.join(format!("{name}.png"))));
        }
        1 => {
            rig.mode = Mode::Flight;
            if let Some(world) = terrain.world() {
                let scenic = capture.site.as_deref();
                rig.direction = match scenic {
                    Some("glacier") => {
                        let id = world
                            .climate
                            .iter()
                            .enumerate()
                            .max_by(|a, b| a.1.grounded_ice_m.total_cmp(&b.1.grounded_ice_m))
                            .unwrap()
                            .0;
                        world.surface.cells()[id].center
                    }
                    Some("alpine") => {
                        let id = world
                            .bed_m
                            .iter()
                            .enumerate()
                            .max_by(|a, b| a.1.total_cmp(b.1))
                            .unwrap()
                            .0;
                        world.surface.cells()[id].center
                    }
                    _ => mountain_flight_start(world),
                };
                if matches!(scenic, Some("glacier" | "alpine")) {
                    let (east, north) = camera::tangent(rig.direction);
                    scene.sun.0 = (0.42 * rig.direction - 0.86 * east + 0.26 * north).normalize();
                    rig.direction =
                        (rig.direction - 16_000.0 * north / PLANET_RADIUS_M).normalize();
                }
                rig.heading = 0.12;
            }
            scene.window.resolution.set(1080.0, 760.0);
        }
        3 => {
            rig.mode = Mode::Ground;
            scene.sun.0 = SUN_DIRECTION;
            scene.window.resolution.set(960.0, 640.0);
        }
        5 => rig.force_rebase = true,
        _ => {
            capture.samples.sort_by(f32::total_cmp);
            let n = capture.samples.len();
            if n > 0 {
                println!(
                    "display frames {n}, p50 {:.2} ms, p95 {:.2} ms",
                    capture.samples[n / 2],
                    capture.samples[n * 95 / 100]
                );
            }
            exit.write(AppExit::Success);
        }
    }
    capture.stage = (capture.stage + 1).min(stages.len() - 1);
}

fn mountain_flight_start(world: &terra_core::simulation::WorldSnapshot) -> DVec3 {
    let suitable = world
        .surface
        .cells()
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.center.dot(SUN_DIRECTION) > 0.48)
        .max_by(|(i, _), (j, _)| world.bed_m[*i].total_cmp(&world.bed_m[*j]));
    let peak = suitable.map_or(world.marker.direction, |(_, cell)| cell.center);
    let (east, north) = camera::tangent(peak);
    (peak - (28_000.0 * north + 3_000.0 * east) / PLANET_RADIUS_M).normalize()
}

fn argument_value(name: &str) -> Option<String> {
    std::env::args().skip_while(|arg| arg != name).nth(1)
}

fn audit_flight_geometry(terrain: &TerrainView, rig: &CameraRig) {
    let Some(snapshot) = terrain.snapshot() else {
        return;
    };
    let landscape = terra_landscape::Landscape::new(snapshot);
    let right = rig.forward.cross(rig.up).normalize();
    let slope = (27.0_f64.to_radians()).tan();
    let focal = 760.0 / (2.0 * slope);
    let mut error = Vec::new();
    let mut misses = 0;
    for row in 0..11 {
        let y = 1.0 - f64::from(row) * 0.2;
        for col in 0..15 {
            let x = (f64::from(col) / 7.0 - 1.0) * 1080.0 / 760.0;
            let ray = (rig.forward + slope * (x * right + y * rig.up)).normalize();
            let Some(hit) = terrain.hit(rig.eye_m, ray) else {
                misses += 1;
                continue;
            };
            if hit.is_water || hit.distance_m > 45_000.0 {
                continue;
            }
            let p = hit.point.position_m.normalize();
            let bed = landscape.bed_m(p);
            let ice = landscape
                .snapshot
                .surface
                .interpolate(p, |i| landscape.snapshot.climate[i].grounded_ice_m)
                .unwrap_or(0.0);
            let canonical =
                p * (PLANET_RADIUS_M + landscape.snapshot.sea_level_m + bed + ice) - rig.eye_m;
            let depth = canonical.dot(rig.forward);
            if depth > 0.0 {
                let dx = focal * (canonical.dot(right) / depth - x * slope);
                let dy = focal * (canonical.dot(rig.up) / depth - y * slope);
                error.push(dx.hypot(dy));
            }
        }
    }
    error.sort_by(f64::total_cmp);
    if let Some(&maximum) = error.last() {
        let n = error.len();
        println!(
            "Flight solid reprojection at ≤45 km: {n} samples, p50 {:.3} px, p95 {:.3} px, max {maximum:.3} px, {misses} sky/miss rays",
            error[n / 2],
            error[n * 95 / 100]
        );
    }
}
