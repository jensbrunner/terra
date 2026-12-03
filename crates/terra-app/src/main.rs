mod gpu_check;

use bevy::{
    asset::{RenderAssetUsages, embedded_asset},
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    window::PresentMode,
};
use bevy_egui::{EguiContexts, EguiPlugin, EguiPrimaryContextPass, egui};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, mesh::Icosphere};

#[derive(Resource)]
struct View {
    local: bool,
    yaw: f64,
    pitch: f64,
    altitude_m: f64,
    origin_m: DVec3,
    rebase_requested: bool,
    pointer_over_ui: bool,
    keyboard_in_ui: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            local: false,
            yaw: 0.45,
            pitch: 0.28,
            altitude_m: 13_000_000.0,
            origin_m: DVec3::ZERO,
            rebase_requested: false,
            pointer_over_ui: false,
            keyboard_in_ui: false,
        }
    }
}

#[derive(Component)]
struct Anchor {
    position_m: DVec3,
    rotation: Quat,
}

#[derive(Component)]
struct OrbitalSurface;

#[derive(Component)]
struct LocalFixture;

#[derive(Resource)]
struct MarkerAnimation {
    graph: Handle<AnimationGraph>,
    node: AnimationNodeIndex,
}

fn main() {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Terra".into(),
                resolution: (1080, 760).into(),
                present_mode: PresentMode::AutoVsync,
                ..default()
            }),
            ..default()
        }),
        EguiPlugin::default(),
        FrameTimeDiagnosticsPlugin::default(),
    ))
    .insert_resource(ClearColor(Color::srgb(0.017, 0.024, 0.043)))
    .init_resource::<View>()
    .add_systems(Startup, setup)
    .add_systems(EguiPrimaryContextPass, controls)
    .add_systems(
        Update,
        (navigation, apply_camera_and_origin, play_marker).chain(),
    );
    embedded_asset!(app, "survey-marker.gltf");
    if std::env::args().any(|argument| argument == "--check-gpu") {
        app.add_systems(Startup, gpu_check::verify_height_texture);
    }
    if let Some(directory) = std::env::args().skip_while(|arg| arg != "--capture").nth(1) {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).expect("create capture directory");
        app.insert_resource(Capture {
            directory,
            frames: Vec::new(),
            stage: 0,
        })
        .add_systems(Update, capture.after(apply_camera_and_origin));
    }
    app.run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    assets: Res<AssetServer>,
) {
    let surface = Icosphere::new(96).expect("valid presentation mesh frequency");
    let mut globe = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    let positions: Vec<_> = surface
        .vertices()
        .iter()
        .map(|&p| {
            let height = preview_relief(p);
            (p * (PLANET_RADIUS_M + height.max(0.0)))
                .as_vec3()
                .to_array()
        })
        .collect();
    let colors: Vec<_> = surface
        .vertices()
        .iter()
        .map(|&p| {
            let height = preview_relief(p);
            if height < 0.0 {
                LinearRgba::from(Color::srgb(0.035, 0.23, 0.36)).to_f32_array()
            } else {
                Color::srgb(0.34 + (height / 25_000.0) as f32, 0.43, 0.22)
                    .to_linear()
                    .to_f32_array()
            }
        })
        .collect();
    globe.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    globe.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    globe.insert_indices(Indices::U32(
        surface
            .cells()
            .iter()
            .flat_map(|cell| cell.corners)
            .collect(),
    ));
    globe.compute_smooth_normals();
    commands.spawn((
        Mesh3d(meshes.add(globe)),
        MeshMaterial3d(materials.add(StandardMaterial {
            perceptual_roughness: 0.92,
            ..default()
        })),
        Anchor {
            position_m: DVec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        OrbitalSurface,
    ));

    let anchor_m = DVec3::Y * PLANET_RADIUS_M;
    commands.spawn((
        Mesh3d(meshes.add(local_patch())),
        MeshMaterial3d(materials.add(Color::srgb(0.29, 0.42, 0.22))),
        Anchor {
            position_m: anchor_m,
            rotation: Quat::IDENTITY,
        },
        Visibility::Hidden,
        LocalFixture,
    ));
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
        Anchor {
            position_m: anchor_m + DVec3::new(0.0, 0.32, 0.0),
            rotation: Quat::IDENTITY,
        },
        Visibility::Hidden,
        LocalFixture,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 13_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::IDENTITY.looking_to(Vec3::new(-1.0, -0.8, -0.45), Vec3::Y),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.72, 0.83, 1.0),
        brightness: 180.0,
        ..default()
    });
    commands.spawn(Camera3d::default());
}

fn preview_relief(p: DVec3) -> f64 {
    let medium = (p.x * 11.0 + p.y * 3.0).sin() * (p.z * 13.0).cos();
    let broad = (p.x * 4.0 + p.z * 1.2).cos() * (p.y * 5.0).sin();
    1600.0 * (broad + 0.33 * medium - 0.16)
}

fn local_patch() -> Mesh {
    let side = 65_u32;
    let positions: Vec<_> = (0..side * side)
        .map(|i| {
            let x = f64::from(i % side) * 0.4 - 12.8;
            let z = f64::from(i / side) * 0.4 - 12.8;
            let curve_m = -(x * x + z * z) / (2.0 * PLANET_RADIUS_M);
            let mound_m = 1.05 * (-((x - 1.6).powi(2) + (z - 2.0).powi(2)) / 4.4).exp();
            [x as f32, (curve_m + mound_m) as f32, z as f32]
        })
        .collect();
    let indices: Vec<_> = (0..(side - 1) * (side - 1))
        .flat_map(|i| {
            let p = i / (side - 1) * side + i % (side - 1);
            [p, p + side, p + 1, p + 1, p + side, p + side + 1]
        })
        .collect();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices));
    mesh.compute_smooth_normals();
    mesh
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

fn controls(
    mut contexts: EguiContexts,
    mut view: ResMut<View>,
    diagnostics: Res<DiagnosticsStore>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    egui::Window::new("Terra")
        .resizable(false)
        .default_pos([16.0, 16.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut view.local, false, "Orbit");
                ui.selectable_value(&mut view.local, true, "Ground fixture");
            });
            if view.local && ui.button("Rebase origin").clicked() {
                view.rebase_requested = true;
            }
            if let Some(frame) = diagnostics
                .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
                .and_then(|value| value.smoothed())
            {
                ui.label(format!("{frame:.1} ms per frame"));
            }
            ui.label("Drag to orbit · Scroll to zoom · F12 to capture");
        });
    view.pointer_over_ui = ctx.egui_wants_pointer_input();
    view.keyboard_in_ui = ctx.egui_wants_keyboard_input();
    Ok(())
}

fn navigation(
    mut commands: Commands,
    mut view: ResMut<View>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if !view.keyboard_in_ui && keys.just_pressed(KeyCode::F12) {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk("terra.png"));
    }
    if view.pointer_over_ui {
        return;
    }
    if buttons.pressed(MouseButton::Left) || buttons.pressed(MouseButton::Right) {
        view.yaw -= f64::from(motion.delta.x) * 0.004;
        view.pitch = (view.pitch + f64::from(motion.delta.y) * 0.004).clamp(-1.52, 1.52);
    }
    if !view.local {
        view.altitude_m = (view.altitude_m * (-f64::from(scroll.delta.y) * 0.15).exp())
            .clamp(100_000.0, 35_000_000.0);
    }
}

fn apply_camera_and_origin(
    mut view: ResMut<View>,
    mut camera: Single<(&mut Transform, &mut Projection), With<Camera3d>>,
    mut anchors: Query<
        (&Anchor, &mut Transform, &mut Visibility, Has<LocalFixture>),
        Without<Camera3d>,
    >,
) {
    let (sin_yaw, cos_yaw) = view.yaw.sin_cos();
    let (sin_pitch, cos_pitch) = view.pitch.sin_cos();
    let radial = DVec3::new(sin_yaw * cos_pitch, sin_pitch, cos_yaw * cos_pitch);
    let (eye, target, near) = if view.local {
        let target = DVec3::new(0.0, PLANET_RADIUS_M + 0.65, 0.0);
        (target + radial * 5.0 + DVec3::Y * 1.4, target, 0.03)
    } else {
        (
            radial * (PLANET_RADIUS_M + view.altitude_m),
            DVec3::ZERO,
            100.0,
        )
    };
    if view.rebase_requested {
        let alternate_origin = DVec3::new(64.0, PLANET_RADIUS_M, -64.0);
        view.origin_m = if view.origin_m == alternate_origin {
            DVec3::Y * PLANET_RADIUS_M
        } else {
            alternate_origin
        };
        view.rebase_requested = false;
    } else if !view.local {
        view.origin_m = DVec3::ZERO;
    } else if view.origin_m == DVec3::ZERO {
        view.origin_m = DVec3::Y * PLANET_RADIUS_M;
    }
    let (transform, projection) = &mut *camera;
    **transform = Transform::from_translation((eye - view.origin_m).as_vec3())
        .looking_to((target - eye).as_vec3(), Vec3::Y);
    if let Projection::Perspective(perspective) = projection.as_mut() {
        perspective.near = near;
        perspective.far = 60_000_000.0;
    }
    for (anchor, mut transform, mut visibility, is_local) in &mut anchors {
        transform.translation = (anchor.position_m - view.origin_m).as_vec3();
        transform.rotation = anchor.rotation;
        *visibility = if is_local == view.local {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

#[derive(Resource)]
struct Capture {
    directory: std::path::PathBuf,
    frames: Vec<f32>,
    stage: usize,
}

fn capture(
    mut commands: Commands,
    mut capture: ResMut<Capture>,
    mut view: ResMut<View>,
    clock: Res<Time<Real>>,
    mut window: Single<&mut Window>,
    mut exit: MessageWriter<AppExit>,
) {
    let elapsed = clock.elapsed_secs();
    let stage_time = [2.0, 4.0, 6.0, 8.0, 9.5, 11.5];
    if elapsed < stage_time[capture.stage] {
        if capture.stage > 0 {
            capture.frames.push(clock.delta_secs() * 1000.0);
        }
        return;
    }
    match capture.stage {
        0 | 2 | 4 => {
            let image = ["orbit", "unused", "ground", "unused", "rebased"][capture.stage];
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(capture.directory.join(format!("{image}.png"))));
        }
        1 => {
            view.local = true;
            window.resolution.set(960.0, 640.0);
        }
        3 => view.rebase_requested = true,
        _ => {
            capture.frames.sort_by(f32::total_cmp);
            let samples = capture.frames.len();
            if samples > 0 {
                println!(
                    "display frames {samples}, p50 {:.2} ms, p95 {:.2} ms",
                    capture.frames[samples / 2],
                    capture.frames[(samples * 95 / 100).min(samples - 1)]
                );
            }
            exit.write(AppExit::Success);
        }
    }
    capture.stage = (capture.stage + 1).min(stage_time.len() - 1);
}
