//! Small grass clumps and loose stones around the walker, batched by cube tile.
//! Sampling is deterministic and terrain queries run on a cancellable worker.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use bevy::{
    light::NotShadowCaster,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures_lite::future},
};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, terrain::value_noise};
use terra_landscape::{Edge, Landscape, MAX_LEVEL, Overlay, Revisions, TileKey};

use super::{mesh, mix, random};
use crate::{Atlas, CameraRig, Origin, PlanetPosition, RenderOptions, Speed, TerrainView};

const CELLS: u32 = 13;
const RINGS: usize = 3;

#[derive(Resource, Default)]
pub(crate) struct GroundCover {
    revisions: Option<Revisions>,
    center: Option<TileKey>,
    tiles: BTreeMap<TileKey, CoverTile>,
    desired: Vec<TileKey>,
    pending: Option<Pending>,
    material: Handle<StandardMaterial>,
}

struct CoverTile {
    draw: Option<Entity>,
    revisions: Revisions,
}

impl GroundCover {
    pub(crate) fn drawn_tiles(&self) -> usize {
        self.tiles
            .values()
            .filter(|tile| tile.draw.is_some())
            .count()
    }

    pub(crate) fn busy(&self) -> bool {
        self.revisions.is_some_and(|revisions| {
            self.desired.iter().any(|key| {
                self.tiles
                    .get(key)
                    .is_none_or(|tile| tile.revisions != revisions)
            })
        })
    }
}

type TileResult = Option<(Mesh, DVec3)>;

struct Pending {
    key: TileKey,
    stop: Arc<AtomicBool>,
    task: Task<TileResult>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<GroundCover>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            update
                .after(super::update)
                .before(crate::terrain_render::move_origin),
        );
}

fn setup(
    mut cover: ResMut<GroundCover>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    options: Res<RenderOptions>,
) {
    cover.material = materials.add(StandardMaterial {
        perceptual_roughness: 0.85,
        reflectance: options.reflectance(0.32),
        double_sided: true,
        cull_mode: None,
        unlit: options.unlit,
        ..default()
    });
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct View<'w> {
    terrain: Res<'w, TerrainView>,
    camera: Res<'w, CameraRig>,
    atlas: Res<'w, Atlas>,
    origin: Res<'w, Origin>,
    options: Res<'w, RenderOptions>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

fn update(mut commands: Commands, mut cover: ResMut<GroundCover>, mut view: View) {
    let enabled = view.camera.altitude_m < 18.0
        && view.camera.ground_ready
        && view.atlas.overlay == Overlay::Natural
        && view.atlas.latest.speed != Speed::Max
        && view.options.vegetation
        && !view.options.nearest;
    let revisions = if enabled {
        view.terrain.revisions()
    } else {
        None
    };
    if revisions != cover.revisions {
        let replace_bed = cover
            .revisions
            .zip(revisions)
            .is_none_or(|(old, new)| old.water != new.water);
        cover.pending = None;
        if replace_bed {
            for tile in std::mem::take(&mut cover.tiles).into_values() {
                if let Some(entity) = tile.draw {
                    commands.entity(entity).despawn();
                }
            }
            cover.center = None;
        }
        cover.revisions = revisions;
    }
    let Some(revisions) = revisions else {
        return;
    };

    let center = TileKey::at(view.camera.direction, MAX_LEVEL);
    if cover.center != Some(center) {
        cover.center = Some(center);
        cover.desired = neighbourhood(center);
        let retain: BTreeSet<_> = cover.desired.iter().copied().collect();
        cover.tiles.retain(|key, tile| {
            if retain.contains(key) {
                if let Some(entity) = tile.draw {
                    update_shadow(&mut commands, entity, center, *key);
                }
                true
            } else {
                if let Some(entity) = tile.draw {
                    commands.entity(entity).despawn();
                }
                false
            }
        });
        if cover
            .pending
            .as_ref()
            .is_some_and(|job| !retain.contains(&job.key))
        {
            cover.pending = None;
        }
    }

    if let Some(job) = &mut cover.pending {
        let Some(result) = future::block_on(future::poll_once(&mut job.task)) else {
            return;
        };
        let key = job.key;
        cover.pending = None;
        let draw = result.map(|(mesh, anchor)| {
            let entity = commands
                .spawn((
                    Mesh3d(view.meshes.add(mesh)),
                    MeshMaterial3d(cover.material.clone()),
                    PlanetPosition(anchor),
                    Transform::from_translation((anchor - view.origin.0).as_vec3()),
                ))
                .id();
            update_shadow(&mut commands, entity, center, key);
            entity
        });
        if let Some(previous) = cover.tiles.insert(key, CoverTile { draw, revisions })
            && let Some(entity) = previous.draw
        {
            commands.entity(entity).despawn();
        }
    }

    let Some(key) = cover.desired.iter().copied().find(|key| {
        cover
            .tiles
            .get(key)
            .is_none_or(|tile| tile.revisions != revisions)
    }) else {
        return;
    };
    let Some(source) = view.terrain.landscape().cloned() else {
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::clone(&stop);
    let task = AsyncComputeTaskPool::get().spawn(async move { generate(&source, key, &cancelled) });
    cover.pending = Some(Pending { key, stop, task });
}

// Only the nearest five cover tiles contribute small contact shadows.
fn update_shadow(commands: &mut Commands, entity: Entity, center: TileKey, key: TileKey) {
    if center == key
        || Edge::ALL
            .into_iter()
            .any(|edge| center.neighbor(edge) == key)
    {
        commands.entity(entity).remove::<NotShadowCaster>();
    } else {
        commands.entity(entity).insert(NotShadowCaster);
    }
}

fn neighbourhood(center: TileKey) -> Vec<TileKey> {
    let mut keys = BTreeSet::from([center]);
    let mut frontier = vec![center];
    for _ in 0..RINGS {
        let mut next = Vec::new();
        for key in frontier {
            for edge in Edge::ALL {
                let neighbour = key.neighbor(edge);
                if keys.insert(neighbour) {
                    next.push(neighbour);
                }
            }
        }
        frontier = next;
    }
    let mut nearest: Vec<_> = keys.into_iter().collect();
    let direction = center.center();
    nearest.sort_by(|a, b| {
        b.center()
            .dot(direction)
            .total_cmp(&a.center().dot(direction))
    });
    nearest
}

fn generate(source: &Landscape, key: TileKey, stop: &AtomicBool) -> TileResult {
    let mut shape = mesh::Shape::default();
    let clump = mesh::grass();
    let stones = [mesh::stone(0), mesh::stone(1), mesh::stone(2)];
    let radius = PLANET_RADIUS_M + source.snapshot.sea_level_m;
    let anchor = key.center() * radius;
    let seed = source.snapshot.settings.seed as u64;
    let [x, y] = key.indices().map(u64::from);
    let tile_key = mix(seed ^ x ^ (y << 22) ^ ((key.face() as u64) << 44));
    for i in 0..CELLS * CELLS {
        if stop.load(Relaxed) {
            return None;
        }
        let slot = mix(tile_key ^ u64::from(i));
        let jitter = |channel| 3 + (26.0 * random(slot, channel)) as u32;
        let direction = key.sample(
            CELLS * 32,
            i % CELLS * 32 + jitter(0),
            i / CELLS * 32 + jitter(1),
        );
        let q = direction * (PLANET_RADIUS_M / 7.0);
        let patch = (0.5 + value_noise(q, seed as u32) * 0.74).clamp(0.12, 0.97);
        // Sample fewer candidates in the scattered gaps and guarantee that the
        // denser patches do not align with the tile lattice.
        if random(slot, 2) > patch {
            continue;
        }
        let Some(ecology) = source.ecology_at(direction) else {
            continue;
        };
        let frozen = ecology.cover.land_ice + ecology.cover.snow;
        let growth = (1.0 - frozen)
            * (ecology.rooted_meadow * 2.25
                + ecology.rooted_forest * (0.38 + 0.56 * ecology.wetness)
                + ecology.cover.dry_cover * 0.36)
            * (1.0 - 0.74 * ecology.cover.rock);
        let loose_stone = (1.0 - frozen)
            * (0.13
                + 0.54 * ecology.cover.rock
                + 0.21 * ecology.cover.dry_cover
                + 0.18 * ecology.cover.alluvium);
        let draw = random(slot, 3);
        let (prototype, size, tint) = if draw < growth {
            let dry = (1.0 - ecology.wetness) as f32;
            (
                &clump,
                0.37 + 0.72 * random(slot, 5).powi(2) as f32,
                Vec3::new(0.91 + 0.22 * dry, 1.10 - 0.22 * dry, 0.92 - 0.13 * dry),
            )
        } else if draw < growth + loose_stone {
            (
                &stones[(random(slot, 4) * 3.0) as usize],
                0.11 + 0.68 * random(slot, 5).powi(2) as f32,
                Vec3::splat(0.83 + 0.28 * random(slot, 7) as f32),
            )
        } else {
            continue;
        };
        let ground = source.ground_at(direction);
        if ground.normal.dot(direction) < 0.66 {
            continue;
        }
        let rotation = Quat::from_rotation_arc(Vec3::Y, ground.normal.as_vec3())
            * Quat::from_rotation_y((random(slot, 6) * std::f64::consts::TAU) as f32);
        let offset = (ground.position_m - 0.025 * direction - anchor).as_vec3();
        shape.instance(prototype, offset, rotation, size, tint);
    }
    if shape.is_empty() {
        return None;
    }
    Some((shape.build().0, anchor))
}
