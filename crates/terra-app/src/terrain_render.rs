//! Terrain streaming: cut selection, tile builds, staged uploads and the atlas.
//!
//! [`TerrainView`] is the read-only façade every other module uses; the mutable
//! machinery is private to this file and to one worker thread.
//!
//! # Pipeline
//!
//! ```text
//! select (90 ms gate) → build on "Terra landscape" → stage ≤4 MiB / 32 tiles per
//! frame → commit → move_origin
//! ```
//!
//! * **select** computes an LOD cut from `CameraRig::terrain_view()` through
//!   `terra_landscape::cut`, then diffs it against the resident cut using the
//!   `SolidKey`/`WaterKey`/`AppearanceKey` revision hierarchy.
//! * **build** has one coordinator owning the `Landscape` and `BuildCache`. It
//!   distributes independent tiles among up to six scoped workers. A job
//!   is replaceable and cancellable: a newer batch overwrites the input slot, and a
//!   result is published only when every requested tile finished and no cancel flag
//!   was set. A failed, cancelled or expired batch leaves the previous cut intact.
//! * **stage** spawns entities hidden, at most 4 MiB or 32 tiles per frame, and
//!   records their asset ids in `Uploads`.
//! * **commit** runs only after `note_uploaded` has seen every mesh and atlas image
//!   in `RenderAssets`; then the new entries become visible, tiles outside the cut
//!   are despawned and surviving tiles are retranslated.
//!
//! # Display versus simulation publication
//!
//! A committed cut stores the snapshot it was built from, that snapshot's
//! publication instant and its revision keys. The simulation may have published
//! newer snapshots meanwhile. `TerrainView::world()` and its time are the only
//! honest answer to "what is drawn"; never pair the cut's geometry with the newest
//! `Atlas` snapshot.
//!
//! A field-only refresh may carry a newer snapshot every 500 ms (1,250 ms while a
//! refined atlas is live and the simulation is not paused) without rebuilding solid
//! geometry. Solid reuse is decided by `SolidKey`, not by snapshot age.
//!
//! # Hidden until resident
//!
//! Staged entities are `Visibility::Hidden`, and their transform is not
//! authoritative until commit. `Uploads` holds the batch id and asset ids;
//! `note_uploaded` flips `ready` once `RenderAssets<RenderMesh>` and
//! `RenderAssets<GpuImage>` can resolve all of them. A tile therefore never appears
//! as an empty or half-textured patch. Landing and vegetation wait for a committed
//! patch before using its surface.
//!
//! # Origin
//!
//! Meshes are generated in absolute planet-fixed metres but spawned at
//! `tile.origin_m - Origin`. [`move_origin`] retranslates every `PlanetPosition`
//! entity (skipping `Camera3d`, which owns its own transform) when `Origin` changes,
//! so a rebase never rebuilds a mesh.
//!
//! # Max
//!
//! At `Speed::Max` the cut drains to six level-0 roots with no selection and a
//! coarse atlas; the previous cut stays visible while that is prepared, and
//! `coarse_recovery` recovers to roots after a batch deadline expiry.
//!
//! See `docs/05-rendering-app.md` §4 and §11, `docs/02-architecture.md`, and the
//! revision lifetimes in `crates/terra-landscape/src/revision.rs`. The revision
//! contract itself — one-way lifetimes, quantization, the in-process caveat — is owned
//! there and summarised in `docs/program/results/T04C-2026-12-09.md`; this module only
//! consumes its keys.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems, mesh::RenderMesh, render_asset::RenderAssets,
        texture::GpuImage,
    },
};
use glam::DVec3;
use terra_core::simulation::WorldSnapshot;
use terra_landscape::{
    AppearanceKey, Face, Geometry, Landscape, Overlay, Revisions, SolidKey, SurfaceHit,
    SurfacePoint, Tile, TileColors, TileKey, WaterKey,
    cut::{self, Deviation, Patch},
};

use crate::{
    Atlas, CameraRig, Origin,
    material::{GroundSurface, TerrainMaterial},
    orbital::{self, BakedAtlas},
    worker::Speed,
};

/// Installs the `TerrainView` resource, the worker thread, the terrain materials
/// and the render-world residency check.
pub struct TerrainPlugin {
    /// Macro parent used by the landscape reconstruction. `Physical` is the
    /// diagnostic `--lab-raw-bed` configuration.
    parent: terra_landscape::ParentSource,
}

impl TerrainPlugin {
    /// Install with an explicit parent source fixed at startup.
    pub fn new(parent: terra_landscape::ParentSource) -> Self {
        Self { parent }
    }
}

impl Default for TerrainPlugin {
    fn default() -> Self {
        Self::new(terra_landscape::ParentSource::Macro)
    }
}

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        let uploads = Uploads::default();
        app.insert_resource(uploads.clone())
            .init_resource::<TerrainView>()
            .insert_resource(TerrainWorker::start(self.parent))
            .add_systems(Startup, setup_materials);
        app.sub_app_mut(RenderApp)
            .insert_resource(uploads)
            .add_systems(Render, note_uploaded.after(RenderSystems::PrepareAssets));
    }
}

/// Shared residency flag between the main world and the render world.
///
/// The main world writes the ids of the assets it just staged; `note_uploaded`
/// runs in `RenderApp` after `PrepareAssets` and sets `ready` when all of them
/// exist on the GPU. Cloning is cheap (`Arc`).
#[derive(Resource, Clone, Default)]
struct Uploads(Arc<Mutex<UploadStatus>>);

/// Asset ids of the current staging batch plus its readiness.
#[derive(Default)]
struct UploadStatus {
    /// Matches `Uploading::id` so a late check cannot satisfy a newer batch.
    id: u64,
    meshes: Vec<AssetId<Mesh>>,
    atlas: Option<AssetId<Image>>,
    region: Option<AssetId<Image>>,
    ready: bool,
}

/// Render-world half of the hidden-until-resident rule.
///
/// Runs after asset preparation; once every staged mesh (and the atlas image, if
/// any) is present in `RenderAssets`, the batch is safe to make visible. A batch
/// with no meshes and no atlas resolves immediately.
fn note_uploaded(
    uploads: Res<Uploads>,
    assets: Res<RenderAssets<RenderMesh>>,
    images: Res<RenderAssets<GpuImage>>,
) {
    let mut upload = uploads.0.lock().unwrap();
    if !upload.ready
        && upload.meshes.iter().all(|id| assets.get(*id).is_some())
        && upload.atlas.is_none_or(|id| images.get(id).is_some())
        && upload.region.is_none_or(|id| images.get(id).is_some())
    {
        upload.ready = true;
    }
}

/// Absolute planet-fixed anchor of an entity's transform.
///
/// The stored `Transform.translation` is render-relative (`anchor - Origin`);
/// `move_origin` rewrites it from this anchor whenever `Origin` changes, so the
/// anchor is the durable value and the transform is a derived cache.
#[derive(Component)]
pub struct PlanetPosition(pub DVec3);

/// The four terrain materials: plain (diagnostic/unlit) and `GroundSurface`-
/// extended natural materials for solid and water.
#[derive(Resource)]
struct Materials {
    solid: Handle<StandardMaterial>,
    water: Handle<StandardMaterial>,
    natural_solid: Handle<TerrainMaterial>,
    natural_water: Handle<TerrainMaterial>,
    cover: Handle<StandardMaterial>,
}

/// Create both material families once, so overlays can swap a live entity's
/// material without allocating.
fn setup_materials(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
    mut images: ResMut<Assets<Image>>,
    options: Res<crate::RenderOptions>,
) {
    let solid = StandardMaterial {
        perceptual_roughness: 0.88,
        reflectance: options.reflectance(0.5),
        unlit: options.unlit,
        ..default()
    };
    let water = StandardMaterial {
        perceptual_roughness: 0.55,
        reflectance: options.reflectance(0.354),
        unlit: options.unlit,
        ..default()
    };
    let cover = StandardMaterial {
        base_color: Color::srgba(0.86, 0.90, 0.95, 1.0),
        perceptual_roughness: 0.9,
        alpha_mode: AlphaMode::Blend,
        depth_bias: -100.0,
        cull_mode: None,
        ..default()
    };
    let mut ground = GroundSurface::new(*options, false);
    if options.detail {
        crate::material::prepare_ground_detail(&mut ground, &mut images);
    }
    commands.insert_resource(Materials {
        natural_solid: terrain_materials.add(TerrainMaterial {
            base: solid.clone(),
            extension: ground,
        }),
        natural_water: terrain_materials.add(TerrainMaterial {
            base: water.clone(),
            extension: GroundSurface::new(*options, true),
        }),
        solid: materials.add(solid),
        water: materials.add(water),
        cover: materials.add(cover),
    });
}

/// One unit of terrain work: a cut/overlay/atlas request tied to a snapshot.
///
/// Sent to the worker and kept by the main world while it is baking, so a newer
/// request can cancel it via `cancelled` without waiting for the thread.
#[derive(Clone)]
struct Batch {
    generation: u64,
    snapshot: Arc<WorldSnapshot>,
    overlay: Overlay,
    revisions: Revisions,
    options: crate::RenderOptions,
    cut: Vec<Patch>,
    selection: Option<Arc<Selection>>,
    cut_stats: (f64, usize, usize),
    cache_stats: (usize, usize, usize),
    source: Option<Landscape>,
    request: Vec<TileRequest>,
    atlas_size: Option<usize>,
    region_spec: Option<orbital::RegionSpec>,
    submitted: Instant,
    published_at: Instant,
    cancelled: Arc<AtomicBool>,
}

/// A cut selection plus the resident cut it was diffed against.
///
/// `solid_matches`/`water_matches`/`color_matches` come from the revision keys;
/// `active` is a clone of the resident tiles so the worker can reuse geometry
/// without touching ECS data.
struct Selection {
    view: cut::View,
    splits: BTreeSet<TileKey>,
    active: HashMap<Patch, Tile>,
    solid_matches: bool,
    water_matches: bool,
    color_matches: bool,
}

impl Selection {
    /// One request per patch that cannot be reused as-is.
    ///
    /// When nothing changed revision-wise, an already resident patch is skipped;
    /// otherwise it asks the worker to reuse the solid mesh, refresh water, recolour
    /// or rebuild from scratch.
    fn requests(&self, patches: &[Patch]) -> Vec<TileRequest> {
        patches
            .iter()
            .filter_map(|&patch| {
                let existing = self.active.get(&patch);
                if self.solid_matches
                    && self.water_matches
                    && self.color_matches
                    && existing.is_some()
                {
                    return None;
                }
                Some(TileRequest {
                    patch,
                    reusable: existing.filter(|_| self.solid_matches).cloned(),
                    refresh_water: !self.water_matches,
                    recolor_solid: !self.color_matches,
                    overlay_changed: false,
                })
            })
            .collect()
    }
}

/// Prepared geometry budget: 128 MiB, evicted least-recently-used.
///
/// P0's settled air cuts hold ~2,800 patches at ~24 KiB each (67 MiB observed);
/// the old 64 MiB cap evicted tiles the same cut still needed. Raised with that
/// measurement rather than pre-emptively.
const PREPARED_BYTES: usize = 128 * 1024 * 1024;
/// Cached geometric-error samples before the map is dropped wholesale.
const DEVIATION_ENTRIES: usize = 8192;

/// Prepared tiles and error estimates for the current revision scope.
///
/// `scope` is the one-way lifetime from the revision module: a solid-key change
/// clears geometric errors, a water-key change clears tile geometry. A weather-only
/// change keeps both, which is what lets a field refresh reuse solid meshes.
#[derive(Default)]
struct BuildCache {
    solid: Option<SolidKey>,
    water: Option<WaterKey>,
    deviations: HashMap<TileKey, Deviation>,
    tiles: HashMap<Patch, (Tile, usize, usize)>,
    bytes: usize,
    clock: usize,
    hits: usize,
    misses: usize,
}

impl BuildCache {
    /// Drop caches whose revision level changed. Called only for refined cuts.
    fn scope(&mut self, revisions: Revisions) {
        if self.solid != Some(revisions.solid) {
            self.deviations.clear();
            self.solid = Some(revisions.solid);
        }
        if self.water != Some(revisions.water) {
            self.tiles.clear();
            self.bytes = 0;
            self.water = Some(revisions.water);
        }
    }

    /// Apply accesses in cut order, irrespective of worker completion order.
    fn record(&mut self, tile: &Tile, hit: bool) {
        self.clock += 1;
        let patch = tile.patch;
        if hit {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        if let Some((_, _, used)) = self.tiles.get_mut(&patch) {
            *used = self.clock;
            return;
        }
        let bytes = tile.buffer_bytes();
        if bytes <= PREPARED_BYTES {
            while self.bytes + bytes > PREPARED_BYTES {
                let (&oldest, _) = self
                    .tiles
                    .iter()
                    .min_by_key(|(_, (_, _, used))| *used)
                    .expect("nonempty cache exceeds budget");
                self.bytes -= self.tiles.remove(&oldest).unwrap().1;
            }
            self.tiles.insert(patch, (tile.clone(), bytes, self.clock));
            self.bytes += bytes;
        }
    }
}

/// What to do for one patch: reuse, refresh or rebuild.
#[derive(Clone)]
struct TileRequest {
    patch: Patch,
    /// Resident tile that may be reused if the solid key still matches.
    reusable: Option<Tile>,
    refresh_water: bool,
    recolor_solid: bool,
    overlay_changed: bool,
}

/// A tile plus the colours/material channels painted for the current overlay.
struct BakedTile {
    tile: Tile,
    colors: TileColors,
}

/// Bake independent tiles against a read-only snapshot and cache. Workers
/// never publish partial cuts or mutate the LRU. Keep tiny updates serial.
fn bake_tiles(
    job: &Batch,
    source: &Landscape,
    cache: &mut BuildCache,
    refine: bool,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Vec<BakedTile> {
    let bake = |request: &TileRequest| {
        let cached = if refine && request.reusable.is_none() {
            cache.tiles.get(&request.patch)
        } else {
            None
        };
        let tile = if let Some(mut tile) = request.reusable.clone() {
            if request.refresh_water {
                source.update_water(&mut tile);
            }
            tile
        } else if let Some((tile, _, _)) = cached {
            tile.clone()
        } else {
            source.tile(request.patch)
        };
        let recipe = (job.overlay, job.options.nearest, job.options.detail);
        let solid = request.recolor_solid || request.reusable.is_none();
        let water = job.options.water
            && (request.refresh_water
                || request.reusable.is_none()
                || request.overlay_changed
                || (request.recolor_solid && job.overlay != Overlay::Natural));
        let colors = if job.overlay == Overlay::Revision {
            let color = job.revisions.diagnostic_rgb();
            TileColors {
                material_detail: Default::default(),
                terrain: vec![
                    color;
                    if solid {
                        tile.terrain.position.len()
                    } else {
                        0
                    }
                ],
                water: vec![color; if water { tile.water.position.len() } else { 0 }],
                cover: Vec::new(),
            }
        } else {
            let (terrain, material_detail, cover) = if solid {
                source.paint_solid(
                    &tile,
                    recipe.0,
                    recipe.1,
                    recipe.2,
                    job.options.orbital_view == orbital::AtlasView::Natural,
                )
            } else {
                Default::default()
            };
            TileColors {
                terrain,
                material_detail,
                cover,
                water: if water {
                    source.water_colors(&tile, recipe.0, recipe.1, recipe.2)
                } else {
                    Vec::new()
                },
            }
        };
        (BakedTile { tile, colors }, cached.is_some())
    };
    let count = job.request.len();
    let lanes = if refine && count >= 32 {
        thread::available_parallelism()
            .map_or(1, usize::from)
            .saturating_sub(2)
            .clamp(1, 6)
    } else {
        1
    };
    // Requests are sorted by face and level. Stripe the expensive regional
    // tiles across workers, then restore request order before updating the LRU.
    let mut ready: Vec<_> = (0..count).map(|_| None).collect();
    let run = |lane: usize| {
        job.request
            .iter()
            .enumerate()
            .skip(lane)
            .step_by(lanes)
            .take_while(|_| !cancelled())
            .map(|(index, request)| (index, bake(request)))
            .collect::<Vec<_>>()
    };
    thread::scope(|scope| {
        let handles: Vec<_> = (1..lanes)
            .map(|lane| scope.spawn(move || run(lane)))
            .collect();
        for (index, tile) in run(0).into_iter().chain(
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap()),
        ) {
            ready[index] = Some(tile);
        }
    });
    if cancelled() {
        return Vec::new();
    }
    ready
        .into_iter()
        .zip(&job.request)
        .map(|(result, request)| {
            let (baked, hit) = result.expect("uncancelled tile");
            if refine && request.reusable.is_none() {
                cache.record(&baked.tile, hit);
            }
            baked
        })
        .collect()
}

/// The single input/output slot shared with the terrain thread.
#[derive(Default)]
struct Work {
    input: Option<Batch>,
    output: Option<(Batch, Vec<BakedTile>, Option<BakedAtlas>)>,
    stop: bool,
}

/// Handle to the `"Terra landscape"` thread and its request slot.
#[derive(Resource)]
struct TerrainWorker {
    mail: Arc<(Mutex<Work>, Condvar)>,
    quit: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TerrainWorker {
    /// Spawn the thread. It keeps the last `Landscape` and `BuildCache` so
    /// consecutive batches share reconstruction work; a `generation` change drops
    /// both, because `Generation` changes mean a different world or a reload.
    ///
    /// `parent` is fixed at startup; `ParentSource::Physical` is the explicitly
    /// diagnostic `--lab-raw-bed` configuration.
    fn start(parent: terra_landscape::ParentSource) -> Self {
        let mail = Arc::new((Mutex::new(Work::default()), Condvar::new()));
        let quit = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&mail);
        let stopping = Arc::clone(&quit);
        let join = thread::Builder::new()
            .name("Terra landscape".into())
            .spawn(move || {
                let mut landscape: Option<Landscape> = None;
                let mut generation = None;
                let mut cache = BuildCache::default();
                loop {
                    let (state, notify) = &*shared;
                    let mut state = notify
                        .wait_while(state.lock().unwrap(), |s| s.input.is_none() && !s.stop)
                        .unwrap();
                    if state.stop {
                        break;
                    }
                    let mut job = state.input.take().unwrap();
                    drop(state);
                    // `generation` changes on Generate/Load. Dropping the Landscape and
                    // cache here is also what makes a reload reuse nothing from the
                    // previous world even when its `world_id` is unchanged.
                    if generation != Some(job.generation) {
                        landscape = None;
                        cache = BuildCache::default();
                        generation = Some(job.generation);
                    }
                    let source = landscape.get_or_insert_with(|| {
                        Landscape::with_parent(Arc::clone(&job.snapshot), parent)
                    });
                    // The cut carries its own snapshot time; swapping it here is safe
                    // because every tile below is rebuilt or reused for this revision.
                    source.set_snapshot(Arc::clone(&job.snapshot));
                    let cancelled_flag = Arc::clone(&job.cancelled);
                    let cancelled = || {
                        stopping.load(Ordering::Acquire) || cancelled_flag.load(Ordering::Acquire)
                    };
                    let refine =
                        job.selection.is_some() || job.cut.iter().any(|p| p.key.level() > 0);
                    if refine {
                        // Root-only (Max/diagnostic) batches skip the cache entirely, so
                        // a coarse frame never evicts prepared refined geometry.
                        cache.scope(job.revisions);
                    }
                    if let Some(selection) = job.selection.take() {
                        let cut = cut::select(&selection.view, &selection.splits, |key| {
                            if cancelled() {
                                return Deviation {
                                    error_m: 0.0,
                                    shore_error_m: 0.0,
                                    min_radius_m: 1.0,
                                    max_radius_m: 1.0,
                                };
                            }
                            if cache.deviations.len() >= DEVIATION_ENTRIES {
                                cache.deviations.clear();
                            }
                            *cache
                                .deviations
                                .entry(key)
                                .or_insert_with(|| source.geometric_error(key))
                        });
                        job.cut_stats =
                            (cut.max_error_pixels, cut.budget_limited, cut.level_limited);
                        job.request = selection.requests(&cut.patches);
                        job.cut = cut.patches;
                    }
                    let ready = bake_tiles(&job, source, &mut cache, refine, &cancelled);
                    let atlas = job.atlas_size.and_then(|size| {
                        (!cancelled())
                            .then(|| {
                                orbital::bake(source, size, job.options.orbital_view, cancelled)
                            })
                            .flatten()
                    });
                    let atlas = atlas.map(|mut baked| {
                        if let Some(spec) = job.region_spec {
                            baked.region = orbital::bake_region(
                                source,
                                spec,
                                job.options.orbital_view,
                                cancelled,
                            );
                        }
                        baked
                    });
                    // Publish only a complete, uncancelled batch. A partial set would
                    // let `commit` drop resident tiles that have no replacement yet.
                    if !cancelled() && ready.len() == job.request.len() {
                        job.source = Some(source.clone());
                        job.cache_stats = (cache.bytes, cache.hits, cache.misses);
                        shared.0.lock().unwrap().output = Some((job, ready, atlas));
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

    /// Replace any pending input. The main world cancels the old batch first; this
    /// slot never queues more than one job.
    fn submit(&self, job: Batch) {
        let (state, notify) = &*self.mail;
        state.lock().unwrap().input = Some(job);
        notify.notify_one();
    }

    /// Take the finished batch, if the thread published one since the last poll.
    fn poll(&self) -> Option<(Batch, Vec<BakedTile>, Option<BakedAtlas>)> {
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

/// A resident tile: canonical data, its solid entity and optional water entity.
struct Entry {
    tile: Tile,
    solid: MeshEntry,
    water: Option<MeshEntry>,
    cover: Option<MeshEntry>,
}

/// One spawned mesh entity and its handle, so it can be reconfigured or despawned.
struct MeshEntry {
    entity: Entity,
    mesh: Handle<Mesh>,
}

/// Diagnostic layer markers for `--only-*` captures.
#[derive(Component)]
pub struct SolidLayer;
#[derive(Component)]
pub struct WaterLayer;
#[derive(Component)]
pub struct CoverLayer;

impl Entry {
    /// Despawn both entities. Commands apply at the end of the frame, so the old
    /// meshes remain drawable until then.
    fn discard(self, commands: &mut Commands) {
        commands.entity(self.solid.entity).despawn();
        if let Some(water) = self.water {
            commands.entity(water.entity).despawn();
        }
        if let Some(cover) = self.cover {
            commands.entity(cover.entity).despawn();
        }
    }
}

/// The committed cut: exactly what is drawn and the snapshot behind it.
///
/// `world` and `published_at` are the authoritative "displayed" values. `lookup`
/// maps a `TileKey` to its patch for point queries; `revision` is a publication
/// counter, not a revision key.
#[derive(Default)]
struct Displayed {
    generation: u64,
    world: Option<Arc<WorldSnapshot>>,
    source: Option<Landscape>,
    cut_stats: (f64, usize, usize),
    cache_stats: (usize, usize, usize),
    batch_ms: f64,
    published_at: Option<Instant>,
    revisions: Option<Revisions>,
    overlay: Overlay,
    atlas: Option<AtlasPublication>,
    mesh_set: u64,
    deepest: u8,
    revision: u64,
    entries: HashMap<Patch, Entry>,
    lookup: HashMap<TileKey, Patch>,
}

/// A spawned-but-hidden tile waiting for commit.
struct StagedTile {
    tile: Tile,
    solid: Option<MeshEntry>,
    water: Option<MeshEntry>,
    cover: Option<MeshEntry>,
    replace_water: bool,
    colors: TileColors,
}

/// Metrics for the atlas that was committed with a cut.
struct AtlasPublication {
    generation: u64,
    key: AppearanceKey,
    size: usize,
    bytes: usize,
    bake: Duration,
    upload: Duration,
    latency: Duration,
    region: Option<RegionPublication>,
}

/// Metrics and face-window metadata for the committed regional clipmap.
struct RegionPublication {
    meta: orbital::RegionMeta,
    size: usize,
    bytes: usize,
    bake: Duration,
    upload: Duration,
}

/// An atlas image added to assets and waiting for GPU residency.
struct StagedAtlas {
    handle: Handle<Image>,
    submitted: Instant,
    publication: AtlasPublication,
}

/// A regional clipmap image added to assets and waiting for GPU residency.
struct StagedRegion {
    handle: Handle<Image>,
    submitted: Instant,
}

/// In-progress staged upload: bounded draining of a finished batch.
struct Uploading {
    atlas: Option<StagedAtlas>,
    region: Option<StagedRegion>,
    batch: Batch,
    entries: Vec<StagedTile>,
    pending: VecDeque<BakedTile>,
    id: u64,
    mesh_bytes: usize,
}

/// Read-only view of the committed cut; the only terrain state other modules see.
///
/// Queries are deliberately split by authority:
///
/// * [`TerrainView::world`] / [`TerrainView::snapshot`] — the snapshot the cut was
///   built from. May be older than the simulation.
/// * [`TerrainView::patch_at`] / [`TerrainView::ground_at`] — geometry in the
///   drawn cut.
/// * [`TerrainView::canonical_ground_at`] / [`TerrainView::canonical_water_at`] —
///   reconstructed canonical surface, used for placement and collision.
/// * [`TerrainView::drawn_water_at`] — water actually drawn here, for picking.
///
/// The cut additionally holds `baking`/`uploading` state and cumulative counters
/// that only [`TerrainView::diagnostic`] reads.
/// One lab edge-patch diagnostic.
pub struct PatchProbe {
    pub level: u8,
    pub solid_triangles: usize,
    pub water_triangles: usize,
    pub has_water: bool,
    pub has_cover: bool,
}

#[derive(Resource, Default)]
pub struct TerrainView {
    active: Displayed,
    baking: Option<Batch>,
    uploading: Option<Uploading>,
    next_selection: Option<Instant>,
    last_view: Option<cut::View>,
    serial: u64,
    next_field_refresh: Option<Instant>,
    coarse_recovery: bool,
    geometry_builds: u64,
    water_builds: u64,
    color_updates: u64,
    atlas_uploads: u64,
    mesh_upload_bytes: usize,
}

impl TerrainView {
    /// Mesh sizes and entity presence for the patch covering a direction.
    ///
    /// Lab `--probe` diagnostics use this to see whether an edge patch carries a
    /// full solid mesh, a water mesh, and a cover entity.
    pub fn probe_patch(&self, p: DVec3) -> Option<PatchProbe> {
        let key = self.patch_at(p)?;
        let patch = self.active.lookup.get(&key)?;
        let entry = self.active.entries.get(patch)?;
        Some(PatchProbe {
            level: key.level(),
            solid_triangles: entry.tile.terrain.indices.len() / 3,
            water_triangles: entry.tile.water.indices.len() / 3,
            has_water: entry.water.is_some(),
            has_cover: entry.cover.is_some(),
        })
    }

    /// Number of resident tile entries in the committed cut.
    pub fn tiles(&self) -> usize {
        self.active.entries.len()
    }

    /// Snapshot the committed cut was built from (not necessarily the newest).
    pub fn world(&self) -> Option<&WorldSnapshot> {
        self.active.world.as_deref()
    }

    /// `Arc` clone of the cut's snapshot, for handing to a worker.
    pub fn snapshot(&self) -> Option<Arc<WorldSnapshot>> {
        self.active.world.clone()
    }

    /// Canonical landscape matching the cut's snapshot.
    pub fn landscape(&self) -> Option<&Landscape> {
        self.active.source.as_ref()
    }

    /// Monotonic commit counter, bumped on every successful commit.
    pub fn publication(&self) -> u64 {
        self.active.revision
    }

    /// Patch that may carry a plant block: only level `REGIONAL_DOMAIN_LEVEL` and
    /// finer, plus whether that patch has drawn water.
    pub fn plant_surface(&self, direction: DVec3) -> Option<(Patch, bool)> {
        let key = self.patch_at(direction)?;
        if key.level() < terra_landscape::REGIONAL_DOMAIN_LEVEL {
            return None;
        }
        let patch = self.active.lookup[&key];
        Some((patch, self.active.entries[&patch].water.is_some()))
    }

    /// Ground of the *drawn* cut at `direction`, walking up parents until a
    /// resident patch is found. Returns `None` when the coarsest match is still
    /// shallower than `minimum_level`.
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

    /// Canonical ground, gated by the drawn cut's level.
    ///
    /// The cut says whether this spot is refined enough to stand on; the returned
    /// point still comes from the reconstructed canonical surface, never from a
    /// potentially lagging tile.
    pub fn canonical_ground_at(&self, direction: DVec3, minimum_level: u8) -> Option<SurfacePoint> {
        // The active cut gates entry to ground mode while the local meshes upload.
        // Once ready, positions and slopes come from the committed reference field.
        (self.patch_at(direction)?.level() >= minimum_level)
            .then(|| self.active.source.as_ref().unwrap().ground_at(direction))
    }

    /// Ground suitable for placing a local prop: canonical, dry and refined enough.
    pub fn placement_ground_at(&self, direction: DVec3, minimum_level: u8) -> Option<SurfacePoint> {
        let ground = self.canonical_ground_at(direction, minimum_level)?;
        if self.drawn_water_at(direction).is_some() {
            return None;
        }
        Some(ground)
    }

    /// Water that is actually drawn at `direction`: a vertical hit test against the
    /// resident tile from 20 km above the datum. Differs from
    /// [`TerrainView::canonical_water_at`] while the cut lags or a water mesh is
    /// suspended, so use this for picking and canonical water for rules.
    pub fn drawn_water_at(&self, direction: DVec3) -> Option<SurfaceHit> {
        let patch = self.patch_at(direction)?;
        let entry = &self.active.entries[&self.active.lookup[&patch]];
        entry.water.as_ref()?;
        let reference = self.active.world.as_ref()?;
        let above = terra_core::PLANET_RADIUS_M + reference.sea_level_m + 20_000.0;
        entry
            .tile
            .hit(direction * above, -direction, 40_000.0)
            .filter(|hit| hit.is_water)
    }

    /// Canonical water sample for the cut's snapshot; ignores what is drawn.
    pub fn canonical_water_at(&self, direction: DVec3) -> Option<terra_landscape::WaterSample> {
        self.active.source.as_ref()?.water_at(direction)
    }

    /// Nearest ray hit across the whole resident cut. Used by picking, capture
    /// audit and `--stress-publication` settlement checks.
    pub fn hit(&self, origin: DVec3, direction: DVec3) -> Option<SurfaceHit> {
        let mut best: Option<SurfaceHit> = None;
        for entry in self.active.entries.values() {
            let far = best.map_or(f64::INFINITY, |hit| hit.distance_m);
            let hit = entry
                .tile
                .hit_surface(origin, direction, far, entry.water.is_some());
            if let Some(hit) = hit {
                best = Some(hit);
            }
        }
        best
    }

    /// Deepest resident patch containing `direction`.
    pub fn patch_at(&self, p: DVec3) -> Option<TileKey> {
        let mut key = TileKey::at(p, terra_landscape::MAX_LEVEL);
        loop {
            if self.active.lookup.contains_key(&key) {
                return Some(key);
            }
            key = key.parent()?;
        }
    }

    /// Revision keys the committed cut was built from.
    pub fn revisions(&self) -> Option<Revisions> {
        self.active.revisions
    }

    /// Overlay the committed cut is painted with.
    pub fn overlay(&self) -> Overlay {
        self.active.overlay
    }

    /// Deepest resident patch level in the committed cut.
    pub fn deepest_level(&self) -> Option<u8> {
        self.world().map(|_| self.active.deepest)
    }

    /// Regional clipmap metadata, if one is committed.
    pub fn region_meta(&self) -> Option<orbital::RegionMeta> {
        self.active
            .atlas
            .as_ref()
            .filter(|atlas| atlas.size == orbital::REFINED)
            .and_then(|atlas| atlas.region.as_ref().map(|region| region.meta))
    }

    /// Orbital atlas face size in texels, if an atlas is committed.
    pub fn orbital_size(&self) -> Option<usize> {
        self.active.atlas.as_ref().map(|a| a.size)
    }

    /// When the simulation published the cut's snapshot; the sample replay uses for
    /// "age since publication".
    pub fn published_at(&self) -> Option<Instant> {
        self.active.published_at
    }

    /// One-line machine-readable state used by `--audit`, replay and benchmarks.
    ///
    /// Timings here are wall-clock CPU/batch durations, never GPU pass times, and
    /// `commit` is the publication counter rather than a revision key.
    pub fn diagnostic(&self) -> String {
        let queued = self
            .baking
            .as_ref()
            .or(self.uploading.as_ref().map(|upload| &upload.batch));
        let requested = queued.map_or(0, |batch| batch.request.len());
        let time = self.world().map(|world| world.time.elapsed_millis());
        let orbital = self.active.atlas.as_ref().map(|a| {
            (
                a.size,
                a.bytes,
                a.bake.as_secs_f64() * 1000.0,
                a.upload.as_secs_f64() * 1000.0,
                a.latency.as_secs_f64() * 1000.0,
            )
        });
        let region = self
            .active
            .atlas
            .as_ref()
            .filter(|a| a.size == orbital::REFINED)
            .and_then(|a| a.region.as_ref())
            .map(|r| {
                (
                    r.size,
                    r.bytes,
                    r.bake.as_secs_f64() * 1000.0,
                    r.upload.as_secs_f64() * 1000.0,
                )
            });
        let mut counts = [0; 4];
        for entry in self.active.entries.values() {
            counts[0] += entry.tile.terrain.position.len();
            counts[1] += entry.tile.terrain.indices.len() / 3;
            if entry.water.is_some() {
                counts[2] += entry.tile.water.position.len();
                counts[3] += entry.tile.water.indices.len() / 3;
            }
        }
        format!(
            "commit={} generation={} time_ms={time:?} revisions={:?} overlay={:?} resident={} max_level={} solid_mesh_set={:016x} pending={requested} baking={} uploading={} pending_revisions={:?} solid_builds={} water_builds={} recolors={} atlas_uploads={} orbital_size_bytes_bake_upload_latency_ms={orbital:?} region_size_bytes_bake_upload_ms={region:?} lod_px_budget_level={:?} prepared_bytes_hits_misses={:?} batch_ms={:.2} solid_water_vertices_triangles={counts:?} initial_mesh_upload_bytes={}",
            self.active.revision,
            self.active.generation,
            self.active.revisions,
            self.active.overlay,
            self.tiles(),
            self.active.deepest,
            self.active.mesh_set,
            self.baking.is_some(),
            self.uploading.is_some(),
            queued.map(|batch| batch.revisions),
            self.geometry_builds,
            self.water_builds,
            self.color_updates,
            self.atlas_uploads,
            self.active.cut_stats,
            self.active.cache_stats,
            self.active.batch_ms,
            self.mesh_upload_bytes,
        )
    }

    /// True while a batch is baking or uploading; replay uses it as the
    /// "cut has settled" gate.
    pub fn busy(&self) -> bool {
        self.baking.is_some() || self.uploading.is_some()
    }
}

/// Convert reconstructed geometry to a Bevy mesh, keeping it in both worlds so a
/// recolour does not re-upload positions.
fn to_mesh(geometry: &Geometry, colors: Vec<[f32; 4]>) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, geometry.position.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, geometry.normal.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(geometry.indices.clone()))
}

/// Duplicate solid geometry with snow/ice coverage in vertex alpha. It shares
/// positions/indices with the cut, so the overlay is seam-safe by construction.
fn to_cover_mesh(geometry: &Geometry, cover: &[f32]) -> Mesh {
    let colors: Vec<[f32; 4]> = cover.iter().map(|&a| [1.0, 1.0, 1.0, a]).collect();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, geometry.position.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, geometry.normal.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(geometry.indices.clone()))
}

fn set_material_detail(mesh: &mut Mesh, channels: [Vec<[f32; 2]>; 2]) {
    // These meshes have no texture UVs. The two standard UV interpolators
    // carry ecological cover fractions and sample spacing to the terrain extension.
    for (attribute, values) in [Mesh::ATTRIBUTE_UV_0, Mesh::ATTRIBUTE_UV_1]
        .into_iter()
        .zip(channels)
    {
        if values.is_empty() {
            mesh.remove_attribute(attribute);
        } else {
            mesh.insert_attribute(attribute, values);
        }
    }
}

/// The main-world resources `update_terrain` needs beyond its own state.
#[derive(bevy::ecs::system::SystemParam)]
pub struct TerrainResources<'w> {
    uploads: Res<'w, Uploads>,
    worker: Res<'w, TerrainWorker>,
    materials: Res<'w, Materials>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    natural: ResMut<'w, Assets<TerrainMaterial>>,
}

/// Field-only refresh when no refined atlas is live.
const FIELD_REFRESH: Duration = Duration::from_millis(500);
/// Slower field refresh while a refined atlas exists and the world is running;
/// a full atlas rebake is much more expensive than a vertex recolour.
const LIVE_REFINED_REFRESH: Duration = Duration::from_millis(1250);
/// A batch that has not finished by this deadline is cancelled; the previous cut
/// stays and `coarse_recovery` forces a root-only rebuild.
///
/// Raised from 5 s for P0: the settled 10 km flight cut (~2,800 patches) takes
/// ~17 s and the 290 km cut ~33–40 s, so 5 s cancelled every batch and the cut
/// never settled. 80 s still bounds a stuck batch and covers a loaded 40 s
/// build; settled field refreshes reuse resident tiles and finish in well under
/// a second. Raised to 120 s so a level-11 mid-orbit coastline (~6,500 tiles)
/// can finish instead of falling back to roots; the previous cut stays live
/// until it does.
const BATCH_DEADLINE: Duration = Duration::from_secs(120);

/// Close camera poses share a cut. Compare with the submitted pose so many
/// small moves eventually trigger a refresh.
fn similar_view(old: cut::View, new: cut::View, clearance_m: f64) -> bool {
    old.eye_m.distance(new.eye_m) < (0.45 + clearance_m * 0.002)
        && old.forward.dot(new.forward) > 0.9995
        && old.maximum_level == new.maximum_level
        && old.budget == new.budget
        && old.focal_pixels == new.focal_pixels
        && old.half_angle == new.half_angle
        && old.refine_at.map(|(_, level)| level) == new.refine_at.map(|(_, level)| level)
}

/// Abandon a slow cut after departing its region or entering landing range.
/// A short transit batch can finish while travelling so motion keeps publishing.
fn superseded_view(batch: &Batch, current: cut::View, clearance_m: f64) -> bool {
    let Some(selection) = &batch.selection else {
        return false;
    };
    obsolete_flight_target(selection.view, current, clearance_m)
}

fn obsolete_flight_target(requested: cut::View, current: cut::View, clearance_m: f64) -> bool {
    let landing = |view: cut::View| {
        view.refine_at
            .is_some_and(|(_, level)| level >= crate::camera::GROUND_READY_LEVEL)
    };
    // Never cancel a vertical approach just because its eye moved. Abandon
    // the prediction if the pilot diverts beyond its local neighbourhood,
    // or climbs back out of a low-altitude cut at transit speed.
    let diverted = landing(requested)
        && requested
            .eye_m
            .normalize()
            .distance(current.eye_m.normalize())
            * terra_core::PLANET_RADIUS_M
            > 120.0;
    let climbing = current.budget <= 700
        && clearance_m > 30_000.0
        && current.eye_m.length() - requested.eye_m.length() > 0.8 * clearance_m;
    diverted
        || climbing
        || (landing(current) && !landing(requested))
        || (requested.budget > 900
            && current.budget <= 700
            && requested.eye_m.distance(current.eye_m) > (120.0_f64).max(0.16 * clearance_m))
}

/// Drive the display cut: cancel stale work, drain staging, commit when resident,
/// and at most every 90 ms start the next selection.
///
/// This is the only system that advances terrain state. It never blocks on the
/// worker: selection is skipped while `busy()` or inside the 90 ms gate, and an
/// upload is committed a frame after it becomes resident.
pub fn update_terrain(
    mut commands: Commands,
    atlas: Res<Atlas>,
    camera: Res<CameraRig>,
    origin: Res<Origin>,
    options: Res<crate::RenderOptions>,
    mut terrain: ResMut<TerrainView>,
    mut resources: TerrainResources,
) {
    // A lab stage can inject its own (snapshot, revisions) pair and bypass the
    // worker cadence; otherwise the cut follows the last simulation publication.
    let source = atlas.lab_publication.as_ref().map_or(
        atlas.latest.snapshot.as_ref().zip(atlas.latest.revisions),
        |(world, revisions)| Some((world, *revisions)),
    );
    let Some((world, revisions)) = source else {
        return;
    };
    let overlay = atlas.overlay;
    let generation = atlas.latest.generation;
    let draining = atlas.latest.speed == Speed::Max;
    let now = Instant::now();
    let requested_view = camera.terrain_view();
    // `relevant` is the cancel test: same world, same generation, same overlay, and
    // at Max only a root-only batch is still wanted.
    let relevant = |batch: &Batch| {
        batch.generation == generation
            && batch.snapshot.world_id == world.world_id
            && batch.overlay == overlay
            && !superseded_view(batch, requested_view, camera.altitude_m)
            && (!draining
                || (batch.selection.is_none()
                    && !matches!(batch.atlas_size, Some(orbital::REFINED | orbital::LARGE))
                    && !batch.cut.is_empty()
                    && batch.cut.iter().all(|p| p.key.level() == 0)))
    };
    if let Some(baking) = &terrain.baking {
        let expired = now.duration_since(baking.submitted) > BATCH_DEADLINE;
        if expired || !relevant(baking) {
            baking.cancelled.store(true, Ordering::Release);
            // A deadline expiry means the refined cut could not finish in time; fall
            // back to roots rather than paying the same cost again.
            terrain.coarse_recovery |= expired;
            terrain.baking = None;
            terrain.last_view = None;
        }
    }
    let view = &mut *terrain;
    if let Some(uploading) = &mut view.uploading {
        let expired = now.duration_since(uploading.batch.submitted) > BATCH_DEADLINE;
        let still_relevant = relevant(&uploading.batch) && !expired;
        if still_relevant && !uploading.pending.is_empty() {
            stage_tiles(
                &mut commands,
                &mut resources,
                origin.0,
                &view.active,
                uploading,
            );
        }
        // Residency is a render-world fact, so it is polled, never assumed: the id
        // check rejects a stale readiness flag from an earlier batch.
        let ready = {
            let state = resources.uploads.0.lock().unwrap();
            uploading.pending.is_empty() && state.id == uploading.id && state.ready
        };
        if (ready || !still_relevant)
            && let Some(uploading) = terrain.uploading.take()
        {
            if still_relevant {
                commit(&mut commands, &mut resources, &mut terrain, uploading);
            } else {
                // Abandoned upload: despawn the hidden entities and keep the old cut.
                terrain.coarse_recovery |= expired;
                terrain.last_view = None;
                for entry in uploading.entries {
                    for mesh in entry.solid.into_iter().chain(entry.water) {
                        commands.entity(mesh.entity).despawn();
                    }
                }
            }
        }
    }

    if let Some((batch, tiles, baked_atlas)) = resources.worker.poll() {
        // Pointer equality proves this result belongs to the batch still recorded as
        // baking; a result from a cancelled batch is dropped.
        let matched = terrain
            .baking
            .as_ref()
            .is_some_and(|baking| Arc::ptr_eq(&batch.cancelled, &baking.cancelled));
        if matched {
            terrain.baking = None;
            if relevant(&batch) {
                // Nothing to upload and the cut already has this many entries: this
                // was a metadata-only refresh, so record stats without a commit.
                if tiles.is_empty()
                    && baked_atlas.is_none()
                    && batch.cut.len() == terrain.active.entries.len()
                {
                    terrain.active.cut_stats = batch.cut_stats;
                    terrain.active.cache_stats = batch.cache_stats;
                } else {
                    terrain.serial += 1;
                    terrain.uploading = Some(stage(
                        &mut resources,
                        batch,
                        tiles,
                        baked_atlas,
                        terrain.serial,
                    ));
                }
            }
        }
    }
    // One selection at a time, at most every ~90 ms. This is the cadence knob that
    // keeps camera motion from queueing work the worker can never finish.
    if terrain.busy() || terrain.next_selection.is_some_and(|next| now < next) {
        return;
    }
    terrain.next_selection = Some(now + Duration::from_millis(90));

    let active_keys = terrain
        .active
        .revisions
        .filter(|_| terrain.active.generation == generation);
    let new_bed = active_keys.is_none_or(|keys| keys.solid.bed != revisions.solid.bed);
    let overlay_changed = overlay != terrain.active.overlay;
    let emergency_coarse = std::mem::take(&mut terrain.coarse_recovery);
    // `refresh` decides whether this batch carries the newest snapshot. A field-only
    // refresh still keeps `active.world` until the commit, so the drawn cut never
    // claims a time it has not built.
    let refresh = draining
        || new_bed
        || overlay_changed
        || emergency_coarse
        || terrain.next_field_refresh.is_none_or(|next| now >= next);
    let (snapshot, keys, published_at) = if refresh {
        let published = if atlas.lab_publication.is_some() {
            now
        } else {
            atlas.latest.published_at.unwrap_or(now)
        };
        (Arc::clone(world), revisions, published)
    } else {
        (
            Arc::clone(terrain.active.world.as_ref().unwrap()),
            active_keys.unwrap(),
            terrain.active.published_at.unwrap_or(now),
        )
    };
    // Max, a new bed and emergency recovery all collapse to six roots. An overlay
    // change instead repaints exactly the resident patches, so the cut does not move.
    let cut = if draining || new_bed || emergency_coarse || options.orbital_roots {
        Face::ALL
            .into_iter()
            .map(|face| Patch::unstitched(TileKey::root(face)))
            .collect()
    } else if overlay_changed {
        let mut patches: Vec<_> = terrain.active.entries.keys().copied().collect();
        patches.sort_unstable();
        patches
    } else {
        Vec::new()
    };
    let solid_matches = active_keys.is_some_and(|active| active.solid == keys.solid);
    let water_matches = active_keys.is_some_and(|active| active.water == keys.water);
    let color_matches =
        !overlay_changed && active_keys.is_some_and(|active| active.appearance == keys.appearance);
    let selection = if cut.is_empty() {
        let view = requested_view;
        if terrain
            .last_view
            .is_some_and(|last| similar_view(last, view, camera.altitude_m))
            && active_keys == Some(keys)
        {
            return;
        }
        terrain.last_view = Some(view);
        // Previous splits are offered back to the cut selector so refinement can
        // settle instead of flickering between levels.
        let active = terrain
            .active
            .entries
            .iter()
            .map(|(&patch, entry)| (patch, entry.tile.clone()))
            .collect();
        let mut splits = BTreeSet::new();
        if solid_matches {
            for &leaf in terrain.active.lookup.keys() {
                let mut parent = leaf.parent();
                while let Some(key) = parent {
                    if !splits.insert(key) {
                        break;
                    }
                    parent = key.parent();
                }
            }
        }
        Some(Arc::new(Selection {
            view,
            splits,
            active,
            solid_matches,
            water_matches,
            color_matches,
        }))
    } else {
        terrain.last_view = None;
        None
    };
    let request: Vec<_> = cut
        .iter()
        .filter_map(|&patch| {
            let existing = terrain.active.entries.get(&patch);
            if solid_matches && water_matches && color_matches && existing.is_some() {
                return None;
            }
            Some(TileRequest {
                patch,
                reusable: existing
                    .filter(|_| solid_matches)
                    .map(|entry| entry.tile.clone()),
                refresh_water: !water_matches,
                recolor_solid: !color_matches,
                overlay_changed,
            })
        })
        .collect();

    // A refined atlas is only worth baking on top of an atlas with the same bed; a
    // new bed, Max or emergency recovery gets the coarse one first, then refines.
    let active_atlas = terrain
        .active
        .atlas
        .as_ref()
        .filter(|a| a.generation == generation);
    let atlas_size = if overlay == Overlay::Natural && !options.nearest {
        let had_compatible_bed = active_atlas.is_some_and(|a| a.key.solid.bed == keys.solid.bed);
        let size = if draining || emergency_coarse || !had_compatible_bed {
            orbital::COARSE
        } else if active_atlas.is_some_and(|a| a.size == orbital::LARGE)
            || (camera.viewport.y >= 2000.0
                && requested_view.budget > 900
                && (500_000.0..5_000_000.0).contains(&camera.altitude_m))
        {
            orbital::LARGE
        } else {
            orbital::REFINED
        };
        (!active_atlas.is_some_and(|a| a.key == keys.appearance && a.size == size)).then_some(size)
    } else {
        None
    };
    if selection.is_none()
        && atlas_size.is_none()
        && request.is_empty()
        && cut.len() == terrain.active.entries.len()
    {
        return;
    }
    if refresh && active_keys != Some(keys) {
        // Back off the field cadence while a refined atlas is live and the world is
        // running: every refresh can recolour vertices and rebake that atlas.
        let cadence = if matches!(atlas_size, Some(orbital::REFINED | orbital::LARGE))
            && atlas.latest.speed != Speed::Paused
        {
            LIVE_REFINED_REFRESH
        } else {
            FIELD_REFRESH
        };
        terrain.next_field_refresh = Some(now + cadence);
    }
    let batch = Batch {
        generation,
        snapshot,
        revisions: keys,
        overlay,
        options: *options,
        cut,
        selection,
        cut_stats: (0.0, 0, 0),
        cache_stats: (0, 0, 0),
        source: None,
        request,
        atlas_size,
        region_spec: atlas_size
            .map(|_| orbital::RegionSpec::for_view(camera.eye_m, camera.altitude_m)),
        submitted: now,
        published_at,
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    if batch.selection.is_none() && batch.request.is_empty() && batch.atlas_size.is_none() {
        // Pure bookkeeping: no worker round trip, commit immediately.
        commit(
            &mut commands,
            &mut resources,
            &mut terrain,
            Uploading {
                batch,
                atlas: None,
                region: None,
                entries: Vec::new(),
                pending: VecDeque::new(),
                id: 0,
                mesh_bytes: 0,
            },
        );
    } else {
        terrain.baking = Some(batch.clone());
        resources.worker.submit(batch);
    }
}

/// Make a fully resident upload the committed cut.
///
/// Only called once staging is complete and every asset is GPU-resident (or for a
/// metadata-only batch with nothing to upload). The visible cut therefore switches
/// in one step: new solid entities are un-hidden, replacements remove the old entry,
/// and patches outside the new cut are despawned. `active.world` is set last, so the
/// cut's reported snapshot and its geometry always belong together.
fn commit(
    commands: &mut Commands,
    resources: &mut TerrainResources,
    terrain: &mut TerrainView,
    uploading: Uploading,
) {
    terrain.mesh_upload_bytes += uploading.mesh_bytes;
    let active = &mut terrain.active;
    // Swap the atlas into both natural materials before anything becomes visible, so
    // the first drawn frame already samples the new bake.
    if let Some(mut atlas) = uploading.atlas {
        let region = uploading.region.as_ref();
        for handle in [
            &resources.materials.natural_solid,
            &resources.materials.natural_water,
        ] {
            let mut material = resources.natural.get_mut(handle).unwrap();
            material.extension.atlas = Some(atlas.handle.clone());
            material.extension.region = region.map(|staged| staged.handle.clone());
        }
        atlas.publication.upload = atlas.submitted.elapsed();
        atlas.publication.latency = uploading.batch.submitted.elapsed();
        if let Some(region) = region
            && let Some(publication) = &mut atlas.publication.region
        {
            publication.upload = region.submitted.elapsed();
        }
        // Mesh-only commits leave both image bindings and their metadata intact.
        active.atlas = Some(atlas.publication);
        terrain.atlas_uploads += 1;
    }
    // Drop resident tiles that left the cut. The staged replacements are still
    // hidden at this point, so this is the only moment the patch set can shrink.
    let keep: HashSet<_> = uploading.batch.cut.iter().copied().collect();
    active.entries.retain(|patch, entry| {
        if keep.contains(patch) {
            true
        } else {
            commands.entity(entry.solid.entity).despawn();
            if let Some(water) = &entry.water {
                commands.entity(water.entity).despawn();
            }
            false
        }
    });
    for staged in uploading.entries {
        let patch = staged.tile.patch;
        if let Some(solid) = staged.solid {
            // New solid geometry: make it visible in the same command batch that
            // removes the old entry, so no frame shows both or neither.
            terrain.geometry_builds += 1;
            if let Some(old) = active.entries.remove(&patch) {
                old.discard(commands);
            }
            configure_solid(
                commands,
                solid.entity,
                &uploading.batch,
                &resources.materials,
            );
            commands.entity(solid.entity).insert(Visibility::Visible);
            if let Some(water) = &staged.water {
                commands.entity(water.entity).insert(Visibility::Visible);
                terrain.water_builds += 1;
            }
            if let Some(cover) = &staged.cover {
                commands.entity(cover.entity).insert((
                    MeshMaterial3d(resources.materials.cover.clone()),
                    bevy::light::NotShadowCaster,
                    Visibility::Visible,
                    CoverLayer,
                ));
            }
            active.entries.insert(
                patch,
                Entry {
                    tile: staged.tile,
                    solid,
                    water: staged.water,
                    cover: staged.cover,
                },
            );
        } else {
            // Reused solid entity: only attributes, water or material change here.
            let entry = active.entries.get_mut(&patch).unwrap();
            entry.tile = staged.tile;
            if let Some(old) = entry.cover.take() {
                commands.entity(old.entity).despawn();
            }
            entry.cover = staged.cover;
            if let Some(cover) = &entry.cover {
                commands.entity(cover.entity).insert((
                    MeshMaterial3d(resources.materials.cover.clone()),
                    bevy::light::NotShadowCaster,
                    Visibility::Visible,
                    CoverLayer,
                ));
            }
            if active.overlay != uploading.batch.overlay {
                configure_solid(
                    commands,
                    entry.solid.entity,
                    &uploading.batch,
                    &resources.materials,
                );
            }
            if active.overlay != uploading.batch.overlay
                && let Some(water) = &entry.water
            {
                configure_water(
                    commands,
                    water.entity,
                    &uploading.batch,
                    &resources.materials,
                );
            }
            if !staged.colors.terrain.is_empty() {
                let mut mesh = resources
                    .meshes
                    .get_mut(&entry.solid.mesh)
                    .expect("resident solid mesh");
                mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, staged.colors.terrain);
                set_material_detail(&mut mesh, staged.colors.material_detail);
                terrain.color_updates += 1;
            }
            if staged.replace_water {
                if let Some(old) = entry.water.take() {
                    commands.entity(old.entity).despawn();
                }
                if let Some(water) = &staged.water {
                    commands.entity(water.entity).insert(Visibility::Visible);
                }
                entry.water = staged.water;
                terrain.water_builds += 1;
            } else if let Some(water) = &entry.water
                && !staged.colors.water.is_empty()
            {
                resources
                    .meshes
                    .get_mut(&water.mesh)
                    .expect("resident water mesh")
                    .insert_attribute(Mesh::ATTRIBUTE_COLOR, staged.colors.water);
            }
        }
    }
    active.lookup = active
        .entries
        .keys()
        .map(|&patch| (patch.key, patch))
        .collect();
    // `mesh_set` is a cheap XOR fingerprint of (patch, mesh id) used by diagnostics
    // and stress checks to tell "same cut, new snapshot" from a geometry change.
    use std::hash::{DefaultHasher, Hash, Hasher};
    active.mesh_set = 0;
    active.deepest = 0;
    for (&patch, entry) in &active.entries {
        let mut hasher = DefaultHasher::new();
        patch.hash(&mut hasher);
        entry.solid.mesh.id().hash(&mut hasher);
        active.mesh_set ^= hasher.finish();
        active.deepest = active.deepest.max(patch.key.level());
    }
    // Publish the metadata last: revision counter, snapshot and its publication
    // instant must describe exactly the geometry committed above.
    active.revision += 1;
    active.generation = uploading.batch.generation;
    active.published_at = Some(uploading.batch.published_at);
    active.world = Some(uploading.batch.snapshot);
    if let Some(source) = uploading.batch.source {
        active.source = Some(source);
    }
    active.cut_stats = uploading.batch.cut_stats;
    active.cache_stats = uploading.batch.cache_stats;
    active.revisions = Some(uploading.batch.revisions);
    active.overlay = uploading.batch.overlay;
    active.batch_ms = uploading.batch.submitted.elapsed().as_secs_f64() * 1000.0;
}

/// Per-frame upload budget. Bounds the main-thread hitch of creating GPU meshes,
/// so a large cut trickles in over several frames instead of stalling one.
const STAGE_BYTES_PER_FRAME: usize = 4 * 1024 * 1024;
const STAGE_TILES_PER_FRAME: usize = 32;

/// Move at most one frame's worth of baked tiles from the queue to hidden entities.
///
/// Charges each tile's buffer plus colour/detail attribute size against the byte
/// budget; the first tile of a frame is always taken so a single oversized patch
/// cannot deadlock the upload. Entities are spawned at `origin_m - origin` and stay
/// `Visibility::Hidden` until `commit`.
fn stage_tiles(
    commands: &mut Commands,
    resources: &mut TerrainResources,
    origin: DVec3,
    active: &Displayed,
    uploading: &mut Uploading,
) {
    let batch = &uploading.batch;
    let mut meshes = Vec::new();
    let mut bytes = 0;
    for _ in 0..STAGE_TILES_PER_FRAME {
        let Some(next) = uploading.pending.front() else {
            break;
        };
        let charge = next.tile.buffer_bytes()
            + (next.colors.terrain.len() + next.colors.water.len())
                * std::mem::size_of::<[f32; 4]>()
            + next
                .colors
                .material_detail
                .iter()
                .map(|channel| channel.len())
                .sum::<usize>()
                * std::mem::size_of::<[f32; 2]>();
        if bytes > 0 && bytes + charge > STAGE_BYTES_PER_FRAME {
            break;
        }
        bytes += charge;
        let BakedTile { tile, mut colors } = uploading.pending.pop_front().unwrap();
        // Arc pointer equality decides whether the mesh data actually changed; reused
        // geometry keeps its entity and only updates attributes at commit.
        let current = active.entries.get(&tile.patch);
        let replace_solid =
            current.is_none_or(|entry| !Arc::ptr_eq(&entry.tile.terrain, &tile.terrain));
        let replace_water =
            current.is_none_or(|entry| !Arc::ptr_eq(&entry.tile.water, &tile.water));
        let translate = Transform::from_translation((tile.origin_m - origin).as_vec3());
        let mut spawn = |mesh: Mesh| {
            uploading.mesh_bytes += mesh.get_vertex_buffer_size()
                + mesh
                    .indices()
                    .map_or(0, |indices| indices.len() * std::mem::size_of::<u32>());

            let mesh = resources.meshes.add(mesh);
            meshes.push(mesh.id());
            let entity = commands
                .spawn((
                    Mesh3d(mesh.clone()),
                    translate,
                    PlanetPosition(tile.origin_m),
                    Visibility::Hidden,
                    SolidLayer,
                ))
                .id();
            MeshEntry { entity, mesh }
        };
        let solid = replace_solid.then(|| {
            let mut mesh = to_mesh(&tile.terrain, std::mem::take(&mut colors.terrain));
            set_material_detail(&mut mesh, std::mem::take(&mut colors.material_detail));
            spawn(mesh)
        });
        let water = (replace_water && batch.options.water && !tile.water.indices.is_empty())
            .then(|| spawn(to_mesh(&tile.water, std::mem::take(&mut colors.water))));
        let cover = (batch.overlay == Overlay::Natural
            && !batch.options.nearest
            && tile.patch.key.level() >= 7
            && colors.cover.iter().any(|&value| value > 0.02))
        .then(|| spawn(to_cover_mesh(&tile.terrain, &colors.cover)));
        if let Some(solid) = &solid {
            configure_solid(commands, solid.entity, batch, &resources.materials);
        }
        if let Some(water) = &water {
            commands
                .entity(water.entity)
                .insert((bevy::light::NotShadowCaster, WaterLayer));
            configure_water(commands, water.entity, batch, &resources.materials);
        }
        uploading.entries.push(StagedTile {
            tile,
            solid,
            water,
            cover,
            replace_water,
            colors,
        });
    }
    // Reset readiness each frame: the render world must re-report that it has
    // resolved every mesh added above before the batch may commit.
    let mut status = resources.uploads.0.lock().unwrap();
    status.meshes.extend(meshes);
    status.ready = false;
}

/// Begin an upload for a finished batch, taking ownership of its atlas image.
///
/// A fresh `UploadStatus` with a new id invalidates any still-pending readiness
/// from the previous batch.
fn stage(
    resources: &mut TerrainResources,
    batch: Batch,
    tiles: Vec<BakedTile>,
    baked_atlas: Option<BakedAtlas>,
    id: u64,
) -> Uploading {
    let (atlas, region) = match baked_atlas {
        None => (None, None),
        Some(BakedAtlas {
            size,
            bytes,
            duration,
            image,
            region,
        }) => {
            let region_meta = region.as_ref().map(|region| {
                let meta = region.meta();
                RegionPublication {
                    meta,
                    size: region.size,
                    bytes: region.bytes,
                    bake: region.duration,
                    upload: Duration::ZERO,
                }
            });
            let atlas = StagedAtlas {
                handle: resources.images.add(image),
                submitted: Instant::now(),
                publication: AtlasPublication {
                    generation: batch.generation,
                    key: batch.revisions.appearance,
                    size,
                    bytes,
                    bake: duration,
                    upload: Duration::ZERO,
                    latency: Duration::ZERO,
                    region: region_meta,
                },
            };
            let region = region.map(|region| StagedRegion {
                handle: resources.images.add(region.image),
                submitted: Instant::now(),
            });
            (Some(atlas), region)
        }
    };
    *resources.uploads.0.lock().unwrap() = UploadStatus {
        id,
        meshes: Vec::new(),
        atlas: atlas.as_ref().map(|a| a.handle.id()),
        region: region.as_ref().map(|r| r.handle.id()),
        ready: false,
    };
    Uploading {
        batch,
        atlas,
        region,
        entries: Vec::with_capacity(tiles.len()),
        pending: tiles.into(),
        id,
        mesh_bytes: 0,
    }
}

/// Pick the solid material set for a tile: the `GroundSurface` extension in natural
/// (non-nearest) view, otherwise a plain standard material. Diagnostic overlays also
/// stop casting shadows, because their colour is not a surface property.
fn configure_solid(commands: &mut Commands, entity: Entity, batch: &Batch, materials: &Materials) {
    let mut entity = commands.entity(entity);
    let natural = batch.overlay == Overlay::Natural;
    if natural && !batch.options.nearest {
        entity
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert(MeshMaterial3d(materials.natural_solid.clone()));
    } else {
        entity
            .remove::<MeshMaterial3d<TerrainMaterial>>()
            .insert(MeshMaterial3d(materials.solid.clone()));
    }
    if natural {
        entity.remove::<bevy::light::NotShadowCaster>();
    } else {
        entity.insert(bevy::light::NotShadowCaster);
    }
}

/// Same material choice for a water mesh; water colour still comes from vertex
/// colours, never from the atlas.
fn configure_water(commands: &mut Commands, entity: Entity, batch: &Batch, materials: &Materials) {
    let mut entity = commands.entity(entity);
    if batch.overlay == Overlay::Natural && !batch.options.nearest {
        entity
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert(MeshMaterial3d(materials.natural_water.clone()));
    } else {
        entity
            .remove::<MeshMaterial3d<TerrainMaterial>>()
            .insert(MeshMaterial3d(materials.water.clone()));
    }
}

/// Retranslate every `PlanetPosition` entity after a rebase.
///
/// Runs after `camera::update` in the frame chain, so the camera and the world use
/// the same [`Origin`] within a frame. `Camera3d` is excluded because camera entities
/// (player and photo) own their transforms: the player's is written by
/// `camera::update`, the photo camera re-derives its own from its absolute eye.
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

#[cfg(test)]
mod tests {
    use super::*;
    use terra_core::{
        PLANET_RADIUS_M,
        simulation::{Simulation, WorldSettings},
    };

    #[test]
    fn a_dive_keeps_its_target_until_diversion_or_departure() {
        let mut dive = CameraRig::default().terrain_view();
        dive.eye_m = DVec3::X * (PLANET_RADIUS_M + 500_000.0);
        dive.refine_at = Some((DVec3::X, crate::camera::GROUND_READY_LEVEL));
        dive.budget = 460;
        let mut low = dive;
        low.eye_m = DVec3::X * (PLANET_RADIUS_M + 50.0);
        assert!(!obsolete_flight_target(dive, low, 50.0));
        low.eye_m.y = 300.0;
        assert!(obsolete_flight_target(dive, low, 50.0));
        let mut departure = dive;
        departure.refine_at = None;
        departure.budget = 700;
        assert!(obsolete_flight_target(low, departure, 500_000.0));
        assert!(obsolete_flight_target(departure, dive, 500_000.0));
    }

    #[test]
    fn concurrent_tiles_keep_request_order_and_cancel_without_cache_changes() {
        let snapshot = Arc::new(
            Simulation::new(WorldSettings {
                frequency: 2,
                ..default()
            })
            .unwrap()
            .snapshot(),
        );
        let source = Landscape::new(Arc::clone(&snapshot));
        let request = Face::ALL
            .into_iter()
            .flat_map(|face| TileKey::root(face).children())
            .flat_map(TileKey::children)
            .take(37)
            .map(|key| TileRequest {
                patch: Patch::unstitched(key),
                reusable: None,
                refresh_water: true,
                recolor_solid: true,
                overlay_changed: false,
            })
            .collect();
        let batch = Batch {
            generation: 0,
            revisions: Revisions::of(&snapshot),
            snapshot,
            overlay: Overlay::Natural,
            options: crate::RenderOptions::parse(&crate::Args::default()),
            cut: Vec::new(),
            selection: None,
            cut_stats: (0.0, 0, 0),
            cache_stats: (0, 0, 0),
            source: None,
            request,
            atlas_size: None,
            region_spec: None,
            submitted: Instant::now(),
            published_at: Instant::now(),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let mut cache = BuildCache::default();
        cache.scope(batch.revisions);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let cancelled = || calls.fetch_add(1, Ordering::Relaxed) >= 3;
        assert!(bake_tiles(&batch, &source, &mut cache, true, &cancelled).is_empty());
        assert_eq!((cache.bytes, cache.clock), (0, 0));
        let serial = bake_tiles(&batch, &source, &mut cache, false, &|| false);
        for _ in 0..2 {
            let baked = bake_tiles(&batch, &source, &mut cache, true, &|| false);
            assert_eq!(baked.len(), 37);
            for (a, b) in baked.iter().zip(&serial) {
                assert_eq!(a.tile.patch, b.tile.patch);
                assert_eq!(a.tile.terrain.position, b.tile.terrain.position);
                assert_eq!(a.tile.terrain.normal, b.tile.terrain.normal);
                assert_eq!(a.tile.water.indices, b.tile.water.indices);
                assert_eq!(a.colors.terrain, b.colors.terrain);
                assert_eq!(a.colors.water, b.colors.water);
            }
        }
        assert_eq!((cache.hits, cache.misses), (37, 37));
        for (i, request) in batch.request.iter().enumerate() {
            assert_eq!(cache.tiles[&request.patch].2, 38 + i);
        }
    }
}
