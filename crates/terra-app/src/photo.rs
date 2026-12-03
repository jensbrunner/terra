use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use bevy::{
    asset::RenderAssetUsages,
    camera::{Exposure, Hdr, RenderTarget},
    core_pipeline::tonemapping::Tonemapping,
    pbr::AtmosphereSettings,
    prelude::*,
    render::{
        gpu_readback::{ReadbackComplete, ReadbackOnce},
        render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages},
    },
    window::PrimaryWindow,
};

use crate::camera::{Origin, PlayerCamera};

#[derive(Message)]
pub struct Photo(pub PathBuf);

#[derive(Component)]
struct PhotoTarget {
    image: Handle<Image>,
    path: PathBuf,
    extent: Extent3d,
    absolute_eye: glam::DVec3,
    started: Instant,
    elapsed_frames: u32,
}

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

type ViewComponents = (
    &'static Transform,
    &'static Projection,
    &'static Exposure,
    &'static Tonemapping,
    &'static AtmosphereSettings,
    &'static Msaa,
);

#[derive(bevy::ecs::system::SystemParam)]
struct MainCamera<'w, 's> {
    view: Single<'w, 's, ViewComponents, With<PlayerCamera>>,
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    origin: Res<'w, Origin>,
}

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
    let (transform, projection, exposure, tonemapping, atmosphere, msaa) = *camera.view;
    let width = (camera.window.width().round() as u32).max(1);
    let height = (camera.window.height().round() as u32).max(1);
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
            elapsed_frames: 0,
        },
    ));
}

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

fn save_photo(done: On<ReadbackComplete>, photos: Query<&PhotoTarget>, mut commands: Commands) {
    let entity = done.entity;
    let Ok(photo) = photos.get(entity) else {
        return;
    };
    let pitch = photo.extent.width as usize * 4;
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
            .and_then(|image| image.save(&photo.path).map_err(|error| error.to_string()));
        match save {
            Ok(()) => info!("Screenshot saved to {}", photo.path.display()),
            Err(error) => warn!("Could not save screenshot: {error}"),
        }
    } else {
        warn!("Incomplete texture readback for screenshot");
    }
    commands.entity(entity).despawn();
}
