//! What a picture is asked for, and the uniform every pass reads it from.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3};

use terra_world::cube;

use crate::{
    camera::Camera,
    clouds,
    shadows::{CASCADES, Fit},
};

/// Mirror of `Frame` in `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct FrameData {
    clip_from_view: Mat4,
    view_from_clip: Mat4,
    previous_clip: Mat4,
    shadow_clip: [Mat4; CASCADES],
    shadow_texel: [[f32; 4]; CASCADES],
    up: Vec3,
    altitude: f32,
    sun: Vec3,
    time: f32,
    size: [f32; 2],
    jitter: [f32; 2],
    origin: Vec3,
    frame: u32,
    exposure: f32,
    focal: f32,
    delta: f32,
    flags: u32,
    wind: Vec3,
    clearance: f32,
    drift: [f32; 4],
    show: [f32; 4],
    year: [f32; 4],
    sky: [f32; 4],
    moved: [f32; 4],
}

/// Where within its pixel each frame samples: Halton (2, 3), long enough to cover every output
/// pixel when upscaling.
fn jitter(frame: u32) -> [f32; 2] {
    [2, 3].map(|base| {
        let (mut i, mut f, mut r) = (frame % 32 + 1, 1.0, 0.0);
        while i > 0 {
            f /= base as f32;
            r += f * (i % base) as f32;
            i /= base;
        }
        r - 0.5
    })
}

impl FrameData {
    /// The same frame under a sky blended from two paintings, `sky`. The wind has `carried` its clouds so
    /// far, and `moved` them since the frame before.
    pub(super) fn under(self, view: &View, sky: [f32; 3], carried: DVec3, moved: DVec3) -> Self {
        Self {
            drift: (view.camera.position - carried)
                .rem_euclid(DVec3::splat(clouds::PERIOD_M))
                .as_vec3()
                .extend(0.0)
                .to_array(),
            sky: [sky[0], sky[1], sky[2], 0.0],
            moved: moved.as_vec3().extend(0.0).to_array(),
            ..self
        }
    }

    /// The uniform of frame number `frame`, `size` pixels large. `previous` is the clip matrix and
    /// camera position of the frame before, `clip` the unjittered matrix of this one.
    pub(super) fn new(
        view: &View,
        frame: u32,
        size: [u32; 2],
        clip: Mat4,
        previous: Option<(Mat4, DVec3)>,
        fit: &Fit,
        shadowed: bool,
    ) -> Self {
        let camera = &view.camera;
        let show = view.show;
        let jitter = jitter(frame);
        let offset = Vec3::new(
            2.0 * jitter[0] / size[0] as f32,
            -2.0 * jitter[1] / size[1] as f32,
            0.0,
        );
        let fresh = previous.is_none() || view.cut;
        let (old_clip, old_position) = previous
            .filter(|_| !view.cut)
            .unwrap_or((clip, camera.position));
        let shift = (camera.position - old_position).as_vec3();
        let up = camera.position.normalize();
        Self {
            clip_from_view: Mat4::from_translation(offset) * clip,
            view_from_clip: clip.inverse(),
            previous_clip: old_clip * Mat4::from_translation(shift),
            shadow_clip: if shadowed {
                fit.clips
            } else {
                // Every point lands far outside the map. Zeros would put them all on one stale texel.
                [Mat4::from_cols(
                    glam::Vec4::ZERO,
                    glam::Vec4::ZERO,
                    glam::Vec4::ZERO,
                    glam::vec4(1e6, 1e6, 2.0, 1.0),
                ); CASCADES]
            },
            shadow_texel: fit.texels().map(|t| [t, 0.0, 0.0, 0.0]),
            up: up.as_vec3(),
            altitude: camera.altitude() as f32,
            sun: view.sun.as_vec3(),
            time: view.time as f32,
            size: size.map(|s| s as f32),
            jitter,
            origin: camera.position.rem_euclid(DVec3::splat(1024.0)).as_vec3(),
            frame,
            exposure: 1.0,
            focal: size[1] as f32 * 0.5 / (camera.fov_y * 0.5).tan(),
            delta: view.delta,
            flags: u32::from(view.snap) | u32::from(fresh) << 1 | u32::from(show.globe) << 2,
            wind: cube::tangent(up).0.as_vec3(),
            clearance: view.clearance as f32,
            drift: [0.0; 4],
            show: [show.cloud, show.plates, show.swirl.sin(), show.swirl.cos()],
            year: [show.year[0], show.year[1], show.year[2], 0.0],
            sky: [0.0; 4],
            moved: [0.0; 4],
        }
    }
}

pub struct View {
    pub camera: Camera,
    pub sun: DVec3,
    pub time: f64,
    pub delta: f32,
    /// Seconds the wind has blown, which moves the clouds and the weather.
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
                ("sky", offset_of!(FrameData, sky)),
                ("moved", offset_of!(FrameData, moved)),
            ],
        );
    }
}
