use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use glam::{DQuat, DVec3};
use terra_core::PLANET_RADIUS_M;
use terra_landscape::cut::View;

use crate::{Atlas, terrain_render::TerrainView};

#[derive(Component)]
pub struct PlayerCamera;

const FIELD_OF_VIEW: f64 = 54.0 * std::f64::consts::PI / 180.0;
const GROUND_LEVEL: u8 = 17;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Orbit,
    Flight,
    Ground,
}

#[derive(Resource, Default)]
pub struct Origin(pub DVec3);

#[derive(Resource)]
pub struct CameraRig {
    pub direction: DVec3,
    pub altitude_m: f64,
    pub heading: f64,
    pub tilt: f64,
    pub mode: Mode,
    pub eye_m: DVec3,
    pub forward: DVec3,
    pub up: DVec3,
    pub force_rebase: bool,
    pub ground_ready: bool,
    pub ground_anchor: Option<DVec3>,
    focus_world: Option<uuid::Uuid>,
    last_mode: Mode,
    viewport: Vec2,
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
            viewport: Vec2::new(1080.0, 760.0),
            loose_ground_m: 0.0,
        }
    }
}

impl CameraRig {
    pub fn terrain_view(&self) -> View {
        let aspect = f64::from(self.viewport.x / self.viewport.y.max(1.0)).max(1.0);
        let refine_at = if self.mode == Mode::Ground {
            Some((self.direction, GROUND_LEVEL))
        } else {
            None
        };
        View {
            eye_m: self.eye_m,
            forward: self.forward,
            focal_pixels: f64::from(self.viewport.y) / (2.0 * (FIELD_OF_VIEW / 2.0).tan()),
            half_angle: ((FIELD_OF_VIEW / 2.0).tan() * aspect.hypot(1.0)).atan(),
            target_error_pixels: 1.8,
            maximum_level: if self.mode == Mode::Ground {
                GROUND_LEVEL
            } else {
                12
            },
            budget: match self.mode {
                Mode::Orbit => 100,
                Mode::Flight => 190,
                Mode::Ground => 360,
            },
            minimum_level: 1,
            refine_at,
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct NavigationInput<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    motion: Res<'w, AccumulatedMouseMotion>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    time: Res<'w, Time>,
    window: Single<'w, 's, (&'static Window, &'static mut CursorOptions), With<PrimaryWindow>>,
}

pub fn update(
    atlas: Res<Atlas>,
    terrain: Res<TerrainView>,
    mut rig: ResMut<CameraRig>,
    mut origin: ResMut<Origin>,
    mut input: NavigationInput,
    mut camera: Single<(&mut Transform, &mut Projection), With<PlayerCamera>>,
) {
    let (window, cursor) = &mut *input.window;
    if window.focused && rig.mode == Mode::Flight && input.keys.just_pressed(KeyCode::Escape) {
        rig.mode = Mode::Orbit;
    }
    let aircraft = rig.mode == Mode::Flight;
    let mouse_look = aircraft && window.focused;
    let grab_mode = if mouse_look {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    if cursor.grab_mode != grab_mode || cursor.visible == mouse_look {
        cursor.grab_mode = grab_mode;
        cursor.visible = !mouse_look;
    }
    rig.viewport = Vec2::new(
        window.physical_width() as f32,
        window.physical_height() as f32,
    );
    let mut ground = None;
    if let Some(active) = terrain.world() {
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
                    rig.direction =
                        (active.marker.direction - east * (6.0 / PLANET_RADIUS_M)).normalize();
                    rig.altitude_m = 1.68;
                    rig.heading = std::f64::consts::FRAC_PI_2;
                    rig.tilt = 1.49;
                }
            }
            rig.last_mode = rig.mode;
        }
        if rig.mode == Mode::Ground {
            ground = terrain.ground_at(rig.direction, GROUND_LEVEL - 1);
            let (cell, _) = active.surface.locate(rig.direction).unwrap();
            rig.loose_ground_m = active.bed_m[cell] + active.sea_level_m;
        } else if rig.altitude_m < 150_000.0 {
            let (cell, _) = active.surface.locate(rig.direction).unwrap();
            rig.loose_ground_m = active.sea_level_m + active.bed_m[cell].max(0.0);
            // Aircraft clearance follows the committed physical survey field. Mesh arrival
            // cannot move the eye while the navigation target is stationary.
        }
    }

    let (east, north) = tangent(rig.direction);
    if window.focused && (aircraft || !atlas.cancel_pointer) {
        if aircraft || input.mouse.pressed(MouseButton::Right) {
            let horizontal_sensitivity = if aircraft { 0.004 } else { -0.004 };
            rig.heading += horizontal_sensitivity * f64::from(input.motion.delta.x);
            rig.tilt = (rig.tilt + 0.004 * f64::from(input.motion.delta.y)).clamp(0.0, 1.70);
        } else if input.mouse.pressed(MouseButton::Left) && rig.mode != Mode::Ground {
            let motion = input.motion.delta;
            let metres_per_pixel = (rig.altitude_m * 0.002).max(20.0);
            let displacement =
                (-east * f64::from(motion.x) + north * f64::from(motion.y)) * metres_per_pixel;
            rig.direction = (rig.direction + displacement / PLANET_RADIUS_M).normalize();
        }
        if rig.mode != Mode::Ground && input.scroll.delta.y != 0.0 {
            let wheel = f64::from(input.scroll.delta.y);
            rig.altitude_m = (rig.altitude_m * (-wheel * 0.028).exp()).clamp(12.0, 35_000_000.0);
        }
    }
    if !atlas.cancel_keyboard {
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
                let candidate = terrain.ground_at(next, GROUND_LEVEL - 1);
                let blocked = rig
                    .ground_anchor
                    .is_some_and(|anchor| inside_shelter(next, anchor));
                if !blocked && candidate.is_some_and(|point| point.normal.dot(next) >= 0.50) {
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
    rig.ground_ready = rig.mode == Mode::Ground && ground.is_some();
    let level = ground.map_or(rig.loose_ground_m, |point| {
        point.position_m.length() - PLANET_RADIUS_M
    });
    let clearance = if rig.mode == Mode::Ground && ground.is_none() {
        220.0
    } else {
        rig.altitude_m
    };
    rig.eye_m = rig.direction * (PLANET_RADIUS_M + level + clearance);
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

pub fn tangent(p: DVec3) -> (DVec3, DVec3) {
    let east = DVec3::Z.cross(p).try_normalize().unwrap_or(DVec3::Y);
    (east, p.cross(east).normalize())
}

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

pub fn rotate_front(rig: &mut CameraRig, direction: DVec3) {
    rig.direction = direction;
    rig.heading = 0.0;
    rig.tilt = if rig.mode == Mode::Flight { 1.17 } else { 0.0 };
}

pub fn marker_rotation(radial: DVec3) -> Quat {
    DQuat::from_rotation_arc(DVec3::Y, radial).as_quat()
}

pub fn shelter_direction(anchor: DVec3) -> DVec3 {
    let (east, north) = tangent(anchor);
    (anchor + (4.5 * east + 3.5 * north) / PLANET_RADIUS_M).normalize()
}

fn inside_shelter(direction: DVec3, anchor: DVec3) -> bool {
    let shelter = shelter_direction(anchor);
    let offset = (direction - shelter) * PLANET_RADIUS_M;
    let local = DQuat::from_rotation_arc(DVec3::Y, shelter).conjugate() * offset;
    local.x.abs() < 1.47 && local.z.abs() < 1.37
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aircraft_looks_without_a_button_and_releases_cursor_on_escape() {
        let mut app = App::new();
        app.init_resource::<Atlas>()
            .init_resource::<TerrainView>()
            .init_resource::<CameraRig>()
            .init_resource::<Origin>()
            .init_resource::<Time>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<AccumulatedMouseScroll>()
            .insert_resource(AccumulatedMouseMotion {
                delta: Vec2::new(20.0, 10.0),
            })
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
        app.world_mut().resource_mut::<Atlas>().cancel_pointer = true;
        app.world_mut().resource_mut::<CameraRig>().mode = Mode::Flight;

        app.update();
        let rig = app.world().resource::<CameraRig>();
        assert_eq!((rig.heading, rig.tilt), (0.08, 0.04));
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
