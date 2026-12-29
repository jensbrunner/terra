//! A camera anywhere from orbit to eye height, in planet-fixed coordinates.

use glam::{DQuat, DVec3, Mat4, Vec3};
use terra_core::PLANET_RADIUS_M;

use crate::cube;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Metres from the planet's centre, north along +Z.
    pub position: DVec3,
    pub forward: DVec3,
    pub up: DVec3,
    pub fov_y: f32,
}

impl Camera {
    /// `heading` clockwise from north and `pitch` above the horizon, in degrees.
    pub fn looking(direction: DVec3, altitude: f64, heading: f64, pitch: f64) -> Self {
        let up = direction.normalize();
        let (east, north) = cube::tangent(up);
        let (s, c) = heading.to_radians().sin_cos();
        let level = north * c + east * s;
        let right = level.cross(up);
        let tilt = DQuat::from_axis_angle(right, pitch.to_radians());
        Self {
            position: up * (PLANET_RADIUS_M + altitude),
            forward: tilt * level,
            up: tilt * up,
            fov_y: 55_f32.to_radians(),
        }
    }

    pub fn altitude(&self) -> f64 {
        self.position.length() - PLANET_RADIUS_M
    }

    /// Camera-relative axes to clip space: infinite reversed depth, near plane 10 cm.
    pub fn clip_from_view(&self, aspect: f32) -> Mat4 {
        let projection =
            glam::camera::rh::proj::directx::perspective_infinite_reverse(self.fov_y, aspect, 0.1);
        projection
            * glam::camera::rh::view::look_to_mat4(
                Vec3::ZERO,
                self.forward.as_vec3(),
                self.up.as_vec3(),
            )
    }
}
