//! Equiangular cube-sphere mapping shared by the bake, the quadtree and the shaders.
//!
//! Face-local coordinates `(u, v)` run over `[-1, 1]` and are linear in angle, so
//! texels are nearly the same size everywhere on the planet.

use glam::{DVec2, DVec3};
use std::f64::consts::FRAC_PI_4;

/// `[normal, u axis, v axis]` per face, with `u × v = normal`.
pub const FACES: [[DVec3; 3]; 6] = [
    [DVec3::X, DVec3::Y, DVec3::Z],
    [DVec3::NEG_X, DVec3::NEG_Y, DVec3::Z],
    [DVec3::Y, DVec3::NEG_X, DVec3::Z],
    [DVec3::NEG_Y, DVec3::X, DVec3::Z],
    [DVec3::Z, DVec3::Y, DVec3::NEG_X],
    [DVec3::NEG_Z, DVec3::Y, DVec3::X],
];

pub fn direction(face: usize, uv: DVec2) -> DVec3 {
    let [n, u, v] = FACES[face];
    (n + u * (uv.x * FRAC_PI_4).tan() + v * (uv.y * FRAC_PI_4).tan()).normalize()
}

pub fn locate(d: DVec3) -> (usize, DVec2) {
    let a = d.abs();
    let face = if a.x >= a.y && a.x >= a.z {
        usize::from(d.x < 0.0)
    } else if a.y >= a.z {
        2 + usize::from(d.y < 0.0)
    } else {
        4 + usize::from(d.z < 0.0)
    };
    let [n, u, v] = FACES[face];
    let depth = d.dot(n);
    (
        face,
        DVec2::new(
            (d.dot(u) / depth).atan() / FRAC_PI_4,
            (d.dot(v) / depth).atan() / FRAC_PI_4,
        ),
    )
}

/// Local east and north unit tangents.
pub fn tangent(up: DVec3) -> (DVec3, DVec3) {
    let east = DVec3::Z.cross(up).try_normalize().unwrap_or(DVec3::Y);
    (east, up.cross(east))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_round_trips_and_is_right_handed() {
        for (face, axes) in FACES.iter().enumerate() {
            let [n, u, v] = *axes;
            assert!((u.cross(v) - n).length() < 1e-12);
            for (x, y) in [(0.0, 0.0), (0.73, -0.4), (-0.99, 0.98)] {
                let uv = DVec2::new(x, y);
                let (f, back) = locate(direction(face, uv));
                assert_eq!(f, face);
                assert!((back - uv).length() < 1e-12);
            }
        }
    }
}
