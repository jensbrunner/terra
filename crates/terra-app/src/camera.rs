//! Spherical camera rig, input handling and the moving render origin.
//!
//! The rig is stored in absolute planet-fixed coordinates: `direction` is a unit
//! `DVec3`, `eye_m` a geocentric position in metres, and `forward`/`up` the view
//! basis. Nothing here is camera-relative. The only camera-relative value is the
//! `Transform` written at the end of [`update`].
//!
//! # Origin and camera-relative coordinates
//!
//! f32 render positions lose precision far from the planet centre, so every drawn
//! object sits at `absolute_m - Origin`. [`Origin`] is rounded to a multiple of
//! 4,096 m in the air and 128 m on the ground, which keeps render coordinates
//! within about one interval of the camera and leaves sub-millimetre f32
//! resolution at both scales. Rebasing only moves [`Origin`]; no mesh is rebuilt.
//! This module sets the camera transform from `eye_m - Origin`, and
//! `terrain_render::move_origin` retranslates every `PlanetPosition` in the same
//! frame.
//!
//! # Order inside [`update`]
//!
//! mode/pose resolution → mouse look → keyboard move → view basis → clearance →
//! origin rebase → camera `Transform`. The origin must be recomputed after the eye
//! is known and before anything reads it, which is why `update_terrain` runs later
//! in the app's chained systems.
//!
//! # Ground gating
//!
//! Ground mode is only usable where the drawn cut has a tile at `GROUND_LEVEL-1`.
//! Until then [`CameraRig::ground_ready`] is false, local props stay hidden, and
//! the eye hangs 220 m over the physical bed instead of the resolved surface.
//! Movement additionally rejects water, the shelter footprint, a visible blocking
//! trunk, and ground whose normal disagrees with the step direction.
//!
//! See `docs/05-rendering-app.md` §3 and `docs/02-architecture.md`.

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use glam::{DQuat, DVec3};
use terra_core::PLANET_RADIUS_M;
use terra_landscape::cut::{SEGMENTS, View};

use crate::{Atlas, terrain_render::TerrainView};

/// Marker for the single first-person/strategy camera entity.
#[derive(Component)]
pub struct PlayerCamera;

const FIELD_OF_VIEW: f64 = 54.0 * std::f64::consts::PI / 180.0;
/// Deepest tile level ground mode requires before it will stand on the surface.
const GROUND_LEVEL: u8 = 17;
/// Minimum eye clearance above drawn geometry while zooming through the air.
const MIN_AIR_CLEARANCE_M: f64 = 12.0;
/// Resident-patch budget for Orbit. The settled 290 km cut needs ~1,530
/// patches and the 12,000 km coast ~1,810, so 2,000 covers both; a larger
/// orbit cap only produced a 3,000-patch transition batch that outlived its
/// deadline during an orbit move.
const ORBIT_BUDGET: usize = 2_000;
/// Intermediate orbit altitudes see a wider visible area than the settled 290 km
/// focus; 2,000 patches leaves the moving coast budget-limited.
/// 500 km–5,000 km orbit budget. Raised from 3,500 so a level-11 coastline
/// fits with `budget_limited == 0`: the measured forced-coast cut needs
/// ~8,200 patches, and level 8 still leaves 40-80 km blocky shore patches.
const MID_ORBIT_BUDGET: usize = 10_000;
const MID_ORBIT_MIN_ALTITUDE_M: f64 = 500_000.0;
/// Resident-patch budget for Flight. The settled 10 km cut measures 2,793
/// patches; 3,000 clears the 4 px target with no budget-limited patches.
const FLIGHT_BUDGET: usize = 3_000;
/// Above this viewport height the Orbit cut is treated as a high-DPI still.
/// The 2x 12,000 km cut needs ~4x the 1x coast patches to stay at 4 px.
const HIGH_DPI_VIEWPORT_Y: f32 = 2_000.0;
const HIGH_DPI_ORBIT_BUDGET: usize = 4_000;
/// Resident-patch budget for Ground, which also drives `GROUND_LEVEL` focus.
const GROUND_BUDGET: usize = 360;
/// Radial error target in pixels for air cuts. The plan allows up to 4 px; 1.8 px
/// forced ~4x the patches and never settled inside the budget.
const AIR_TARGET_ERROR_PIXELS: f64 = 4.0;
/// Radial error target for Ground, unchanged from the pre-P0 cut.
const GROUND_TARGET_ERROR_PIXELS: f64 = 1.8;
/// Target drawn vertex spacing in pixels: `2.5 px` per interval at nadir.
const TARGET_VERTEX_PIXELS: f64 = 2.5;
/// Below this altitude the cut also refines to screen-space vertex density. The
/// 12,000 km survey keeps the coarse atlas cut because vertex colour aliases
/// there; close air views need geometry at roughly pixel scale.
const VERTEX_TARGET_MAX_ALTITUDE_M: f64 = 2_000_000.0;
/// Split while a drawn vertex spans more than this many pixels. Orbit fits
/// ~1,500 patches at level 10 (290 km) inside the 3,000 budget; the flight view
/// covers a much wider relief field, so it needs a coarser target to settle.
const ORBIT_VERTEX_PIXELS: f64 = 5.5;
const FLIGHT_VERTEX_PIXELS: f64 = 9.0;

/// Navigation archetype. Each mode fixes starting altitude/tilt on entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Survey orbit from 12,000 km; the entry state of the app.
    #[default]
    Orbit,
    /// Aircraft at 10 km, mouse-look, `Esc` returns to Orbit.
    Flight,
    /// Walking at 1.68 m eye height.
    Ground,
}

/// Geocentric offset subtracted from every drawn position.
///
/// See the module docs for the interval and precision contract. Read it as
/// "absolute metres minus this equals the f32 transform used for rendering".
#[derive(Resource, Default)]
pub struct Origin(pub DVec3);

/// Authoritative camera pose plus the last control/mode bookkeeping.
#[derive(Resource)]
pub struct CameraRig {
    /// Unit planet-fixed direction from the centre towards the camera.
    pub direction: DVec3,
    /// Height above the datum used for air navigation and LOD focus.
    pub altitude_m: f64,
    /// Screen yaw around the local horizon, radians.
    pub heading: f64,
    /// Downward pitch from the horizon, radians, clamped to `[0, 1.70]`.
    pub tilt: f64,
    pub mode: Mode,
    /// Absolute geocentric eye position; never camera-relative.
    pub eye_m: DVec3,
    /// Unit view basis derived from `direction`, `heading` and `tilt`.
    pub forward: DVec3,
    pub up: DVec3,
    /// Set by capture, lab and the UI rebase control to move [`Origin`] on the next
    /// update even when the camera has not drifted past the interval.
    pub force_rebase: bool,
    /// True only when Ground mode resolved a surface point at the required level;
    /// gates walking, local props and the 1.68 m eye height.
    pub ground_ready: bool,
    /// Radial anchor of the current world's marker, used for the shelter footprint
    /// and for restarting Ground mode in a sensible place.
    pub ground_anchor: Option<DVec3>,
    focus_world: Option<uuid::Uuid>,
    last_mode: Mode,
    start_pose: Option<crate::lab::Pose>,
    pub(crate) viewport: Vec2,
    loose_ground_m: f64,
}

impl Default for CameraRig {
    fn default() -> Self {
        let direction = DVec3::new(1.0, 0.22, 0.62).normalize();
        Self {
            direction,
            altitude_m: 12_000_000.0,
            heading: 0.0,
            tilt: 0.0,
            mode: Mode::Orbit,
            eye_m: direction * (PLANET_RADIUS_M + 12_000_000.0),
            forward: -direction,
            up: DVec3::Z,
            force_rebase: false,
            ground_ready: false,
            ground_anchor: None,
            focus_world: None,
            last_mode: Mode::Orbit,
            start_pose: None,
            viewport: Vec2::new(1080.0, 760.0),
            loose_ground_m: 0.0,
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

    /// Orbit pan: translate `direction` in screen axes and carry the screen-up
    /// vector through the rotation, so a drag across a pole does not flip.
    fn drag_orbit(&mut self, motion: Vec2) {
        let (east, north) = tangent(self.direction);
        let (sin, cos) = self.heading.sin_cos();
        let right = east * cos - north * sin;
        let up = north * cos + east * sin;
        let metres_per_pixel = (self.altitude_m * 0.002).max(20.0);
        let displacement = -right * f64::from(motion.x) + up * f64::from(motion.y);
        let next =
            (self.direction + displacement * (metres_per_pixel / PLANET_RADIUS_M)).normalize();

        // Carry the screen orientation along the orbit, including across the poles.
        let up = DQuat::from_rotation_arc(self.direction, next) * up;
        let (east, north) = tangent(next);
        self.heading = up.dot(east).atan2(up.dot(north));
        self.direction = next;
    }

    pub(crate) fn show_mountains(&mut self, summit: DVec3) {
        self.start_pose = Some(mountain_approach(summit));
    }

    /// Studio light used when the orbit is wide: a fixed offset from the current
    /// view direction, not a physical sun.
    pub fn orbital_inspection_light(&self) -> DVec3 {
        let right = self.forward.cross(self.up);
        (self.direction + 0.59 * self.up - 0.47 * right).normalize()
    }

    /// Blend weight from survey daylight (0) to inspection light (1).
    ///
    /// Only Orbit mode blends, and only between 40 km and 200 km altitude with a
    /// smoothstep shoulder; below 40 km the survey sun is held at the approach site.
    pub fn orbital_inspection_weight(&self) -> f64 {
        if self.mode != Mode::Orbit {
            return 0.0;
        }
        let t = ((self.altitude_m - 40_000.0) / 160_000.0).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Build the LOD request from the current pose.
    ///
    /// `maximum_level` follows the camera's pixel footprint: [`detail_level`]
    /// solves for a level whose vertex spacing is about `2.5` pixels at nadir,
    /// clamped to `[4, 15]`. Below 500 m the focus level additionally rises
    /// toward 17 and `refine_at` pins the patch under the camera to it; Ground
    /// always asks for 17. Orbit uses a 2,000-patch budget and Flight 3,000, both
    /// with a 4 px radial target, so the budget, not the error target, stops a
    /// settled cut. Below 2,000 km the request also sets [`View::target_vertex_pixels`],
    /// which keeps close air cuts at screen-space vertex density even where
    /// radial relief is already under target; the 12,000 km survey leaves it off
    /// and stays on the atlas. The focal length comes from the viewport height,
    /// so `viewport` must reflect the current window before this is called (it is
    /// refreshed at the top of [`update`]).
    pub fn terrain_view(&self) -> View {
        let aspect = f64::from(self.viewport.x / self.viewport.y.max(1.0)).max(1.0);
        let focus_level = if self.mode == Mode::Ground {
            Some(GROUND_LEVEL)
        } else if self.altitude_m < 500.0 {
            let steps = (self.altitude_m / MIN_AIR_CLEARANCE_M).log2().floor();
            Some(GROUND_LEVEL - steps.clamp(0.0, 5.0) as u8)
        } else {
            None
        };
        let maximum_level = if self.mode == Mode::Ground {
            GROUND_LEVEL
        } else {
            // The 8 floor lets the P2 shore term reach its ~level-7 stop at
            // 12,000 km; it does not split non-coastal patches, whose radial
            // error is already below target.
            let detail = detail_level(self.altitude_m, f64::from(self.viewport.y)).max(8);
            let intermediate = if (500_000.0..5_000_000.0).contains(&self.altitude_m) {
                11
            } else {
                0
            };
            detail.max(intermediate).max(focus_level.unwrap_or(0))
        };
        View {
            eye_m: self.eye_m,
            forward: self.forward,
            focal_pixels: f64::from(self.viewport.y) / (2.0 * (FIELD_OF_VIEW / 2.0).tan()),
            half_angle: ((FIELD_OF_VIEW / 2.0).tan() * aspect.hypot(1.0)).atan(),
            target_error_pixels: match self.mode {
                Mode::Ground => GROUND_TARGET_ERROR_PIXELS,
                Mode::Orbit | Mode::Flight => AIR_TARGET_ERROR_PIXELS,
            },
            maximum_level,
            budget: match self.mode {
                Mode::Ground => GROUND_BUDGET,
                Mode::Orbit if self.viewport.y >= HIGH_DPI_VIEWPORT_Y => HIGH_DPI_ORBIT_BUDGET,
                Mode::Orbit if self.altitude_m > MID_ORBIT_MIN_ALTITUDE_M => MID_ORBIT_BUDGET,
                Mode::Orbit => ORBIT_BUDGET,
                Mode::Flight => FLIGHT_BUDGET,
            },
            minimum_level: 1,
            refine_at: focus_level.map(|level| (self.direction, level)),
            target_vertex_pixels: match self.mode {
                Mode::Orbit
                    if (500.0..=VERTEX_TARGET_MAX_ALTITUDE_M).contains(&self.altitude_m) =>
                {
                    Some(ORBIT_VERTEX_PIXELS)
                }
                Mode::Flight
                    if (500.0..=VERTEX_TARGET_MAX_ALTITUDE_M).contains(&self.altitude_m) =>
                {
                    Some(FLIGHT_VERTEX_PIXELS)
                }
                Mode::Orbit | Mode::Flight | Mode::Ground => None,
            },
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

/// Resolve input into the rig, rebase [`Origin`] and write the camera transform.
///
/// Reads the drawn world only for mode entry, ground gating and clearance — never
/// for a canonical height it then treats as authoritative. A lab run overrides mode
/// and pose every frame, so interactive input is skipped entirely.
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
    if let Some(lab) = &lab {
        rig.mode = lab.pose.mode;
    }
    if lab.is_none()
        && window.focused
        && rig.mode == Mode::Flight
        && input.keys.just_pressed(KeyCode::Escape)
    {
        rig.mode = Mode::Orbit;
    }
    let aircraft = rig.mode == Mode::Flight;
    let mouse_look = lab.is_none() && aircraft && window.focused;
    let grab_mode = if mouse_look {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    if cursor.grab_mode != grab_mode || cursor.visible == mouse_look {
        cursor.grab_mode = grab_mode;
        cursor.visible = !mouse_look;
    }
    // The LOD request and focal length use this viewport, so refresh it before any
    // mode logic that could change the pose. A lab fixture keeps its requested
    // viewport even when the OS window is clamped to the display, which is what
    // lets the offscreen photo target render a true 2x still.
    rig.viewport = if let Some(lab) = &lab {
        Vec2::new(
            lab.fixture.viewport[0].max(1) as f32,
            lab.fixture.viewport[1].max(1) as f32,
        )
    } else {
        Vec2::new(
            window.physical_width() as f32,
            window.physical_height() as f32,
        )
    };
    let mut ground = None;
    if let Some(active) = terrain.world() {
        // A new drawn world resets anchors but keeps the camera unless the mode
        // itself changes; `last_mode` is what detects an explicit mode switch.
        let new_world = rig.focus_world != Some(active.world_id);
        if new_world {
            rig.focus_world = Some(active.world_id);
            rig.ground_anchor = Some(active.marker.direction);
            rig.loose_ground_m = 0.0;
        }
        if rig.mode != rig.last_mode || new_world {
            match rig.mode {
                Mode::Orbit => {
                    rig.altitude_m = 12_000_000.0;
                    rig.tilt = 0.0;
                    if new_world {
                        rig.direction = active.marker.direction;
                    }
                }
                Mode::Flight => {
                    rig.altitude_m = 10_000.0;
                    rig.tilt = 1.17;
                }
                Mode::Ground => {
                    let (east, _) = tangent(active.marker.direction);
                    rig.direction = atlas
                        .selected
                        .filter(|&p| terrain.canonical_water_at(p).is_none())
                        .unwrap_or_else(|| {
                            (active.marker.direction - east * (6.0 / PLANET_RADIUS_M)).normalize()
                        });
                    rig.altitude_m = 1.68;
                    rig.heading = std::f64::consts::FRAC_PI_2;
                    rig.tilt = 1.49;
                }
            }
            rig.last_mode = rig.mode;
        }
        let pose = lab
            .as_ref()
            .map(|lab| lab.pose)
            .or_else(|| rig.start_pose.take());
        if let Some(pose) = pose {
            rig.direction = pose.direction;
            rig.altitude_m = pose.clearance;
            rig.heading = pose.heading;
            rig.tilt = pose.tilt;
            rig.mode = pose.mode;
            rig.last_mode = pose.mode;
        }
        if rig.mode == Mode::Ground {
            // Gate on the drawn cut but take the height from the canonical surface:
            // the cut decides *whether* we may stand here, the canonical field
            // decides *where* the ground is.
            ground = terrain.canonical_ground_at(rig.direction, GROUND_LEVEL - 1);
            let (cell, _) = active.surface.locate(rig.direction).unwrap();
            rig.loose_ground_m = active.bed_m[cell] + active.sea_level_m;
        }
    }

    if lab.is_none() && window.focused && (aircraft || !atlas.cancel_pointer) {
        if aircraft || input.mouse.pressed(MouseButton::Right) {
            let sensitivity = if aircraft { 0.004 } else { -0.004 };
            rig.heading += sensitivity * f64::from(input.motion.delta.x);
            rig.tilt = (rig.tilt - sensitivity * f64::from(input.motion.delta.y)).clamp(0.0, 1.70);
        } else if rig.mode == Mode::Orbit
            && input.mouse.pressed(MouseButton::Left)
            && input.motion.delta != Vec2::ZERO
        {
            rig.drag_orbit(input.motion.delta);
        }
        if rig.mode != Mode::Ground && input.scroll.delta.y != 0.0 {
            let wheel = f64::from(input.scroll.delta.y);
            rig.altitude_m =
                (rig.altitude_m * (-wheel * 0.005).exp()).clamp(MIN_AIR_CLEARANCE_M, 35_000_000.0);
        }
    }
    if lab.is_none() && !atlas.cancel_keyboard {
        let (east, north) = tangent(rig.direction);
        let (sin, cos) = rig.heading.sin_cos();
        let forward = north * cos + east * sin;
        let right = east * cos - north * sin;
        let amount = |p, n| {
            f64::from(u8::from(input.keys.pressed(p))) - f64::from(u8::from(input.keys.pressed(n)))
        };
        let motion = forward * amount(KeyCode::KeyW, KeyCode::KeyS)
            + right * amount(KeyCode::KeyD, KeyCode::KeyA);
        let speed = if rig.mode == Mode::Ground {
            3.5
        } else {
            (rig.altitude_m * 0.8).max(60.0)
        };
        let next = (rig.direction
            + motion.normalize_or_zero() * (speed * input.time.delta_secs_f64() / PLANET_RADIUS_M))
            .normalize();
        if motion != DVec3::ZERO {
            if rig.mode == Mode::Ground {
                let candidate = terrain.canonical_ground_at(next, GROUND_LEVEL - 1);
                let blocked = rig
                    .ground_anchor
                    .is_some_and(|anchor| inside_shelter(next, anchor));
                if !blocked
                    && terrain.canonical_water_at(next).is_none()
                    && !input.vegetation.blocks_step(rig.direction, next)
                    && candidate.is_some_and(|point| point.normal.dot(next) >= 0.50)
                {
                    ground = candidate;
                    rig.direction = next;
                }
            } else {
                rig.direction = next;
            }
        }
    }

    let (east, north) = tangent(rig.direction);
    let (sin, cos) = rig.heading.sin_cos();
    let horizon = north * cos + east * sin;
    let (horizontal, down) = rig.tilt.sin_cos();
    rig.forward = (horizon * horizontal - rig.direction * down).normalize();
    rig.up = (horizon * down + rig.direction * horizontal).normalize();
    // Ground readiness is decided here, after movement, so a rejected step cannot
    // leave `ground_ready` true while the anchor is stale.
    rig.ground_ready = rig.mode == Mode::Ground && ground.is_some();
    // Without a ground fix, hang well above the physical bed rather than clip into
    // terrain whose refined tiles are still uploading.
    let clearance = if rig.mode == Mode::Ground && ground.is_none() {
        220.0
    } else {
        rig.altitude_m
    };
    let eye_radius = if rig.mode == Mode::Ground {
        ground.map_or(PLANET_RADIUS_M + rig.loose_ground_m, |point| {
            point.position_m.length()
        }) + clearance
    } else {
        air_eye_radius(&terrain, rig.direction, clearance)
    };
    rig.eye_m = rig.direction * eye_radius;
    // Rebase only when the eye has drifted past one interval, or on request. The
    // forced rebase adds a deliberately non-round offset so a bug that forgets to
    // retranslate transformed entities shows up immediately in capture/replay.
    let interval = if rig.mode == Mode::Ground {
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
        perspective.near = if rig.mode == Mode::Ground {
            0.03
        } else {
            (clearance * 0.001).clamp(0.06, 3000.0) as f32
        };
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

/// Aim the rig at `direction` with a level heading; used by scenic-view buttons.
pub fn rotate_front(rig: &mut CameraRig, direction: DVec3) {
    rig.direction = direction;
    rig.heading = 0.0;
    rig.tilt = if rig.mode == Mode::Flight { 1.17 } else { 0.0 };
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
    fn aircraft_view_uses_adaptive_level_and_the_air_budget() {
        let mut rig = CameraRig {
            mode: Mode::Flight,
            altitude_m: 10_000.0,
            viewport: Vec2::new(1600.0, 1580.0),
            ..default()
        };
        let flight = rig.terrain_view();
        assert_eq!(flight.maximum_level, 15);
        assert_eq!(flight.budget, FLIGHT_BUDGET);
        assert_eq!(flight.target_error_pixels, AIR_TARGET_ERROR_PIXELS);
        assert_eq!(flight.target_vertex_pixels, Some(FLIGHT_VERTEX_PIXELS));

        rig.mode = Mode::Orbit;
        rig.altitude_m = 12_000_000.0;
        let orbit = rig.terrain_view();
        assert_eq!(orbit.maximum_level, 8);
        assert_eq!(orbit.budget, MID_ORBIT_BUDGET);
        assert_eq!(orbit.target_vertex_pixels, None);

        rig.viewport = Vec2::new(3200.0, 3160.0);
        rig.altitude_m = 12_000_000.0;
        assert_eq!(rig.terrain_view().budget, HIGH_DPI_ORBIT_BUDGET);

        rig.viewport = Vec2::new(1600.0, 1580.0);
        rig.altitude_m = 290_000.0;
        let local = rig.terrain_view();
        assert_eq!(local.maximum_level, 11);
        assert_eq!(local.target_vertex_pixels, Some(ORBIT_VERTEX_PIXELS));

        rig.mode = Mode::Ground;
        rig.altitude_m = 1.68;
        let ground = rig.terrain_view();
        assert_eq!(ground.maximum_level, GROUND_LEVEL);
        assert_eq!(ground.budget, GROUND_BUDGET);
        assert_eq!(ground.target_error_pixels, GROUND_TARGET_ERROR_PIXELS);
        assert_eq!(ground.refine_at.map(|(_, level)| level), Some(GROUND_LEVEL));
        assert_eq!(ground.target_vertex_pixels, None);
    }

    #[test]
    fn orbit_drag_follows_screen_axes_and_keeps_its_orientation_across_a_pole() {
        let (mut app, _) = navigation_app();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        for (direction, heading, motion) in [
            (DVec3::X, std::f64::consts::FRAC_PI_2, Vec2::new(0.0, 30.0)),
            (DVec3::X, std::f64::consts::FRAC_PI_2, Vec2::new(30.0, 0.0)),
            (
                DVec3::new(0.03, 0.0, 1.0).normalize(),
                0.0,
                Vec2::new(0.0, 30.0),
            ),
        ] {
            app.world_mut()
                .resource_mut::<AccumulatedMouseMotion>()
                .delta = Vec2::ZERO;
            {
                let mut rig = app.world_mut().resource_mut::<CameraRig>();
                rig.direction = direction;
                rig.heading = heading;
            }
            app.update();
            let rig = app.world().resource::<CameraRig>();
            let right = rig.forward.cross(rig.up);
            let up = rig.up;

            app.world_mut()
                .resource_mut::<AccumulatedMouseMotion>()
                .delta = motion;
            app.update();
            let rig = app.world().resource::<CameraRig>();
            if motion.y != 0.0 {
                assert!(rig.direction.dot(up) > 0.0);
                assert!(rig.direction.dot(right).abs() < 1e-12);
            } else {
                assert!(rig.direction.dot(right) < 0.0);
                assert!(rig.direction.dot(up).abs() < 1e-12);
            }
            let rotation = DQuat::from_rotation_arc(direction, rig.direction);
            assert!(rig.up.dot(rotation * up) > 1.0 - 1e-12);
            if direction.z > 0.9 {
                assert!(rig.direction.x < 0.0, "the drag crosses the pole");
            }
        }
    }

    #[test]
    fn aircraft_looks_without_a_button_and_releases_cursor_on_escape() {
        let (mut app, window) = navigation_app();
        app.world_mut().resource_mut::<Atlas>().cancel_pointer = true;
        {
            let mut rig = app.world_mut().resource_mut::<CameraRig>();
            rig.mode = Mode::Flight;
            rig.tilt = 1.17;
        }
        app.update();
        let rig = app.world().resource::<CameraRig>();
        let right = rig.forward.cross(rig.up);
        let up = rig.up;

        app.world_mut()
            .resource_mut::<AccumulatedMouseMotion>()
            .delta = Vec2::new(20.0, -10.0);
        app.update();
        let rig = app.world().resource::<CameraRig>();
        assert!(
            rig.forward.dot(right) > 0.0,
            "mouse right should look right"
        );
        assert!(rig.forward.dot(up) > 0.0, "mouse up should look up");
        let cursor = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(cursor.grab_mode, CursorGrabMode::Locked);
        assert!(!cursor.visible);

        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        assert_eq!(app.world().resource::<CameraRig>().heading, 0.08);
        assert!(app.world().get::<CursorOptions>(window).unwrap().visible);

        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        assert_eq!(app.world().resource::<CameraRig>().mode, Mode::Orbit);
        let cursor = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(cursor.grab_mode, CursorGrabMode::None);
        assert!(cursor.visible);
    }
}
