use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{
        Indices, PrimitiveTopology,
        morph::{MeshMorphWeights, MorphAttributes},
    },
    prelude::*,
    render::{Render, RenderApp, RenderSystems, mesh::RenderMesh, render_asset::RenderAssets},
};
use glam::DVec3;
use terra_core::simulation::WorldSnapshot;
use terra_landscape::{
    Face, Geometry, Landscape, Overlay, SurfaceHit, SurfacePoint, Tile, TileKey,
    cut::{self, Patch},
};

use crate::{Atlas, CameraRig, Origin, material::TerrainMaterial, worker::Speed};

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        let uploads = Uploads::default();
        app.insert_resource(uploads.clone())
            .init_resource::<TerrainView>()
            .insert_resource(TerrainWorker::start())
            .add_systems(Startup, setup_materials);
        app.sub_app_mut(RenderApp)
            .insert_resource(uploads)
            .add_systems(Render, note_uploaded.after(RenderSystems::PrepareAssets));
    }
}

#[derive(Resource, Clone, Default)]
struct Uploads(Arc<Mutex<UploadStatus>>);

#[derive(Default)]
struct UploadStatus {
    id: u64,
    meshes: Vec<AssetId<Mesh>>,
    ready: bool,
}

fn note_uploaded(uploads: Res<Uploads>, assets: Res<RenderAssets<RenderMesh>>) {
    let mut upload = uploads.0.lock().unwrap();
    if !upload.ready && upload.meshes.iter().all(|id| assets.get(*id).is_some()) {
        upload.ready = true;
    }
}

#[derive(Component)]
pub struct PlanetPosition(pub DVec3);

#[derive(Resource)]
struct Materials {
    solid: Handle<StandardMaterial>,
    water: Handle<StandardMaterial>,
    detailed_solid: Handle<TerrainMaterial>,
}

fn setup_materials(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
) {
    commands.insert_resource(Materials {
        detailed_solid: terrain_materials.add(TerrainMaterial {
            base: StandardMaterial {
                perceptual_roughness: 0.88,
                ..default()
            },
            extension: default(),
        }),
        solid: materials.add(StandardMaterial {
            perceptual_roughness: 0.88,
            ..default()
        }),
        water: materials.add(StandardMaterial {
            perceptual_roughness: 0.27,
            reflectance: 0.52,
            ..default()
        }),
    });
}

#[derive(Clone)]
struct Batch {
    snapshot: Arc<WorldSnapshot>,
    overlay: Overlay,
    cut: Vec<Patch>,
    request: Vec<Patch>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Work {
    input: Option<Batch>,
    output: Option<(Batch, Vec<Tile>)>,
    stop: bool,
}

#[derive(Resource)]
struct TerrainWorker {
    mail: Arc<(Mutex<Work>, Condvar)>,
    quit: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TerrainWorker {
    fn start() -> Self {
        let mail = Arc::new((Mutex::new(Work::default()), Condvar::new()));
        let quit = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&mail);
        let stopping = Arc::clone(&quit);
        let join = thread::Builder::new()
            .name("Terra landscape".into())
            .spawn(move || {
                let mut landscape: Option<Landscape> = None;
                loop {
                    let (state, notify) = &*shared;
                    let mut state = notify
                        .wait_while(state.lock().unwrap(), |s| s.input.is_none() && !s.stop)
                        .unwrap();
                    if state.stop {
                        break;
                    }
                    let job = state.input.take().unwrap();
                    drop(state);
                    if landscape.as_ref().is_none_or(|source| {
                        !Arc::ptr_eq(&source.snapshot.bed_m, &job.snapshot.bed_m)
                    }) {
                        landscape = Some(Landscape::new(Arc::clone(&job.snapshot)));
                    }
                    let source = landscape.as_ref().unwrap();
                    let mut ready = Vec::with_capacity(job.request.len());
                    for &patch in &job.request {
                        if stopping.load(Ordering::Acquire) || job.cancelled.load(Ordering::Acquire)
                        {
                            break;
                        }
                        ready.push(source.tile(patch, job.overlay));
                    }
                    let mut state = shared.0.lock().unwrap();
                    if !job.cancelled.load(Ordering::Acquire) && ready.len() == job.request.len() {
                        state.output = Some((job, ready));
                    }
                }
            })
            .expect("start landscape worker");
        Self {
            mail,
            quit,
            join: Some(join),
        }
    }

    fn submit(&self, job: Batch) {
        let (state, notify) = &*self.mail;
        state.lock().unwrap().input = Some(job);
        notify.notify_one();
    }

    fn poll(&self) -> Option<(Batch, Vec<Tile>)> {
        self.mail.0.lock().unwrap().output.take()
    }
}

impl Drop for TerrainWorker {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        let (state, notify) = &*self.mail;
        state.lock().unwrap().stop = true;
        notify.notify_one();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct Entry {
    tile: Tile,
    entities: Vec<Entity>,
    transition: Option<Transition>,
}

struct Transition {
    world_offsets: Vec<[f32; 3]>,
    started: Option<Instant>,
}

#[derive(Component)]
pub(crate) struct Refine {
    start: Option<Instant>,
}

fn morph_weight(start: Option<Instant>) -> f32 {
    let phase = start.map_or(0.0, |start| (start.elapsed().as_secs_f32() / 0.34).min(1.0));
    1.0 - phase * phase * (3.0 - 2.0 * phase)
}

pub fn animate_refinement(
    mut commands: Commands,
    mut meshes: Query<(Entity, &Refine, &mut MeshMorphWeights)>,
) {
    for (entity, timer, mut weights) in &mut meshes {
        let weight = morph_weight(timer.start);
        if let MeshMorphWeights::Value { weights } = &mut *weights {
            weights[0] = weight;
        }
        if weight <= 0.0 {
            commands.entity(entity).remove::<Refine>();
        }
    }
}

impl Entry {
    fn discard(self, commands: &mut Commands) {
        for entity in self.entities {
            commands.entity(entity).despawn();
        }
    }
}

#[derive(Default)]
struct Displayed {
    world: Option<Arc<WorldSnapshot>>,
    overlay: Overlay,
    entries: HashMap<Patch, Entry>,
    lookup: HashMap<TileKey, Patch>,
}

impl Displayed {
    fn current(&self, snapshot: &WorldSnapshot, overlay: Overlay) -> bool {
        self.world.as_ref().is_some_and(|world| {
            world.world_id == snapshot.world_id
                && Arc::ptr_eq(&world.bed_m, &snapshot.bed_m)
                && overlay == self.overlay
        })
    }
}

struct Uploading {
    batch: Batch,
    entries: HashMap<Patch, Entry>,
    id: u64,
}

#[derive(Resource, Default)]
pub struct TerrainView {
    active: Displayed,
    baking: Option<Batch>,
    uploading: Option<Uploading>,
    next_selection: Option<Instant>,
    serial: u64,
}

impl TerrainView {
    pub fn tiles(&self) -> usize {
        self.active.entries.len()
    }

    pub fn world(&self) -> Option<&WorldSnapshot> {
        self.active.world.as_deref()
    }

    pub fn snapshot(&self) -> Option<Arc<WorldSnapshot>> {
        self.active.world.clone()
    }

    pub fn ground_at(&self, direction: DVec3, minimum_level: u8) -> Option<SurfacePoint> {
        let mut key = TileKey::at(direction, terra_landscape::MAX_LEVEL);
        loop {
            if let Some(patch) = self.active.lookup.get(&key) {
                if key.level() >= minimum_level {
                    return self.active.entries[patch].tile.ground_at(direction);
                }
                return None;
            }
            key = key.parent()?;
        }
    }

    pub fn hit(&self, origin: DVec3, direction: DVec3) -> Option<SurfaceHit> {
        let mut best: Option<SurfaceHit> = None;
        for entry in self.active.entries.values() {
            let far = best.map_or(f64::INFINITY, |hit| hit.distance_m);
            let hit = if let Some(transition) = &entry.transition {
                entry.tile.hit_deformed(
                    origin,
                    direction,
                    far,
                    &transition.world_offsets,
                    morph_weight(transition.started),
                )
            } else {
                entry.tile.hit(origin, direction, far)
            };
            if let Some(hit) = hit {
                best = Some(hit);
            }
        }
        best
    }

    pub fn busy(&self) -> bool {
        self.baking.is_some() || self.uploading.is_some()
    }
}

fn to_mesh(geometry: &Geometry) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, geometry.position.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, geometry.normal.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, geometry.color.clone())
    .with_inserted_indices(Indices::U32(geometry.indices.clone()))
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct TerrainResources<'w> {
    uploads: Res<'w, Uploads>,
    worker: Res<'w, TerrainWorker>,
    materials: Res<'w, Materials>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

pub fn update_terrain(
    mut commands: Commands,
    atlas: Res<Atlas>,
    camera: Res<CameraRig>,
    origin: Res<Origin>,
    mut terrain: ResMut<TerrainView>,
    mut resources: TerrainResources,
) {
    let Some(world) = atlas.latest.snapshot.as_ref() else {
        return;
    };
    let draining = atlas.latest.speed == Speed::Max;
    let overlay = atlas.overlay;
    if let Some(baking) = &terrain.baking
        && (baking.snapshot.world_id != world.world_id
            || overlay != baking.overlay
            || (draining && baking.cut.iter().any(|p| p.key.level() > 0)))
    {
        baking.cancelled.store(true, Ordering::Release);
        terrain.baking = None;
    }
    if let Some(uploading) = &terrain.uploading {
        let still_relevant = uploading.batch.snapshot.world_id == world.world_id
            && uploading.batch.overlay == overlay
            && (!draining || uploading.batch.cut.iter().all(|p| p.key.level() == 0));
        let ready = {
            let state = resources.uploads.0.lock().unwrap();
            state.id == uploading.id && state.ready
        };
        if (ready || !still_relevant)
            && let Some(uploading) = terrain.uploading.take()
        {
            if still_relevant {
                activate(&mut commands, &mut terrain.active, uploading);
            } else {
                for entry in uploading.entries.into_values() {
                    entry.discard(&mut commands);
                }
            }
        }
    }

    if let Some((batch, tiles)) = resources.worker.poll() {
        let matched = terrain
            .baking
            .as_ref()
            .is_some_and(|baking| Arc::ptr_eq(&batch.cancelled, &baking.cancelled));
        if matched {
            terrain.baking = None;
            let is_current = batch.snapshot.world_id == world.world_id && batch.overlay == overlay;
            if is_current {
                terrain.serial += 1;
                let promote = terrain.active.current(&batch.snapshot, batch.overlay)
                    && !draining
                    && camera.mode != crate::Mode::Ground;
                let active = promote.then_some(&terrain.active);
                terrain.uploading = Some(upload(
                    &mut commands,
                    &mut resources,
                    origin.0,
                    batch,
                    tiles,
                    terrain.serial,
                    active,
                ));
            }
        }
    }
    if terrain.baking.is_some() || terrain.uploading.is_some() {
        return;
    }
    let now = Instant::now();
    if terrain.next_selection.is_some_and(|next| now < next) {
        return;
    }
    terrain.next_selection = Some(now + Duration::from_millis(90));

    let same_bed = terrain.active.world.as_ref().is_some_and(|shown| {
        shown.world_id == world.world_id && Arc::ptr_eq(&shown.bed_m, &world.bed_m)
    });
    let current = same_bed && terrain.active.overlay == overlay;
    let cut = if draining || !same_bed {
        // A new geography is first staged as complete low-cost coverage.
        Face::ALL
            .into_iter()
            .map(|face| Patch {
                key: TileKey::root(face),
                coarser_edges: 0,
            })
            .collect()
    } else if !current {
        let mut patches: Vec<_> = terrain.active.entries.keys().copied().collect();
        patches.sort_unstable();
        patches
    } else {
        cut::select(&camera.terrain_view())
    };
    let request: Vec<_> = cut
        .iter()
        .copied()
        .filter(|p| !current || !terrain.active.entries.contains_key(p))
        .collect();
    if request.is_empty() && cut.len() == terrain.active.entries.len() {
        return;
    }
    let frozen = if same_bed {
        Arc::clone(terrain.active.world.as_ref().unwrap())
    } else {
        Arc::clone(world)
    };
    let batch = Batch {
        snapshot: frozen,
        overlay,
        cut,
        request,
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    if batch.request.is_empty() {
        activate(
            &mut commands,
            &mut terrain.active,
            Uploading {
                batch,
                entries: HashMap::new(),
                id: 0,
            },
        );
    } else {
        terrain.baking = Some(batch.clone());
        resources.worker.submit(batch);
    }
}

fn activate(commands: &mut Commands, active: &mut Displayed, uploading: Uploading) {
    if !active.current(&uploading.batch.snapshot, uploading.batch.overlay) {
        for entry in active.entries.drain().map(|(_, entry)| entry) {
            entry.discard(commands);
        }
    }
    let keep: HashSet<_> = uploading.batch.cut.into_iter().collect();
    active.entries.retain(|patch, entry| {
        if keep.contains(patch) {
            true
        } else {
            for &entity in &entry.entities {
                commands.entity(entity).despawn();
            }
            false
        }
    });
    let now = Instant::now();
    for (patch, mut entry) in uploading.entries {
        if let Some(transition) = &mut entry.transition {
            transition.started = Some(now);
            commands
                .entity(entry.entities[0])
                .insert(Refine { start: Some(now) });
        }
        for &entity in &entry.entities {
            commands.entity(entity).insert(Visibility::Visible);
        }
        active.entries.insert(patch, entry);
    }
    active.lookup = active
        .entries
        .keys()
        .map(|&patch| (patch.key, patch))
        .collect();
    let deepest = active
        .entries
        .keys()
        .map(|p| p.key.level())
        .max()
        .unwrap_or(0);
    debug!(
        "Terrain cut: {} patches, deepest level {deepest}",
        active.entries.len()
    );
    active.world = Some(uploading.batch.snapshot);
    active.overlay = uploading.batch.overlay;
}

fn upload(
    commands: &mut Commands,
    resources: &mut TerrainResources,
    origin: DVec3,
    batch: Batch,
    tiles: Vec<Tile>,
    id: u64,
    active: Option<&Displayed>,
) -> Uploading {
    let mut meshes = Vec::new();
    let mut entries = HashMap::new();
    let detailed = batch.overlay == Overlay::Natural;
    for tile in tiles {
        let mut entities = Vec::new();
        let transition = active.and_then(|active| start_transition(&tile, active));
        let assets = [
            (&tile.terrain, &resources.materials.solid, true),
            (&tile.water, &resources.materials.water, false),
        ];
        for (geometry, material, terrain) in assets {
            if geometry.indices.is_empty() {
                continue;
            }
            let mut mesh = to_mesh(geometry);
            if terrain && let Some(transition) = &transition {
                mesh.set_morph_targets(
                    transition
                        .world_offsets
                        .iter()
                        .map(|&offset| {
                            MorphAttributes::new(Vec3::from_array(offset), Vec3::ZERO, Vec3::ZERO)
                        })
                        .collect(),
                );
            }
            let mesh = resources.meshes.add(mesh);
            meshes.push(mesh.id());
            let mut entity = commands.spawn((
                Mesh3d(mesh),
                Transform::from_translation((tile.origin_m - origin).as_vec3()),
                PlanetPosition(tile.origin_m),
                Visibility::Hidden,
            ));
            if terrain && detailed && tile.patch.key.level() >= 4 {
                entity.insert(MeshMaterial3d(resources.materials.detailed_solid.clone()));
            } else {
                entity.insert(MeshMaterial3d(material.clone()));
            }
            if !terrain || !detailed {
                entity.insert(bevy::light::NotShadowCaster);
            }
            if terrain && transition.is_some() {
                entity.insert(MeshMorphWeights::Value { weights: vec![1.0] });
            }
            entities.push(entity.id());
        }
        entries.insert(
            tile.patch,
            Entry {
                tile,
                entities,
                transition,
            },
        );
    }
    *resources.uploads.0.lock().unwrap() = UploadStatus {
        id,
        meshes,
        ready: false,
    };
    Uploading { batch, entries, id }
}

fn start_transition(tile: &Tile, active: &Displayed) -> Option<Transition> {
    if !tile.water.indices.is_empty() || tile.patch.key.level() > 12 {
        return None;
    }
    let mut key = tile.patch.key.parent()?;
    let parent = loop {
        if let Some(key) = active.lookup.get(&key) {
            break &active.entries[key].tile;
        }
        key = key.parent()?;
    };
    if !parent.water.indices.is_empty() || parent.patch.key.level() == 0 {
        return None;
    }
    let stride = cut::SEGMENTS as usize + 1;
    let world_offsets = tile
        .terrain
        .position
        .iter()
        .enumerate()
        .map(|(i, &local)| {
            let (x, y) = (i % stride, i / stride);
            let boundary = x.min(y).min(stride - 1 - x).min(stride - 1 - y);
            if boundary == 0 {
                // The stitched edge belongs to both leaves and never moves in the transition.
                return [0.0; 3];
            }
            let target = tile.origin_m + DVec3::from(Vec3::from_array(local));
            let weight = (boundary as f64 / 2.0).min(1.0);
            parent
                .ground_at(target.normalize())
                .map_or([0.0; 3], |coarse| {
                    ((coarse.position_m - target) * weight).as_vec3().to_array()
                })
        })
        .collect();
    Some(Transition {
        world_offsets,
        started: None,
    })
}

pub fn move_origin(
    origin: Res<Origin>,
    mut query: Query<(&PlanetPosition, &mut Transform), Without<Camera3d>>,
) {
    if origin.is_changed() {
        for (anchor, mut transform) in &mut query {
            transform.translation = (anchor.0 - origin.0).as_vec3();
        }
    }
}
