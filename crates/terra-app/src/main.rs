//! Desktop entrypoint: flags, plugins, the frame system chain, sun and capture.
//!
//! [`main`] turns argv into [`RenderOptions`] plus a [`WorldSettings`] seed and
//! start year, builds the window and plugins, starts the simulation worker, then
//! installs the ordered `Update` chain. This module owns no simulation state: the
//! only mutable `Simulation` lives on the worker thread (`worker.rs`) and the
//! drawable cut lives in `TerrainView` (`terrain_render.rs`). Here they are only
//! joined to Bevy.
//!
//! # Frame order
//!
//! The chained systems run in this order because each step feeds the next:
//!
//! 1. `receive_snapshot` — copy the worker's `Latest` into [`Atlas`].
//! 2. `ui::shortcuts` — keyboard input that may change speed, mode or overlay.
//! 3. `camera::update` — resolve the pose and publish this frame's [`Origin`].
//! 4. `terrain_render::update_terrain` — select/build/stage the next cut for it.
//! 5. `place_fixture` and `vegetation::update` — consume `TerrainView` + `Origin`.
//! 6. `terrain_render::move_origin` — retranslate every `PlanetPosition` after a
//!    rebase, so geometry is never rebuilt for a camera move.
//! 7. `material::update_material_origin`, `update_sun`, `lighting::update` — the
//!    shader, light and atmosphere views of the same origin and snapshot.
//!
//! Capture, replay and lab drivers are added separately and ordered after
//! `move_origin` (after `lighting::update` for the lab), so a driver always
//! observes a fully rebased, lit frame and its writes take effect on the next.
//!
//! # Two publications
//!
//! A *simulation* publication is a new `Arc<WorldSnapshot>` in [`Atlas::latest`].
//! A *terrain* publication is a committed cut in `TerrainView`. They are separate
//! events with separate clocks: the drawn cut may lag, so show its own snapshot
//! time and never relabel it with `Atlas::latest`.
//!
//! See `docs/05-rendering-app.md` §1–2 and `docs/02-architecture.md`.

mod camera;
mod clouds;
mod gpu_check;
mod invocation;
mod lab;
mod lighting;
mod material;
mod orbital;
mod photo;
mod replay;
mod terrain_render;
mod ui;
mod vegetation;
mod worker;

use std::path::PathBuf;

use bevy::{
    asset::embedded_asset,
    camera::{Exposure, Hdr},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    diagnostic::FrameTimeDiagnosticsPlugin,
    light::{SunDisk, atmosphere::ScatteringMedium},
    pbr::AtmosphereSettings,
    prelude::*,
    render::diagnostic::RenderDiagnosticsPlugin,
    window::{
        Monitor, MonitorSelection, PresentMode, PrimaryMonitor, PrimaryWindow, WindowMode,
        WindowPosition,
    },
};
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSettings, time::MILLIS_PER_YEAR};
use terra_landscape::Overlay;

use camera::{CameraRig, Mode, Origin, PlayerCamera};
use invocation::{Args, CaptureOptions};
use photo::{Photo, PhotoPlugin};
use terrain_render::{PlanetPosition, TerrainPlugin, TerrainView};
use worker::{Latest, Speed, Worker};

const SUN_DIRECTION: DVec3 = DVec3::new(0.7, -0.48, 0.53);

/// Fraction of the primary monitor's physical size used by the default window.
///
/// A small border keeps the window visibly windowed rather than fullscreen and
/// leaves the menu bar, dock or taskbar reachable.
const DEFAULT_WINDOW_SCREEN_FRACTION: f32 = 0.95;

/// Physical size of the default window for a monitor of `width` × `height`.
fn default_window_physical_size(width: u32, height: u32) -> (u32, u32) {
    let scale = DEFAULT_WINDOW_SCREEN_FRACTION;
    (
        ((width as f32) * scale).round().max(1.0) as u32,
        ((height as f32) * scale).round().max(1.0) as u32,
    )
}

/// Size and centre the default game window on the primary monitor.
///
/// `WindowPlugin` creates the window before monitor entities exist, so the
/// requested startup resolution is replaced here. Every windowed launch —
/// including capture, lab, replay and benchmark drivers — uses this rule.
/// Only an explicit `--viewport` or a diagnostic fullscreen/maximized request
/// keeps its own size.
fn fit_window_to_monitor(
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    monitors: Query<&Monitor, With<PrimaryMonitor>>,
) {
    let Ok(monitor) = monitors.single() else {
        return;
    };
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    if window.mode != WindowMode::Windowed {
        return;
    }
    let (width, height) =
        default_window_physical_size(monitor.physical_width, monitor.physical_height);
    window.resolution.set_physical_resolution(width, height);
    window.position = WindowPosition::Centered(MonitorSelection::Primary);
    info!(
        "default window: {width}×{height} physical px on a {}×{} monitor",
        monitor.physical_width, monitor.physical_height
    );
}

/// Whether the default large-window rule should run.
///
/// An explicit `--viewport` is a deliberate size request, and fullscreen or
/// maximized already fill the display, so those keep their mode. Every other
/// launch, including captures and the lab, is fitted to the primary monitor.
fn should_fit_window(
    explicit_viewport: bool,
    diagnostic_fullscreen: bool,
    diagnostic_maximized: bool,
) -> bool {
    !explicit_viewport && !diagnostic_fullscreen && !diagnostic_maximized
}

/// Planet-fixed direction *towards* the light for fixture runs.
///
/// Only read in [`SunMode::Fixture`]; a capture stage may rewrite it before the
/// screenshot so glacier/alpine sites are lit from their own local angle.
#[derive(Resource)]
struct SunPosition(DVec3);

/// Which sun the directional light follows.
#[derive(Clone, Copy)]
enum SunMode {
    /// Survey daylight held at the approach site, blended to a view-relative
    /// inspection light once the orbit widens (the shipped look).
    Game,
    /// Fixed [`SunPosition`]; forced for `--lab`, `--capture`, `--flight-replay`,
    /// `--benchmark-window` and `--stress-publication` so repeated runs match.
    Fixture,
    /// Declination and subsolar longitude from the simulation calendar
    /// (`--solar-time`).
    Calendar,
}

/// Point the single directional light at the selected [`SunMode`], staying a
/// no-op while no snapshot exists or the rotation is unchanged.
fn update_sun(
    sun: Res<SunPosition>,
    options: Res<RenderOptions>,
    atlas: Res<Atlas>,
    rig: Res<CameraRig>,
    mut survey_sun: Local<Option<(uuid::Uuid, DVec3)>>,
    mut light: Single<&mut Transform, With<DirectionalLight>>,
) {
    let direction = if matches!(options.sun_mode, SunMode::Fixture) {
        sun.0
    } else {
        let Some(world) = &atlas.latest.snapshot else {
            return;
        };
        let inspection = rig.orbital_inspection_weight();
        if matches!(options.sun_mode, SunMode::Calendar)
            || atlas.illumination == Illumination::Physical
        {
            *survey_sun = None;
            calendar_sun(world.time.millis_of_year())
        } else if inspection >= 1.0 {
            *survey_sun = None;
            rig.orbital_inspection_light()
        } else {
            if survey_sun.is_none_or(|(id, _)| id != world.world_id) {
                *survey_sun = Some((world.world_id, survey_daylight(rig.direction)));
            }
            let daylight = survey_sun.unwrap().1;
            // Hold daylight at the approach site and blend to view-relative light as orbit widens.
            glam::DQuat::IDENTITY.slerp(
                glam::DQuat::from_rotation_arc(daylight, rig.orbital_inspection_light()),
                inspection,
            ) * daylight
        }
    };
    let rotation = Transform::IDENTITY
        .looking_to((-direction).as_vec3(), Vec3::Z)
        .rotation;
    if light.rotation != rotation {
        light.rotation = rotation;
    }
}

/// Calendar sun direction from the simulation clock: obliquity declination plus
/// a subsolar longitude that starts at Greenwich noon and travels west.
fn calendar_sun(millis_of_year: u64) -> DVec3 {
    let millis = millis_of_year as f64;
    let declination = (23.44_f64.to_radians().sin()
        * (std::f64::consts::TAU * (millis / MILLIS_PER_YEAR as f64 - 79.0 / 365.0)).sin())
    .asin();
    // Greenwich noon places the subsolar longitude at zero. It then moves west.
    let longitude = std::f64::consts::TAU * (0.5 - (millis / 86_400_000.0).fract());
    DVec3::new(
        declination.cos() * longitude.cos(),
        declination.cos() * longitude.sin(),
        declination.sin(),
    )
}

/// Fixed afternoon survey daylight in the site's local tangent frame.
fn survey_daylight(direction: DVec3) -> DVec3 {
    let (east, north) = camera::tangent(direction);
    (0.55 * direction - 0.76 * east + 0.34 * north).normalize()
}

/// Lighting style for the sun: inspection (studio-like, follows the view) or
/// physical (calendar day/night). Toggled at runtime by the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Illumination {
    Inspection,
    Physical,
}

/// Render and quality switches parsed once from argv and shared read-only.
///
/// Every field is a pure presentation choice; none changes simulation state.
/// `parse` never fails — an unknown flag is simply ignored by every predicate.
/// Capture, lab and benchmark runs force a scale factor of 1.0 elsewhere so the
/// pixel measurements these flags gate are reproducible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayerFilter {
    Terrain,
    Water,
    Cover,
    Sky,
}

#[derive(Component)]
struct SkyLayer;

#[derive(Clone, Copy, Resource)]
struct RenderOptions {
    unlit: bool,
    nearest: bool,
    atmosphere: bool,
    sun: bool,
    ambient: bool,
    shadows: bool,
    long_shadows: bool,
    foliage_transmission: bool,
    specular: bool,
    detail: bool,
    material_normals: bool,
    water: bool,
    vegetation: bool,
    orbital_view: orbital::AtlasView,
    sun_mode: SunMode,
    orbital_roots: bool,
    only_layer: Option<LayerFilter>,
}

impl RenderOptions {
    /// Read flags from the parsed process arguments. `--unlit` also implies no
    /// atmosphere, and the sun mode defaults to `Fixture` for every automated
    /// (non-interactive) driver unless `--game-light` asks otherwise.
    fn parse(args: &Args) -> Self {
        let has = |flag| args.has(flag);
        Self {
            unlit: has("--unlit"),
            nearest: has("--nearest"),
            atmosphere: !has("--no-atmosphere") && !has("--unlit"),
            sun: !has("--no-sun"),
            ambient: !has("--no-ambient"),
            shadows: !has("--no-shadows"),
            long_shadows: !has("--local-shadows"),
            foliage_transmission: !has("--no-foliage-transmission"),
            specular: !has("--no-specular"),
            detail: !has("--no-detail"),
            material_normals: !has("--no-material-normals"),
            water: !has("--no-water"),
            vegetation: !has("--no-vegetation"),
            orbital_view: if has("--orbital-weights") {
                orbital::AtlasView::Weights
            } else if has("--orbital-directions") {
                orbital::AtlasView::Directions
            } else if has("--orbital-swatches") {
                orbital::AtlasView::Swatches
            } else {
                orbital::AtlasView::Natural
            },
            sun_mode: if has("--solar-time") {
                SunMode::Calendar
            } else if !has("--game-light")
                && (has("--lab")
                    || has("--capture")
                    || has("--flight-replay")
                    || has("--benchmark-window")
                    || has("--stress-publication"))
            {
                SunMode::Fixture
            } else {
                SunMode::Game
            },
            orbital_roots: has("--orbital-roots"),
            only_layer: if has("--only-terrain") {
                Some(LayerFilter::Terrain)
            } else if has("--only-water") {
                Some(LayerFilter::Water)
            } else if has("--only-cover") {
                Some(LayerFilter::Cover)
            } else if has("--only-sky") {
                Some(LayerFilter::Sky)
            } else {
                None
            },
        }
    }

    /// Reflected energy for a material, or zero when specular response is off.
    fn reflectance(self, default: f32) -> f32 {
        if self.specular { default } else { 0.0 }
    }
}

/// Main-world mirror of the worker's [`Latest`] plus presentation-only UI state.
///
/// `latest` is replaced wholesale by `receive_snapshot`; the remaining fields are
/// owned by the UI, capture and lab drivers. When `settings` is replaced by a new
/// world it carries that snapshot's seed/frequency into the settings panel.
///
/// `lab_publication` lets a lab stage publish a hand-built snapshot/revision pair
/// without waiting for the worker cadence; `update_terrain` prefers it over
/// `latest` while it is present.
#[derive(Resource)]
struct Atlas {
    latest: Latest,
    lab_publication: Option<(
        std::sync::Arc<terra_core::simulation::WorldSnapshot>,
        terra_landscape::Revisions,
    )>,
    overlay: Overlay,
    illumination: Illumination,
    clouds: bool,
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
            lab_publication: None,
            overlay: Overlay::Natural,
            illumination: Illumination::Inspection,
            clouds: false,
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

impl Atlas {
    /// Initial presentation switches read from the parsed command line.
    fn from_args(args: &Args) -> Self {
        Self {
            illumination: if args.has("--physical-light") {
                Illumination::Physical
            } else {
                Illumination::Inspection
            },
            clouds: !args.has("--no-clouds")
                && (args.has("--clouds")
                    || ![
                        "--lab",
                        "--capture",
                        "--flight-replay",
                        "--benchmark-window",
                        "--stress-publication",
                        "--check-gpu",
                    ]
                    .iter()
                    .any(|flag| args.has(flag))),
            ..Self::default()
        }
    }
}

/// The two hand-placed local props, both hidden unless ground-refined.
#[derive(Component)]
enum LocalObject {
    Marker,
    Shelter,
}

/// Handles for the embedded survey-marker animation clip.
#[derive(Resource)]
struct MarkerAnimation {
    graph: Handle<AnimationGraph>,
    node: AnimationNodeIndex,
}

/// Marks the spawned planet atmosphere shell so lighting can move it with the
/// sea datum.
#[derive(Component)]
struct PlanetAtmosphere;

/// Parse argv, build the app, install systems and run.
///
/// Order matters: the window resolution must be known before `DefaultPlugins`,
/// `RenderOptions` before `setup_materials`, and `Worker` before the first
/// `receive_snapshot`.
fn main() {
    let mut app = App::new();
    let args = Args::from_env();
    let render_options = RenderOptions::parse(&args);
    let lab = lab::Lab::parse(&args);
    let start_at = args.value("--start-at").map(lab::Fixture::named);
    let mut settings = WorldSettings::default();
    if let Some(fixture) = &start_at {
        settings.seed = fixture.seed;
        settings.frequency = fixture.frequency;
    }
    if let Some(seed) = args.value("--seed") {
        settings.seed = seed.parse().expect("--seed must be a signed integer");
    }
    if let Some(frequency) = args.value("--frequency") {
        settings.frequency = frequency
            .parse()
            .expect("--frequency must be a positive integer");
    }
    let start_year = args
        .value("--age")
        .map_or(start_at.as_ref().map_or(0, |f| f.year), |value| {
            value
                .parse()
                .expect("--age must be a nonnegative number of years")
        });
    if let Some(lab) = &lab {
        settings.seed = lab.fixture.seed;
        settings.frequency = lab.fixture.frequency;
    }
    let start_year = lab.as_ref().map_or(start_year, |lab| lab.fixture.year);
    let diagnostic_viewport = args.viewport();
    let diagnostic_fullscreen = args.has("--diagnostic-fullscreen");
    let diagnostic_maximized = args.has("--diagnostic-maximized");
    let capture_resolution = diagnostic_fullscreen
        || diagnostic_viewport.is_some()
        || lab.is_some()
        || [
            "--capture",
            "--flight-replay",
            "--benchmark-window",
            "--stress-publication",
        ]
        .into_iter()
        .any(|flag| args.has(flag));
    let [width, height] = diagnostic_viewport.unwrap_or([1600, 1000]);
    let mut resolution = bevy::window::WindowResolution::new(width, height);
    if capture_resolution && !diagnostic_fullscreen && !diagnostic_maximized {
        resolution = resolution.with_scale_factor_override(1.0);
    }
    let mut window = Window {
        title: "Terra".into(),
        resolution,
        present_mode: PresentMode::AutoVsync,
        ..default()
    };
    if diagnostic_fullscreen {
        window.mode =
            bevy::window::WindowMode::BorderlessFullscreen(bevy::window::MonitorSelection::Primary);
    } else if diagnostic_maximized {
        window.set_maximized(true);
    }
    app.add_plugins((
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(window),
            ..default()
        }),
        EguiPlugin::default(),
        material::GroundMaterialPlugin,
        TerrainPlugin::new(if args.has("--lab-raw-bed") {
            terra_landscape::ParentSource::Physical
        } else {
            terra_landscape::ParentSource::Macro
        }),
        PhotoPlugin,
        FrameTimeDiagnosticsPlugin::default(),
    ))
    .insert_resource(ClearColor(Color::linear_rgb(0.0, 0.0, 0.002)))
    .insert_resource(Worker::start(settings, start_year))
    .insert_resource(render_options)
    .insert_resource(Atlas::from_args(&args))
    .insert_resource(CameraRig::starting_at(start_at.as_ref().map(|f| f.pose)))
    .init_resource::<Origin>()
    .init_resource::<vegetation::Vegetation>()
    .init_resource::<vegetation::PlantAssets>()
    .add_systems(Startup, vegetation::setup)
    .insert_resource(SunPosition(SUN_DIRECTION))
    .add_systems(Startup, setup);
    if should_fit_window(
        diagnostic_viewport.is_some(),
        diagnostic_fullscreen,
        diagnostic_maximized,
    ) {
        app.add_systems(Startup, fit_window_to_monitor);
    }
    app.add_systems(EguiPrimaryContextPass, ui::controls)
        .add_systems(
            Update,
            (
                receive_snapshot,
                ui::shortcuts.run_if(not(resource_exists::<lab::Lab>)),
                camera::update,
                terrain_render::update_terrain,
                apply_layer_filter,
                place_fixture,
                vegetation::update,
                terrain_render::move_origin,
                material::update_material_origin,
                update_sun,
                lighting::update,
            )
                .chain(),
        )
        .add_systems(Update, play_marker);
    embedded_asset!(app, "survey-marker.gltf");
    if args.has("--check-gpu") {
        app.add_systems(Startup, gpu_check::verify_height_texture);
        app.add_plugins(RenderDiagnosticsPlugin);
    }
    // Optional drivers. All three run after `move_origin` so they see the frame's
    // final camera-relative transforms; the lab adds a pre-camera rebase step.
    if let Some(options) = CaptureOptions::parse(&args) {
        std::fs::create_dir_all(&options.directory).expect("create capture directory");
        app.insert_resource(Capture {
            directory: options.directory,
            samples: Vec::new(),
            stage: 0,
            started: None,
            site: options.site,
            audit: options.audit,
        })
        .add_systems(Update, capture.after(terrain_render::move_origin));
    }
    if let Some(replay) = replay::Replay::parse(&args) {
        app.insert_resource(replay)
            .add_systems(Update, replay::drive.after(terrain_render::move_origin));
    }
    if let Some(lab) = lab {
        app.insert_resource(lab)
            .add_message::<lab::RebaseLabCamera>()
            .add_systems(Update, lab::rebase.before(camera::update))
            .add_systems(Update, lab::drive.after(lighting::update));
    }
    lighting::install(&mut app);
    if render_options.atmosphere && render_options.sun {
        clouds::install(&mut app);
    }
    app.run();
}

/// Diagnostic per-layer filter for `--only-*` captures.
#[allow(clippy::type_complexity)]
fn apply_layer_filter(
    options: Res<RenderOptions>,
    mut query: Query<
        (
            &mut Visibility,
            Option<&terrain_render::SolidLayer>,
            Option<&terrain_render::WaterLayer>,
            Option<&terrain_render::CoverLayer>,
            Option<&SkyLayer>,
        ),
        Or<(
            With<terrain_render::SolidLayer>,
            With<terrain_render::WaterLayer>,
            With<terrain_render::CoverLayer>,
            With<SkyLayer>,
        )>,
    >,
) {
    let Some(only) = options.only_layer else {
        return;
    };
    for (mut visibility, solid, water, cover, sky) in &mut query {
        let show = match only {
            LayerFilter::Terrain => solid.is_some(),
            LayerFilter::Water => water.is_some(),
            LayerFilter::Cover => cover.is_some(),
            LayerFilter::Sky => sky.is_some(),
        };
        *visibility = if show {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

/// Spawn the persistent scene: player camera, optional atmosphere shell, sun,
/// ambient fill, the embedded survey marker and the procedural shelter.
///
/// The marker and shelter are spawned hidden; `place_fixture` is the only system
/// that makes them visible, and it needs a ground-refined drawn cut.
fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut medium: ResMut<Assets<ScatteringMedium>>,
    assets: Res<AssetServer>,
    options: Res<RenderOptions>,
) {
    commands.spawn((
        Camera3d::default(),
        PlayerCamera,
        Hdr,
        if options.unlit {
            Tonemapping::None
        } else {
            Tonemapping::AgX
        },
        if options.unlit {
            DebandDither::Disabled
        } else {
            DebandDither::Enabled
        },
        Exposure { ev100: 14.55 },
        AtmosphereSettings {
            aerial_view_lut_max_distance: 140_000.0,
            ..default()
        },
        Msaa::Sample4,
    ));
    if options.atmosphere {
        commands.spawn((
            lighting::atmosphere(&mut medium),
            PlanetAtmosphere,
            SkyLayer,
            PlanetPosition(DVec3::ZERO),
            Transform::IDENTITY,
        ));
    }
    commands.spawn((
        DirectionalLight {
            illuminance: if options.sun { 88_000.0 } else { 0.0 },
            color: Color::linear_rgb(1.0, 0.95, 0.86),
            shadow_maps_enabled: options.shadows,
            ..default()
        },
        lighting::local_shadows(),
        Transform::IDENTITY.looking_to((-SUN_DIRECTION).as_vec3(), Vec3::Z),
        SunDisk::EARTH,
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::linear_rgb(0.75, 0.87, 1.0),
        brightness: 0.0,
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

/// Copy the worker's `Latest` into [`Atlas`] and reset selection on a world swap.
///
/// Only a changed `world_id` clears the selected point; a regenerated or loaded
/// world is a new `generation` but keeps the camera and overlay. A snapshot from
/// the same world (any time advance) leaves selection alone so the inspection
/// panel follows the same geological feature.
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

/// Show the marker and shelter only where the drawn cut can actually carry them.
///
/// Both are hidden every frame and re-enabled only when all of these hold: the
/// camera is in Ground mode with a gated ground fix, the speed is not `Max`, the
/// published world matches the world that is drawn, the marker is deployed, and
/// `placement_ground_at(.., 16)` finds dry level-16 ground. The height comes from
/// the canonical surface, the yaw from the marker's radial direction, and the
/// translation is made camera-relative with the current [`Origin`].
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
        if let Some(ground) = terrain.placement_ground_at(position, 16) {
            transform.translation = (ground.position_m - origin.0).as_vec3();
            transform.rotation = camera::marker_rotation(position);
            *visible = Visibility::Visible;
        }
    }
}

/// Attach and loop the survey-marker clip on every newly instantiated player.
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

/// `--capture` state machine: fixed stage times, collected frame deltas, site.
///
/// `samples` collects the wall-clock frame interval between stages. It is a
/// display-cadence sample only — no GPU timestamp is taken here; `replay.rs`
/// reports GPU pass time, and often none is available.
#[derive(Resource)]
struct Capture {
    directory: PathBuf,
    samples: Vec<f32>,
    stage: usize,
    started: Option<f64>,
    site: Option<String>,
    audit: bool,
}

/// The fixture sun a capture stage may rewrite.
///
/// Kept as a `SystemParam` because `capture` already uses most of its argument
/// budget; the window is intentionally not resized, so every stage uses the same
/// large default window.
#[derive(bevy::ecs::system::SystemParam)]
struct CaptureScene<'w> {
    sun: ResMut<'w, SunPosition>,
}

/// Advance the fixed storyboard: orbit → flight → ground → forced rebase → exit.
///
/// Stages fire at `stages` seconds after the first frame with at least one terrain
/// tile; they wait for terrain rather than for a fixed startup delay, so a slow
/// first build does not shift the schedule. Even stages 0/2/4/6 write a PNG and
/// print the terrain diagnostic; 1 switches to Flight and picks the site, 3
/// switches to Ground, 5 sets `force_rebase`, and 7 prints p50/p95 frame deltas
/// and exits. The window keeps its startup size for every stage.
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
    // Stage clock in seconds since terrain first became resident.
    let stages = [1.8, 3.0, 5.6, 7.0, 9.8, 11.0, 12.8, 14.2];
    if elapsed < stages[capture.stage] {
        // Only sample between stages: the first stage has no previous frame and
        // the exit stage must not include its own reporting cost.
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
            println!(
                "pose direction={:?} heading={} tilt={} clearance={} sun={:?}",
                rig.direction.to_array(),
                rig.heading,
                rig.tilt,
                rig.altitude_m,
                scene.sun.0.to_array()
            );
            println!("{}", terrain.diagnostic());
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
        }
        3 => {
            rig.mode = Mode::Ground;
            scene.sun.0 = SUN_DIRECTION;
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

/// Start a flight over the highest relief cell that faces the fixture sun, a
/// little south and west of the peak so the mountain sits ahead of the camera.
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

/// `--audit`: reproject displayed flight hits against the canonical surface.
///
/// The ray grid follows the current flight viewport (the large window), so a
/// wider window produces more horizontal rows of the same angular grid. For each
/// hit that is solid land within 45 km, the canonical solid point is projected
/// back through the same pinhole; the distance in pixels between that projection
/// and the original ray is the display-vs-canonical error. Sky and water rays and
/// misses are excluded, and the count of misses is printed so a large error
/// cannot hide behind few samples.
fn audit_flight_geometry(terrain: &TerrainView, rig: &CameraRig) {
    let Some(snapshot) = terrain.snapshot() else {
        return;
    };
    let landscape = terra_landscape::Landscape::new(snapshot);
    let right = rig.forward.cross(rig.up).normalize();
    let focal = rig.terrain_view().focal_pixels;
    let height = f64::from(rig.viewport.y.max(1.0));
    let width = f64::from(rig.viewport.x.max(1.0));
    let slope = height / (2.0 * focal);
    let mut error = Vec::new();
    let mut misses = 0;
    for row in 0..11 {
        let y = 1.0 - f64::from(row) * 0.2;
        for col in 0..15 {
            let x = (f64::from(col) / 7.0 - 1.0) * width / height;
            let ray = (rig.forward + slope * (x * right + y * rig.up)).normalize();
            let Some(hit) = terrain.hit(rig.eye_m, ray) else {
                misses += 1;
                continue;
            };
            if hit.is_water || hit.distance_m > 45_000.0 {
                continue;
            }
            let p = hit.point.position_m.normalize();
            let height = landscape.solid_m(p);
            let canonical =
                p * (PLANET_RADIUS_M + landscape.snapshot.sea_level_m + height) - rig.eye_m;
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

#[cfg(test)]
mod lighting_tests {
    use super::*;
    use terra_core::simulation::Simulation;

    #[test]
    fn day_night_lighting_can_be_toggled_at_calendar_midnight() {
        let world = Simulation::new(WorldSettings {
            frequency: 3,
            ..default()
        })
        .unwrap()
        .snapshot();
        let mut app = App::new();
        let mut options = RenderOptions::parse(&Args::default());
        options.sun_mode = SunMode::Game;
        app.insert_resource(options)
            .insert_resource(SunPosition(SUN_DIRECTION))
            .insert_resource(Atlas {
                latest: Latest {
                    snapshot: Some(std::sync::Arc::new(world)),
                    ..default()
                },
                ..default()
            })
            .init_resource::<CameraRig>()
            .add_systems(Update, update_sun);
        let light = app
            .world_mut()
            .spawn((DirectionalLight::default(), Transform::IDENTITY))
            .id();
        {
            let mut rig = app.world_mut().resource_mut::<CameraRig>();
            rig.direction = DVec3::X;
            rig.mode = Mode::Flight;
            rig.altitude_m = 10_000.0;
        }
        let direction = |app: &App| app.world().get::<Transform>(light).unwrap().back();
        app.update();
        let daylight = direction(&app);
        assert!((daylight.x - survey_daylight(DVec3::X).x as f32).abs() < 1e-6);

        app.world_mut().resource_mut::<CameraRig>().direction = DVec3::Y;
        app.update();
        assert_eq!(direction(&app), daylight);

        app.world_mut().resource_mut::<Atlas>().illumination = Illumination::Physical;
        app.update();
        assert!(direction(&app).x < -0.75);

        {
            let mut rig = app.world_mut().resource_mut::<CameraRig>();
            rig.mode = Mode::Orbit;
            rig.direction = DVec3::X;
            rig.forward = -DVec3::X;
            rig.up = DVec3::Z;
            rig.altitude_m = 12_000_000.0;
        }
        app.update();
        assert!(direction(&app).x < -0.75);

        app.world_mut().resource_mut::<Atlas>().illumination = Illumination::Inspection;
        app.update();
        assert!(direction(&app).x > 0.75);
    }
}

#[cfg(test)]
mod invocation_option_tests {
    use super::*;

    fn parse(tokens: &[&str]) -> RenderOptions {
        RenderOptions::parse(&Args::from_values(
            tokens.iter().map(|token| (*token).to_owned()),
        ))
    }

    #[test]
    fn interactive_defaults_keep_every_feature_on_and_the_game_sun() {
        let options = parse(&[]);
        assert!(options.atmosphere && options.sun && options.ambient && options.shadows);
        assert!(options.material_normals && options.detail && options.water && options.vegetation);
        assert!(matches!(options.sun_mode, SunMode::Game));
        assert!(matches!(options.orbital_view, orbital::AtlasView::Natural));
    }

    #[test]
    fn automated_drivers_pin_the_fixture_sun_unless_game_light_is_asked_for() {
        for flag in [
            "--lab",
            "--capture",
            "--flight-replay",
            "--benchmark-window",
            "--stress-publication",
        ] {
            assert!(matches!(parse(&[flag]).sun_mode, SunMode::Fixture));
        }
        assert!(matches!(
            parse(&["--capture", "--game-light"]).sun_mode,
            SunMode::Game
        ));
        assert!(matches!(
            parse(&["--solar-time"]).sun_mode,
            SunMode::Calendar
        ));
    }

    #[test]
    fn unlit_implies_no_atmosphere_and_individual_switches_stay_independent() {
        let unlit = parse(&["--unlit"]);
        assert!(unlit.unlit && !unlit.atmosphere && unlit.sun);
        let bare = parse(&["--no-detail", "--no-material-normals", "--no-water"]);
        assert!(!bare.detail && !bare.material_normals && !bare.water);
        assert!(bare.atmosphere && bare.vegetation);
    }

    #[test]
    fn atlas_startup_switches_come_from_the_same_parsed_arguments() {
        let atlas = Atlas::from_args(&Args::from_values(
            ["--physical-light", "--clouds"].map(str::to_owned),
        ));
        assert_eq!(atlas.illumination, Illumination::Physical);
        assert!(atlas.clouds);
        assert_eq!(Atlas::default().illumination, Illumination::Inspection);
        let startup = |tokens: &[&str]| {
            Atlas::from_args(&Args::from_values(
                tokens.iter().map(|token| (*token).to_owned()),
            ))
        };
        assert!(startup(&[]).clouds);
        assert!(!startup(&["--lab", "capture-dir"]).clouds);
        assert!(!startup(&["--no-clouds"]).clouds);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn every_default_launch_uses_the_large_window_rule() {
        assert!(should_fit_window(false, false, false));
        // An explicit viewport or fullscreen/maximized request keeps its size.
        assert!(!should_fit_window(true, false, false));
        assert!(!should_fit_window(false, true, false));
        assert!(!should_fit_window(false, false, true));
    }

    #[test]
    fn default_window_fits_inside_the_monitor_without_being_fullscreen() {
        assert_eq!(default_window_physical_size(3024, 1964), (2873, 1866));
        assert_eq!(default_window_physical_size(1920, 1080), (1824, 1026));
        assert_eq!(default_window_physical_size(1, 1), (1, 1));
        for (width, height) in [(1280, 800), (2560, 1440), (3840, 2160)] {
            let (window_width, window_height) = default_window_physical_size(width, height);
            assert!(window_width < width && window_height < height);
            assert!(window_width as f32 >= width as f32 * 0.85);
            assert!(window_height as f32 >= height as f32 * 0.85);
        }
    }
}
