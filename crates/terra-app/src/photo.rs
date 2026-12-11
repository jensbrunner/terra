//! Offscreen screenshot capture written to sRGB PNG.
//!
//! A [`Photo`] request spawns a second `Camera3d` at order −1 that shares the player
//! camera's transform, projection, exposure, tonemapping, dither, atmosphere settings
//! and MSAA, but renders into an `Rgba8UnormSrgb` image. Six frames later it attaches
//! a one-shot texture readback, strips the 256-byte row padding the copy requires,
//! and saves the PNG. Lab runs also save a crop of `width/2 × height/2` taken at
//! `(width/4, height/3)`.
//!
//! # Readback timing
//!
//! The frame counter is deliberate: the target must have been rendered several times
//! so atmosphere and tonemapping have settled before the texture is read. Readback is
//! asynchronous — the PNG is written only in the `ReadbackComplete` observer, which may
//! fire after the frame that requested it. A 5 s timeout abandons a stuck capture with
//! a warning rather than blocking or panicking. Only one capture may be in flight;
//! extra requests are dropped with a warning.
//!
//! # What a capture measures
//!
//! Nothing. A photo is pixels, not a timing sample: the six-frame wait and readback are
//! capture cost and must never be reported as frame time. `replay.rs` owns display and
//! GPU measurements.
//!
//! The photo camera stores its absolute eye and re-derives its render translation from
//! the current [`Origin`] every frame, so a rebase between spawn and readback cannot
//! shift the shot.
//!
//! These systems run in `PostUpdate` before transform propagation, so a spawned camera
//! is available to the same frame's render extract.
//!
//! See `docs/05-rendering-app.md` §10.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use bevy::{
    asset::RenderAssetUsages,
    camera::{Exposure, Hdr, RenderTarget},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    pbr::AtmosphereSettings,
    prelude::*,
    render::{
        gpu_readback::{ReadbackComplete, ReadbackOnce},
        render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages},
    },
    window::PrimaryWindow,
};

use crate::camera::{Origin, PlayerCamera};

/// Request to save one PNG. The last request in a frame wins.
#[derive(Message)]
pub struct Photo(pub PathBuf);

/// A capture in progress: target image, output path and readback bookkeeping.
///
/// `absolute_eye` is planet-fixed and survives origin rebases; `extent` is the full
/// padded target size used to strip rows on readback; `crop` is set for lab runs.
#[derive(Component)]
pub(crate) struct PhotoTarget {
    image: Handle<Image>,
    path: PathBuf,
    extent: Extent3d,
    absolute_eye: glam::DVec3,
    started: Instant,
    crop: bool,
    elapsed_frames: u32,
}

/// Adds the [`Photo`] message and the capture systems.
pub struct PhotoPlugin;

impl Plugin for PhotoPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Photo>().add_systems(
            PostUpdate,
            (start_photo, prepare_photo)
                .chain()
                .before(bevy::transform::TransformSystems::Propagate),
        );
    }
}

/// Player camera components a photo must copy to reproduce the visible frame.
type ViewComponents = (
    &'static Transform,
    &'static Projection,
    &'static Exposure,
    &'static Tonemapping,
    &'static DebandDither,
    &'static AtmosphereSettings,
    &'static Msaa,
);

/// Player camera view, window size, origin and lab presence, bundled for both systems.
#[derive(bevy::ecs::system::SystemParam)]
struct MainCamera<'w, 's> {
    view: Single<'w, 's, ViewComponents, With<PlayerCamera>>,
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    origin: Res<'w, Origin>,
    lab: Option<Res<'w, crate::lab::Lab>>,
}

/// Spawn the offscreen photo camera for the newest request, unless one is in flight.
///
/// The target image is created at the window's physical size with `COPY_SRC` added so
/// the readback can copy it. The spawned camera keeps the player camera's transform
/// *and* its absolute eye, which is what makes it rebase-safe.
fn start_photo(
    mut requests: MessageReader<Photo>,
    camera: MainCamera,
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    busy: Query<Entity, With<PhotoTarget>>,
) {
    let Some(Photo(path)) = requests.read().last() else {
        return;
    };
    if !busy.is_empty() {
        warn!("A screenshot is already in progress");
        return;
    }
    let (transform, projection, exposure, tonemapping, dither, atmosphere, msaa) = *camera.view;
    let [width, height] = camera.lab.as_ref().map_or(
        [
            camera.window.physical_width().max(1),
            camera.window.physical_height().max(1),
        ],
        |lab| {
            [
                lab.fixture.viewport[0].max(1),
                lab.fixture.viewport[1].max(1),
            ]
        },
    );
    let mut image = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let extent = image.texture_descriptor.size;
    let image = images.add(image);
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: -1,
            ..default()
        },
        RenderTarget::Image(image.clone().into()),
        Hdr,
        *exposure,
        *tonemapping,
        *dither,
        atmosphere.clone(),
        *msaa,
        *transform,
        projection.clone(),
        PhotoTarget {
            image,
            path: path.clone(),
            extent,
            absolute_eye: camera.origin.0 + transform.translation.as_dvec3(),
            started: Instant::now(),
            crop: camera.lab.is_some(),
            elapsed_frames: 0,
        },
    ));
}

/// Track the photo camera's absolute eye across rebases and start the readback.
///
/// The counter is the timing contract: the target has been rendered six times before
/// the copy is requested, which also covers a frame where the camera was first added.
/// A capture older than 5 s is abandoned and despawned.
fn prepare_photo(
    mut commands: Commands,
    origin: Res<Origin>,
    jobs: Query<(Entity, &mut PhotoTarget, &mut Transform)>,
) {
    for (entity, mut job, mut transform) in jobs {
        transform.translation = (job.absolute_eye - origin.0).as_vec3();
        job.elapsed_frames += 1;
        if job.elapsed_frames == 6 {
            commands
                .entity(entity)
                .insert(ReadbackOnce::texture(job.image.clone()))
                .observe(save_photo);
        } else if job.started.elapsed() > Duration::from_secs(5) {
            warn!("Timed out waiting for Terra screenshot");
            commands.entity(entity).despawn();
        }
    }
}

/// Turn the finished readback into a PNG and clean up.
///
/// wgpu rows are padded to 256 bytes, so the raw copy is taller/strider than the
/// image; rows are repacked to the exact width before decoding. sRGB data is written
/// as-is because the target format is already `Rgba8UnormSrgb`. This runs in an
/// observer, so it may execute a frame after the readback was requested.
fn save_photo(done: On<ReadbackComplete>, photos: Query<&PhotoTarget>, mut commands: Commands) {
    let entity = done.entity;
    let Ok(photo) = photos.get(entity) else {
        return;
    };
    let pitch = photo.extent.width as usize * 4;
    // Texture copies require rows aligned to 256 bytes; the last row may be absent.
    let padded = pitch.next_multiple_of(256);
    let mut pixels = Vec::with_capacity(pitch * photo.extent.height as usize);
    for row in done.data.chunks(padded).take(photo.extent.height as usize) {
        if row.len() < pitch {
            break;
        }
        pixels.extend_from_slice(&row[..pitch]);
    }
    let size = pitch * photo.extent.height as usize;
    if pixels.len() == size {
        let image = Image::new(
            photo.extent,
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        let save = image
            .try_into_dynamic()
            .map_err(|error| error.to_string())
            .and_then(|image| {
                image.save(&photo.path).map_err(|error| error.to_string())?;
                if photo.crop {
                    let width = image.width();
                    let height = image.height();
                    let name = format!(
                        "{}-crop.png",
                        photo.path.file_stem().unwrap().to_string_lossy()
                    );
                    image
                        .crop_imm(width / 4, height / 3, width / 2, height / 2)
                        .save(photo.path.with_file_name(name))
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            });
        match save {
            Ok(()) => info!("Screenshot saved to {}", photo.path.display()),
            Err(error) => warn!("Could not save screenshot: {error}"),
        }
    } else {
        warn!("Incomplete texture readback for screenshot");
    }
    commands.entity(entity).despawn();
}
