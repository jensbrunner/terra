//! First-person navigation on a planet-fixed sphere.
//!
//! Live flight and walking share one eye position. Terrain clearance controls
//! speed and refinement, while the local horizon is transported across poles.
//! Only the final transform is relative to the moving render origin.

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use glam::{DQuat, DVec3};
use terra_core::PLANET_RADIUS_M;
use terra_landscape::cut::{SEGMENTS, View};

use crate::{
    Atlas,
    lab::{Mode, Pose},
    terrain_render::TerrainView,
};

/// Marker for the single first-person/strategy camera entity.
#[derive(Component)]
pub struct PlayerCamera;

const FIELD_OF_VIEW: f64 = 54.0 * std::f64::consts::PI / 180.0;
/// Ground uses the finest cube grid around the walker and reserves a surrounding cut.
const GROUND_LEVEL: u8 = terra_landscape::MAX_LEVEL;
const EYE_HEIGHT_M: f64 = 1.68;
const APPROACH_M: f64 = 38.0;
const MAX_ALTITUDE_M: f64 = 35_000_000.0;
pub(crate) const GROUND_READY_LEVEL: u8 = 17;
const AIR_FOCUS_LEVEL: u8 = 17;
/// Minimum eye clearance above drawn geometry while zooming through the air.
const MIN_AIR_CLEARANCE_M: f64 = 12.0;
const GROUND_BUDGET: usize = 460;
const TRANSIT_BUDGET: usize = 700;
const AIR_BUDGET: usize = 2_800;
const GROUND_TARGET_ERROR_PIXELS: f64 = 1.8;
const TARGET_VERTEX_PIXELS: f64 = 2.5;

/// Geocentric offset subtracted from every drawn position.
///
/// See the module docs for the interval and precision contract. Read it as
/// "absolute metres minus this equals the f32 transform used for rendering".
#[derive(Resource, Default)]
pub struct Origin(pub DVec3);

/// Authoritative navigation pose and input state.
#[derive(Resource)]
pub struct CameraRig {
    /// Unit planet-fixed direction from the centre towards the camera.
    pub direction: DVec3,
    /// Current eye clearance above the local terrain or water.
    pub altitude_m: f64,
    /// Screen yaw around the local horizon, radians.
    pub heading: f64,
    /// Look angle from nadir in radians.
    pub tilt: f64,
    pub look_locked: bool,
    pub motion_m_s: f64,
    pub travel_scale: f64,
    pub on_foot: bool,
    pub waiting_for_ground: bool,
    /// Absolute geocentric eye position; never camera-relative.
    pub eye_m: DVec3,
    /// Unit view basis derived from `direction`, `heading` and `tilt`.
    pub forward: DVec3,
    pub up: DVec3,
    /// Set by capture, lab and the UI rebase control to move [`Origin`] on the next
    /// update even when the camera has not drifted past the interval.
    pub force_rebase: bool,
    /// The fine surface near the eye is resident.
    pub ground_ready: bool,
    /// Radial anchor of the current world's marker and shelter.
    pub ground_anchor: Option<DVec3>,
    /// A radial dive gives the terrain worker a stable landing target.
    descending_radially: bool,
    obstruction: Option<(Obstacle, f64)>,
    focus_world: Option<uuid::Uuid>,
    start_pose: Option<Pose>,
    held_pose: Option<Pose>,
    pub(crate) viewport: Vec2,
}

impl Default for CameraRig {
    fn default() -> Self {
        let direction = DVec3::new(1.0, 0.22, 0.62).normalize();
        Self {
            direction,
            altitude_m: 12_000_000.0,
            heading: 0.0,
            tilt: 0.0,
            look_locked: false,
            motion_m_s: 0.0,
            travel_scale: 1.0,
            on_foot: false,
            waiting_for_ground: false,
            eye_m: direction * (PLANET_RADIUS_M + 12_000_000.0),
            forward: -direction,
            up: DVec3::Z,
            force_rebase: false,
            ground_ready: false,
            ground_anchor: None,
            descending_radially: false,
            obstruction: None,
            focus_world: None,
            start_pose: None,
            held_pose: None,
            viewport: Vec2::new(1080.0, 760.0),
        }
    }
}

impl CameraRig {
    /// Start with an optional fixture pose; consumed on the first update that has
    /// a world, after which the rig is fully interactive.
    pub fn starting_at(start_pose: Option<crate::lab::Pose>) -> Self {
        Self {
            start_pose,
            ..default()
        }
    }

    pub fn bookmark(&mut self, pose: Pose) {
        self.start_pose = Some(pose);
    }

    /// Storyboards and benchmarks can hold a geographic pose across frames.
    pub fn hold_pose(&mut self, pose: Pose) {
        self.held_pose = Some(pose);
    }

    pub fn near_surface(&self) -> bool {
        self.altitude_m <= APPROACH_M + 0.01
    }

    pub fn settled_speed_m_s(&self) -> f64 {
        travel_speed(self.altitude_m) * self.travel_scale
    }

    pub fn focal_pixels(&self) -> f64 {
        f64::from(self.viewport.y) / (2.0 * (FIELD_OF_VIEW / 2.0).tan())
    }

    /// Studio light used when the orbit is wide: a fixed offset from the current
    /// view direction, not a physical sun.
    pub fn orbital_inspection_light(&self) -> DVec3 {
        let right = self.forward.cross(self.up);
        (self.direction + 0.59 * self.up - 0.47 * right).normalize()
    }

    /// Blend from local daylight into wide-view inspection lighting by clearance.
    pub fn orbital_inspection_weight(&self) -> f64 {
        transition(self.altitude_m, 40_000.0, 200_000.0)
    }

    pub fn terrain_view(&self) -> View {
        let altitude = self.altitude_m;
        let aspect = f64::from(self.viewport.x / self.viewport.y.max(1.0)).max(1.0);
        // At boost the descent from 750 km to the approach reserve takes
        // about seven seconds. Request the balanced landing cut before a
        // broad transit cut starts solving unrelated regional domains.
        let approach = self.waiting_for_ground
            || (self.descending_radially && !self.near_surface() && altitude <= 750_000.0);
        let focus_level = if approach {
            Some(GROUND_READY_LEVEL)
        } else if self.near_surface() {
            Some(GROUND_LEVEL)
        } else if altitude < 500.0 {
            let steps = (altitude / MIN_AIR_CLEARANCE_M).log2().floor();
            Some(AIR_FOCUS_LEVEL - steps.clamp(0.0, 5.0) as u8)
        } else {
            None
        };
        let fast = self.motion_m_s > 22.0_f64.max(0.18 * altitude);
        let air = transition(altitude, APPROACH_M, 2_500.0);
        let distant = transition(altitude, 3_000_000.0, 9_000_000.0);
        let settled_budget =
            GROUND_BUDGET as f64 + air * (AIR_BUDGET - GROUND_BUDGET) as f64 - distant * 900.0;
        let budget = if approach {
            GROUND_BUDGET as f64
        } else if fast {
            settled_budget.min(TRANSIT_BUDGET as f64)
        } else {
            settled_budget
        };
        let wide_detail = if !fast && (400_000.0..4_000_000.0).contains(&altitude) {
            10
        } else {
            8
        };
        let max_level = detail_level(altitude, f64::from(self.viewport.y)).max(wide_detail);
        View {
            eye_m: self.eye_m,
            forward: self.forward,
            focal_pixels: self.focal_pixels(),
            half_angle: ((FIELD_OF_VIEW / 2.0).tan() * aspect.hypot(1.0)).atan(),
            target_error_pixels: GROUND_TARGET_ERROR_PIXELS
                + air * (4.0 - GROUND_TARGET_ERROR_PIXELS)
                + if fast { 3.0 } else { 0.0 },
            maximum_level: max_level.max(focus_level.unwrap_or(0)),
            budget: budget.round() as usize,
            minimum_level: 1,
            refine_at: focus_level.map(|level| (self.direction, level)),
            target_vertex_pixels: (!approach && altitude < 2_000_000.0).then(|| {
                9.0 + 19.0 * (1.0 - transition(altitude, 200.0, 1_500.0))
                    + 24.0 * transition(altitude, 400_000.0, 2_000_000.0)
                    + if fast { 12.0 } else { 0.0 }
            }),
        }
    }
}

/// Quadtree level whose drawn vertex spacing matches the pixel footprint.
///
/// `pixel_m = 2·altitude·tan(FOV/2) / viewport_y` is the ground size of one
/// pixel at nadir; `vertex_m = 2·R / (2^level · SEGMENTS)` is the spacing of a
/// level patch with `SEGMENTS` intervals. The smallest level that keeps
/// `vertex_m` within [`TARGET_VERTEX_PIXELS`] is clamped to `[4, 15]` so a wide
/// orbit does not ask for a needless cut and an aircraft does not exceed the
/// ground-focus range. A pure helper so the pose policy is unit-testable.
pub fn detail_level(altitude_m: f64, viewport_y: f64) -> u8 {
    let pixel_m = 2.0 * altitude_m * (FIELD_OF_VIEW / 2.0).tan() / viewport_y.max(1.0);
    let ratio =
        2.0 * PLANET_RADIUS_M / (TARGET_VERTEX_PIXELS * pixel_m.max(1e-6) * f64::from(SEGMENTS));
    (ratio.log2().ceil() as i32).clamp(4, 15) as u8
}

/// Inputs the rig needs; bundled because `update` exceeds the argument budget.
#[derive(bevy::ecs::system::SystemParam)]
pub struct NavigationInput<'w, 's> {
    vegetation: Res<'w, crate::vegetation::Vegetation>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    motion: Res<'w, AccumulatedMouseMotion>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    time: Res<'w, Time>,
    window: Single<'w, 's, (&'static Window, &'static mut CursorOptions), With<PrimaryWindow>>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PilotInput {
    pub forward: f64,
    pub right: f64,
    pub rise: f64,
    pub throttle: f64,
}

fn transition(value: f64, low: f64, high: f64) -> f64 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn travel_speed(clearance: f64) -> f64 {
    3.5 + 0.56 * clearance * transition(clearance, 4.0, 75.0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Obstacle {
    Refining,
    Water,
    Slope,
    Shelter,
    Trunk,
}

impl CameraRig {
    fn record_obstacle(&mut self, obstacle: Option<Obstacle>, dt: f64) {
        self.obstruction = obstacle.map(|reason| {
            let elapsed = self
                .obstruction
                .filter(|(old, _)| *old == reason)
                .map_or(0.0, |(_, t)| t);
            (reason, elapsed + dt)
        });
    }

    pub(super) fn landing_hint(&self, max_speed: bool) -> Option<&'static str> {
        let (reason, elapsed) = self.obstruction?;
        if elapsed < 0.35 {
            return None;
        }
        Some(match reason {
            Obstacle::Refining if max_speed => "Max speed · Space to pause and refine",
            Obstacle::Refining => "Refining terrain · hold to continue",
            Obstacle::Water => "Water ahead · E to rise",
            Obstacle::Slope => "Steep slope · E to fly over",
            Obstacle::Shelter => "Shelter · move around it",
            Obstacle::Trunk => "Tree trunk · sidestep with A or D",
        })
    }
}

#[derive(Clone, Copy)]
struct Support {
    radius: f64,
    normal: DVec3,
    ready: bool,
    wet: bool,
}

impl Support {
    fn landing_obstacle(self) -> Option<Obstacle> {
        if !self.ready {
            Some(Obstacle::Refining)
        } else if self.wet {
            Some(Obstacle::Water)
        } else {
            None
        }
    }

    fn step_obstacle(
        self,
        next: DVec3,
        anchor: Option<DVec3>,
        tree: impl FnOnce() -> bool,
    ) -> Option<Obstacle> {
        if let Some(reason) = self.landing_obstacle() {
            Some(reason)
        } else if self.normal.dot(next) < 0.5 {
            Some(Obstacle::Slope)
        } else if anchor.is_some_and(|anchor| inside_shelter(next, anchor)) {
            Some(Obstacle::Shelter)
        } else {
            tree().then_some(Obstacle::Trunk)
        }
    }

    fn floor(self) -> f64 {
        self.radius
            + if !self.ready {
                APPROACH_M
            } else if self.wet {
                3.0
            } else {
                EYE_HEIGHT_M
            }
    }
}

/// Use the committed terrain for collision. Until local geometry arrives, the
/// approach keeps a clearance reserve over both the displayed and physical bed.
fn support(terrain: &TerrainView, p: DVec3, eye_radius: f64) -> Support {
    let Some(world) = terrain.world() else {
        return Support {
            radius: PLANET_RADIUS_M,
            normal: p,
            ready: false,
            wet: false,
        };
    };
    let sea = PLANET_RADIUS_M + world.sea_level_m;
    if eye_radius - sea > 35_000.0 {
        return Support {
            radius: sea,
            normal: p,
            ready: false,
            wet: false,
        };
    }
    let drawn = terrain
        .ground_at(p, 0)
        .map_or(sea, |point| point.position_m.length());
    let fine = (eye_radius - drawn < 130.0)
        .then(|| terrain.canonical_ground_at(p, GROUND_READY_LEVEL))
        .flatten();
    if let Some(ground) = fine {
        let water = terrain.canonical_water_at(p);
        return Support {
            radius: ground
                .position_m
                .length()
                .max(drawn)
                .max(water.map_or(sea, |water| sea + water.level_m)),
            normal: ground.normal,
            ready: true,
            wet: water.is_some() || ground.position_m.length() <= sea,
        };
    }
    let survey = world
        .surface
        .interpolate(p, |i| world.bed_m[i] + world.climate[i].grounded_ice_m)
        .unwrap_or_default();
    let regional = terrain.patch_at(p).is_some_and(|key| key.level() >= 8);
    let radius = if regional {
        sea.max(drawn)
    } else {
        (sea + survey.max(0.0)).max(drawn)
    };
    Support {
        radius,
        normal: p,
        ready: false,
        wet: survey <= 0.0,
    }
}

fn horizon(direction: DVec3, heading: f64) -> DVec3 {
    let (east, north) = tangent(direction);
    let (sin, cos) = heading.sin_cos();
    north * cos + east * sin
}

fn carry_heading(from: DVec3, to: DVec3, heading: f64) -> f64 {
    let carried = DQuat::from_rotation_arc(from, to) * horizon(from, heading);
    let (east, north) = tangent(to);
    carried.dot(east).atan2(carried.dot(north))
}

impl CameraRig {
    fn update_basis(&mut self) {
        let horizontal = horizon(self.direction, self.heading);
        let (sin, cos) = self.tilt.sin_cos();
        self.forward = horizontal * sin - self.direction * cos;
        self.up = horizontal * cos + self.direction * sin;
    }

    fn apply_pose(&mut self, terrain: &TerrainView, pose: Pose) {
        self.descending_radially = false;
        self.obstruction = None;
        self.direction = pose.direction;
        self.heading = pose.heading;
        self.tilt = pose.tilt;
        self.altitude_m = pose.clearance;
        let surface = pose.mode == Mode::Ground;
        let ground = surface
            .then(|| terrain.canonical_ground_at(pose.direction, GROUND_READY_LEVEL))
            .flatten();
        self.ground_ready = ground.is_some();
        self.on_foot = self.ground_ready;
        self.waiting_for_ground = surface && ground.is_none();
        let radius = if let Some(ground) = ground {
            ground.position_m.length() + pose.clearance
        } else if surface {
            support(terrain, pose.direction, PLANET_RADIUS_M).radius + 220.0
        } else {
            air_eye_radius(terrain, pose.direction, pose.clearance)
        };
        self.eye_m = pose.direction * radius;
        self.update_basis();
    }

    fn pilot(
        &mut self,
        terrain: &TerrainView,
        vegetation: &crate::vegetation::Vegetation,
        input: PilotInput,
        dt: f64,
    ) {
        let before = self.eye_m;
        let radial = self.direction;
        let radius = before.length();
        let here = support(terrain, radial, radius);
        let clearance = (radius - here.radius).max(EYE_HEIGHT_M);
        let walk = here.ready && !here.wet && clearance <= EYE_HEIGHT_M + 0.08;
        self.update_basis();
        let horizontal = horizon(radial, self.heading);
        let flight = transition(clearance, 2.0, 12.0);
        let forward = horizontal.lerp(self.forward, flight);
        let right = horizontal.cross(radial);
        let motion = forward * input.forward + right * input.right + radial * input.rise;
        let speed = travel_speed(clearance) * self.travel_scale * input.throttle;
        let step = motion / motion.length().max(1.0) * (speed * dt);
        let vertical = step.dot(radial);
        let tangent_step = step - radial * vertical;
        self.descending_radially = vertical < 0.0 && tangent_step.length() <= -vertical * 1e-8;
        let angle = (tangent_step.length() / radius).min(0.20);
        let mut next = radial * angle.cos() + tangent_step.normalize_or_zero() * angle.sin();
        let mut next_radius = (radius + vertical).min(PLANET_RADIUS_M + MAX_ALTITUDE_M);
        let mut below = if next == radial {
            here
        } else {
            support(terrain, next, next_radius)
        };
        let mut obstruction = None;
        if walk && vertical <= 0.0 && next != radial {
            obstruction = below.step_obstacle(next, self.ground_anchor, || {
                vegetation.blocks_step(radial, next)
            });
            if obstruction.is_some() {
                next = radial;
                below = here;
            }
        }
        // Keep pilots skimming the surface from stepping through a wall on a
        // coarse patch. More distant collision resolves as the cut refines.
        if walk && vertical <= 0.0 {
            next_radius = below.floor();
        } else {
            if vertical < 0.0 && next_radius < below.floor() {
                obstruction = below.landing_obstacle();
            }
            next_radius = next_radius.max(below.floor());
        }
        self.record_obstacle(obstruction, dt);
        self.heading = carry_heading(radial, next, self.heading);
        self.direction = next;
        self.eye_m = next * next_radius;
        self.altitude_m = (next_radius - below.radius).max(EYE_HEIGHT_M);
        self.ground_ready = below.ready && self.near_surface();
        self.on_foot = self.ground_ready && !below.wet && self.altitude_m <= EYE_HEIGHT_M + 0.08;
        self.waiting_for_ground =
            !below.ready && !below.wet && self.altitude_m <= APPROACH_M + 0.01;
        self.motion_m_s = if dt > 0.0 {
            before.distance(self.eye_m) / dt
        } else {
            0.0
        };
        self.update_basis();
    }
}

/// Drive live input and diagnostic routes through one camera and render origin.
pub fn update(
    atlas: Res<Atlas>,
    terrain: Res<TerrainView>,
    mut rig: ResMut<CameraRig>,
    mut origin: ResMut<Origin>,
    mut input: NavigationInput,
    lab: Option<Res<crate::lab::Lab>>,
    mut camera: Single<(&mut Transform, &mut Projection), With<PlayerCamera>>,
) {
    let (window, cursor) = &mut *input.window;
    rig.viewport = if let Some(lab) = &lab {
        Vec2::new(
            lab.fixture.viewport[0] as f32,
            lab.fixture.viewport[1] as f32,
        )
    } else {
        Vec2::new(
            window.physical_width().max(1) as f32,
            window.physical_height().max(1) as f32,
        )
    };
    if let Some(world) = terrain.world()
        && rig.focus_world != Some(world.world_id)
    {
        let first = rig.focus_world.is_none();
        rig.focus_world = Some(world.world_id);
        rig.ground_anchor = Some(world.marker.direction);
        if first || rig.near_surface() {
            let pose = Pose::globe(world.marker.direction);
            rig.apply_pose(&terrain, pose);
        }
    }
    let automated = lab.is_some() || rig.held_pose.is_some();
    if automated || !window.focused || input.keys.just_pressed(KeyCode::Escape) {
        rig.look_locked = false;
    } else if input.mouse.just_pressed(MouseButton::Right)
        && !atlas.cancel_keyboard
        && (!atlas.cancel_pointer || rig.look_locked)
    {
        rig.look_locked = !rig.look_locked;
    }
    let grab = if rig.look_locked {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    if cursor.grab_mode != grab || cursor.visible == rig.look_locked {
        cursor.grab_mode = grab;
        cursor.visible = !rig.look_locked;
    }

    let dt = input.time.delta_secs_f64().min(0.05);
    if let Some(pilot) = lab.as_ref().and_then(|lab| lab.pilot_input()) {
        // The continuous diagnostic eases its gaze from nadir to the horizon
        // while approaching, then looks back toward the globe on departure.
        let aim = 1.43 * (1.0 - transition(rig.altitude_m, 1_200.0, 85_000.0));
        rig.tilt += (aim - rig.tilt).clamp(-dt * 1.8, dt * 1.8);
        rig.pilot(&terrain, &input.vegetation, pilot, dt);
    } else if let Some(pose) = lab
        .as_ref()
        .map(|lab| lab.pose)
        .or(rig.held_pose)
        .or(rig.start_pose)
    {
        let before = rig.eye_m;
        rig.apply_pose(&terrain, pose);
        rig.motion_m_s = if dt > 0.0 {
            before.distance(rig.eye_m) / dt
        } else {
            0.0
        };
        if !automated && terrain.world().is_some() && !rig.waiting_for_ground {
            rig.start_pose = None;
        }
    } else {
        if window.focused && rig.look_locked {
            rig.heading = (rig.heading + 0.0035 * f64::from(input.motion.delta.x))
                .rem_euclid(std::f64::consts::TAU);
            rig.tilt = (rig.tilt - 0.0035 * f64::from(input.motion.delta.y))
                .clamp(0.0, std::f64::consts::PI);
        }
        if window.focused && !atlas.cancel_keyboard && (rig.look_locked || !atlas.cancel_pointer) {
            rig.travel_scale = (rig.travel_scale * (0.14 * f64::from(input.scroll.delta.y)).exp())
                .clamp(0.12, 4.0);
        }
        let nav = if window.focused && !atlas.cancel_keyboard {
            let v = |plus, minus| {
                f64::from(u8::from(input.keys.pressed(plus)))
                    - f64::from(u8::from(input.keys.pressed(minus)))
            };
            let boost = input
                .keys
                .any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
            let precision = input
                .keys
                .any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            PilotInput {
                forward: v(KeyCode::KeyW, KeyCode::KeyS),
                right: v(KeyCode::KeyD, KeyCode::KeyA),
                rise: v(KeyCode::KeyE, KeyCode::KeyQ),
                throttle: if precision {
                    0.22
                } else if boost {
                    2.5
                } else {
                    1.0
                },
            }
        } else {
            PilotInput::default()
        };
        if window.focused && !atlas.cancel_keyboard && input.keys.just_pressed(KeyCode::Home) {
            rig.tilt = 0.0;
        }
        rig.pilot(&terrain, &input.vegetation, nav, dt);
    }

    let interval = if rig.altitude_m < 180.0 {
        128.0
    } else {
        4096.0
    };
    if rig.force_rebase {
        origin.0 = (rig.eye_m / interval).round() * interval + DVec3::new(32.0, -64.0, 48.0);
        rig.force_rebase = false;
    } else if (rig.eye_m - origin.0).length() > interval {
        origin.0 = (rig.eye_m / interval).round() * interval;
    }
    let (transform, projection) = &mut *camera;
    **transform = Transform::from_translation((rig.eye_m - origin.0).as_vec3())
        .looking_to(rig.forward.as_vec3(), rig.up.as_vec3());
    if let Projection::Perspective(perspective) = projection.as_mut() {
        perspective.fov = FIELD_OF_VIEW as f32;
        perspective.near = (rig.altitude_m * 0.001).clamp(0.03, 3000.0) as f32;
        perspective.far = 80_000_000.0;
    }
}

/// Eye radius above the planet centre for Orbit/Flight.
///
/// The survey altitude is measured from the sea datum, so a tall continent does not
/// push the camera into it: physical bed height is added while clearance is under
/// 150 km. Below 500 m the eye blends from that survey radius to the drawn solid
/// surface, but only once the local patch is level 8 or finer. Wherever a drawn
/// solid point exists, the result is at least `MIN_AIR_CLEARANCE_M` above it.
fn air_eye_radius(terrain: &TerrainView, direction: DVec3, clearance: f64) -> f64 {
    let Some(world) = terrain.world() else {
        return PLANET_RADIUS_M + clearance;
    };
    let sea_radius = PLANET_RADIUS_M + world.sea_level_m;
    let physical_weight = ((150_000.0 - clearance) / 30_000.0).clamp(0.0, 1.0);
    let mut eye = sea_radius + clearance;
    if physical_weight > 0.0 {
        let bed = world
            .surface
            .interpolate(direction, |i| world.bed_m[i])
            .unwrap();
        eye += physical_weight * bed.max(0.0);
        // Use the survey altitude in flight. A close zoom approaches the
        // refined surface and stays above the visible triangles.
        if let Some(point) = terrain.ground_at(direction, 0) {
            let solid_radius = point.position_m.length();
            if clearance < 500.0
                && terrain
                    .patch_at(direction)
                    .is_some_and(|key| key.level() >= 8)
            {
                let near = ((500.0 - clearance) / 450.0).clamp(0.0, 1.0);
                eye = eye.lerp(sea_radius.max(solid_radius) + clearance, near);
            }
            eye = eye.max(solid_radius + MIN_AIR_CLEARANCE_M);
        }
    }
    eye
}

/// Local east/north basis at a planet-fixed direction. Falls back to `+Y` east at
/// the poles, where the cross product degenerates.
pub fn tangent(p: DVec3) -> (DVec3, DVec3) {
    let east = DVec3::Z.cross(p).try_normalize().unwrap_or(DVec3::Y);
    (east, p.cross(east).normalize())
}

/// World-space ray through the cursor as `(origin, direction)` in absolute metres.
///
/// Bevy returns the ray in render space, so the current [`Origin`] must be added
/// back to recover the planet-fixed origin used by canonical queries.
pub fn cursor_ray(
    window: &Window,
    camera: &Camera,
    transform: &GlobalTransform,
    origin: DVec3,
) -> Option<(DVec3, DVec3)> {
    let ray = camera
        .viewport_to_world(transform, window.cursor_position()?)
        .ok()?;
    Some((origin + ray.origin.as_dvec3(), (*ray.direction).as_dvec3()))
}

/// Oblique approach to a summit. The offset puts the foreground slopes and
/// skyline in the same frame when starting a flight from the atlas.
pub(crate) fn mountain_approach(summit: DVec3) -> crate::lab::Pose {
    let (east, north) = tangent(summit);
    let direction = (summit - (9_500.0 * north + 3_000.0 * east) / PLANET_RADIUS_M).normalize();
    let (east, north) = tangent(direction);
    crate::lab::Pose {
        direction,
        mode: Mode::Flight,
        clearance: 950.0,
        heading: summit.dot(east).atan2(summit.dot(north)),
        tilt: 1.38,
    }
}

/// Yaw that aligns the marker model's `+Y` with the local radial direction.
pub fn marker_rotation(radial: DVec3) -> Quat {
    DQuat::from_rotation_arc(DVec3::Y, radial).as_quat()
}

/// Shelter position: 4.5 m east and 3.5 m north of the marker, on the sphere.
pub fn shelter_direction(anchor: DVec3) -> DVec3 {
    let (east, north) = tangent(anchor);
    (anchor + (4.5 * east + 3.5 * north) / PLANET_RADIUS_M).normalize()
}

/// Footprint test in the shelter's local frame: a 2.94 × 2.74 m box around it.
fn inside_shelter(direction: DVec3, anchor: DVec3) -> bool {
    let shelter = shelter_direction(anchor);
    let offset = (direction - shelter) * PLANET_RADIUS_M;
    let local = DQuat::from_rotation_arc(DVec3::Y, shelter).conjugate() * offset;
    local.x.abs() < 1.47 && local.z.abs() < 1.37
}

#[cfg(test)]
mod tests {
    use super::*;

    fn navigation_app() -> (App, Entity) {
        let mut app = App::new();
        app.init_resource::<Atlas>()
            .init_resource::<TerrainView>()
            .init_resource::<crate::vegetation::Vegetation>()
            .init_resource::<CameraRig>()
            .init_resource::<Origin>()
            .init_resource::<Time>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<AccumulatedMouseMotion>()
            .add_systems(Update, update);
        let window = app
            .world_mut()
            .spawn((
                Window {
                    focused: true,
                    ..default()
                },
                PrimaryWindow,
                CursorOptions::default(),
            ))
            .id();
        app.world_mut()
            .spawn((PlayerCamera, Transform::default(), Projection::default()));
        (app, window)
    }

    #[test]
    fn detail_level_follows_altitude_and_viewport_footprint() {
        // 1600×1580 is the plan's diagnostic viewport.
        assert_eq!(detail_level(12_000_000.0, 1580.0), 5);
        assert_eq!(detail_level(1_900_000.0, 1580.0), 8);
        assert_eq!(detail_level(290_000.0, 1580.0), 11);
        assert_eq!(detail_level(10_000.0, 1580.0), 15);
        // A shorter viewport has a coarser pixel footprint, so it needs less cut.
        assert_eq!(detail_level(290_000.0, 760.0), 10);
        assert!(detail_level(290_000.0, 760.0) < detail_level(290_000.0, 1580.0));
        // The waterline stays inside the documented [4, 15] band.
        assert_eq!(detail_level(400_000_000.0, 1580.0), 4);
        assert_eq!(detail_level(0.0, 1580.0), 15);
    }

    #[test]
    fn detail_and_travel_follow_clearance_and_motion() {
        let mut rig = CameraRig {
            altitude_m: 10_000.0,
            ..default()
        };
        assert_eq!(rig.terrain_view().budget, AIR_BUDGET);
        rig.motion_m_s = 6_000.0;
        assert_eq!(rig.terrain_view().budget, TRANSIT_BUDGET);
        rig.altitude_m = EYE_HEIGHT_M;
        rig.motion_m_s = 3.5;
        let local = rig.terrain_view();
        assert_eq!(local.budget, GROUND_BUDGET);
        assert_eq!(local.refine_at, Some((rig.direction, GROUND_LEVEL)));
        assert_eq!(rig.settled_speed_m_s(), 3.5);
        rig.waiting_for_ground = true;
        rig.altitude_m = APPROACH_M;
        for direction in [
            DVec3::X,
            DVec3::new(1.0, 1.0, 1.0).normalize(),
            DVec3::new(1.0, 1.0, 0.007).normalize(),
            DVec3::new(0.89462876, 0.11658252, 0.43133271).normalize(),
            rig.direction,
        ] {
            rig.direction = direction;
            rig.eye_m = direction * (PLANET_RADIUS_M + 450.0);
            rig.forward = horizon(direction, 0.3);
            let landing = rig.terrain_view();
            assert_eq!(landing.budget, GROUND_BUDGET);
            assert_eq!(landing.refine_at, Some((direction, GROUND_READY_LEVEL)));
            let cut = terra_landscape::cut::select(&landing, &Default::default(), |_| {
                terra_landscape::cut::Deviation {
                    error_m: 12.0,
                    shore_error_m: 0.0,
                    min_radius_m: PLANET_RADIUS_M,
                    max_radius_m: PLANET_RADIUS_M + 500.0,
                }
            });
            assert!(
                cut.patches
                    .iter()
                    .any(|patch| patch.key.level() >= GROUND_READY_LEVEL
                        && terra_landscape::TileKey::at(direction, patch.key.level()) == patch.key),
                "landing coverage at {direction:?}"
            );
        }
        assert!(travel_speed(35.0) < travel_speed(350.0));
    }

    #[test]
    fn only_a_radial_dive_reserves_the_early_landing_cut() {
        let terrain = TerrainView::default();
        let plants = crate::vegetation::Vegetation::default();
        let down = PilotInput {
            rise: -1.0,
            throttle: 1.0,
            ..default()
        };
        for hz in [30, 60, 120] {
            let mut rig = CameraRig::default();
            let dt = 1.0 / f64::from(hz);
            rig.pilot(&terrain, &plants, down, dt);
            assert_eq!(rig.terrain_view().refine_at, None);
            rig.eye_m = rig.direction * (PLANET_RADIUS_M + 200_000.0);
            rig.pilot(&terrain, &plants, down, dt);
            let approach = rig.terrain_view();
            assert_eq!(
                approach.refine_at,
                Some((rig.direction, GROUND_READY_LEVEL))
            );
            assert_eq!(approach.budget, GROUND_BUDGET);
            assert!(!rig.ground_ready);
            rig.pilot(&terrain, &plants, PilotInput { right: 1.0, ..down }, dt);
            assert_eq!(rig.terrain_view().refine_at, None);
            rig.pilot(&terrain, &plants, PilotInput { rise: 1.0, ..down }, dt);
            assert_eq!(rig.terrain_view().refine_at, None);
            // With no published terrain the approach must stop, regardless of boost.
            rig.eye_m = rig.direction * (PLANET_RADIUS_M + APPROACH_M);
            rig.pilot(
                &terrain,
                &plants,
                PilotInput {
                    throttle: 2.5,
                    ..down
                },
                dt,
            );
            assert!((rig.altitude_m - APPROACH_M).abs() < 1e-6);
            assert!(rig.waiting_for_ground && !rig.on_foot);
        }
    }

    #[test]
    fn the_local_view_is_transported_across_a_pole() {
        let from = DVec3::new(0.03, 0.0, 1.0).normalize();
        let to = DVec3::new(-0.03, 0.0, 1.0).normalize();
        let carried = horizon(to, carry_heading(from, to, 0.0));
        assert!(carried.dot(DQuat::from_rotation_arc(from, to) * horizon(from, 0.0)) > 0.999_999);
    }

    #[test]
    fn landing_guidance_tracks_contact_and_clears_on_release() {
        let mut rig = CameraRig::default();
        rig.eye_m = rig.direction * (PLANET_RADIUS_M + APPROACH_M);
        let terrain = TerrainView::default();
        let plants = crate::vegetation::Vegetation::default();
        for _ in 0..6 {
            rig.pilot(
                &terrain,
                &plants,
                PilotInput {
                    rise: -1.0,
                    throttle: 1.0,
                    ..default()
                },
                0.05,
            );
        }
        assert!(rig.waiting_for_ground);
        assert_eq!(rig.landing_hint(false), None);
        for _ in 0..2 {
            rig.pilot(
                &terrain,
                &plants,
                PilotInput {
                    rise: -1.0,
                    throttle: 1.0,
                    ..default()
                },
                0.05,
            );
        }
        assert!(rig.landing_hint(false).unwrap().contains("Refining"));
        assert!(rig.landing_hint(true).unwrap().contains("Space"));
        rig.pilot(&terrain, &plants, PilotInput::default(), 0.05);
        assert!(rig.waiting_for_ground);
        assert_eq!(rig.landing_hint(true), None);
    }

    #[test]
    fn walking_guidance_uses_the_rejected_step() {
        let anchor = DVec3::X;
        let next = shelter_direction(anchor);
        let clear = Support {
            normal: next,
            wet: false,
            ready: true,
            radius: PLANET_RADIUS_M,
        };
        let mut rig = CameraRig::default();
        for (support, shelter, tree, reason, hint) in [
            (
                Support {
                    ready: false,
                    wet: true,
                    ..clear
                },
                None,
                false,
                Obstacle::Refining,
                "Refining",
            ),
            (
                Support { wet: true, ..clear },
                None,
                false,
                Obstacle::Water,
                "Water",
            ),
            (
                Support {
                    normal: -next,
                    ..clear
                },
                None,
                true,
                Obstacle::Slope,
                "slope",
            ),
            (clear, Some(anchor), true, Obstacle::Shelter, "Shelter"),
            (clear, None, true, Obstacle::Trunk, "trunk"),
        ] {
            let contact = support.step_obstacle(next, shelter, || tree);
            assert_eq!(contact, Some(reason));
            rig.record_obstacle(contact, 0.1);
            assert_eq!(rig.landing_hint(false), None);
            rig.record_obstacle(contact, 0.3);
            assert!(rig.landing_hint(false).unwrap().contains(hint));
        }
        rig.record_obstacle(clear.step_obstacle(next, None, || false), 0.05);
        assert_eq!(rig.landing_hint(false), None);
    }

    #[test]
    fn keyboard_focus_blocks_flight_scroll_and_capture() {
        let (mut app, _) = navigation_app();
        app.world_mut().resource_mut::<Atlas>().cancel_keyboard = true;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.world_mut()
            .resource_mut::<AccumulatedMouseScroll>()
            .delta
            .y = 2.0;
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(20));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyQ);
        let before = app.world().resource::<CameraRig>().eye_m;
        app.update();
        let rig = app.world().resource::<CameraRig>();
        assert!(!rig.look_locked);
        assert_eq!(rig.travel_scale, 1.0);
        assert!(rig.eye_m.distance(before) < 1e-7);
    }

    #[test]
    fn pointer_lock_is_independent_of_altitude_and_escape_keeps_the_pose() {
        let (mut app, window) = navigation_app();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.update();
        assert_eq!(
            app.world().get::<CursorOptions>(window).unwrap().grab_mode,
            CursorGrabMode::Locked
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .resource_mut::<AccumulatedMouseMotion>()
            .delta = Vec2::new(20.0, -10.0);
        app.update();
        let rig = app.world().resource::<CameraRig>();
        assert!(rig.tilt > 0.0);
        let eye = rig.eye_m;
        let forward = rig.forward;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let rig = app.world().resource::<CameraRig>();
        assert!(!rig.look_locked);
        assert!(rig.eye_m.distance(eye) < 1e-7);
        assert!(rig.forward.distance(forward) < 1e-12);
        assert!(app.world().get::<CursorOptions>(window).unwrap().visible);
    }
}
