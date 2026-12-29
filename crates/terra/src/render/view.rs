//! What a picture is asked for, and the uniform every pass reads it from.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3};

use crate::camera::Camera;

/// Mirror of `Frame` in `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct FrameData {
    pub(super) clip_from_view: Mat4,
    pub(super) view_from_clip: Mat4,
    pub(super) previous_clip: Mat4,
    pub(super) shadow_clip: [Mat4; 4],
    pub(super) shadow_range: [f32; 4],
    pub(super) shadow_texel: [f32; 4],
    pub(super) up: Vec3,
    pub(super) altitude: f32,
    pub(super) sun: Vec3,
    pub(super) time: f32,
    pub(super) size: [f32; 2],
    pub(super) jitter: [f32; 2],
    pub(super) origin: Vec3,
    pub(super) frame: u32,
    pub(super) exposure: f32,
    pub(super) focal: f32,
    pub(super) delta: f32,
    pub(super) flags: u32,
    pub(super) wind: Vec3,
    pub(super) clearance: f32,
    pub(super) drift: [f32; 4],
    pub(super) show: [f32; 4],
    pub(super) year: [f32; 4],
}

pub struct View {
    pub camera: Camera,
    pub sun: DVec3,
    pub time: f64,
    pub delta: f32,
    /// Seconds the wind has blown, which moves the clouds.
    pub wind: f64,
    /// Height of the eye above the solid ground, metres.
    pub clearance: f64,
    /// Skip exposure adaptation.
    pub snap: bool,
    /// Discard temporal history, after a jump.
    pub cut: bool,
    /// Rendered pixels per output pixel along each axis.
    pub scale: f32,
    pub show: Show,
}

/// Which picture of the planet is drawn, and what lies over it.
#[derive(Clone, Copy, Debug)]
pub struct Show {
    /// Show the globe instead of the ground one can land on.
    pub globe: bool,
    /// Amount of cloud; 1 is an ordinary day.
    pub cloud: f32,
    /// How clearly plates and their edges show, 0..1.
    pub plates: f32,
    /// How far the whole sky has turned about the poles, radians.
    pub swirl: f32,
    /// Northern summer and northern autumn, both -1..1, and the cold of an ice age in degrees.
    /// All zero is the mean of a mild year.
    pub year: [f32; 3],
}

impl Show {
    /// The world one can land on.
    pub const LAND: Self = Self {
        globe: false,
        cloud: 1.0,
        plates: 0.0,
        swirl: 0.0,
        year: [0.0; 3],
    };
    /// Time rushing by. Weather is a blur then, so the sky mostly clears.
    pub const GLOBE: Self = Self {
        globe: true,
        cloud: 0.30,
        plates: 0.0,
        swirl: 0.0,
        year: [0.0; 3],
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn shaders_read_the_frame_as_written() {
        crate::shader_check::layout(
            "light",
            "Frame",
            size_of::<FrameData>(),
            &[
                ("up", offset_of!(FrameData, up)),
                ("origin", offset_of!(FrameData, origin)),
                ("wind", offset_of!(FrameData, wind)),
                ("year", offset_of!(FrameData, year)),
            ],
        );
    }
}
