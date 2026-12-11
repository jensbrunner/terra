//! Deterministic vegetation streaming: identity, block generation, LOD and stem
//! collision.
//!
//! Vegetation is derived display data. Plants are placed from the canonical
//! landscape (`ecology_at`/`rooting_at`, `ground_at`) and gated by the drawn cut
//! and its revisions; nothing here feeds back into `terra-core` or the surface.
//! [`update`] follows the observer, keeps at most [`MAX_BLOCKS`] level-16 blocks
//! resident, runs one cancellable async job, and publishes at most
//! [`UPDATES_PER_FRAME`] residents per frame. `mesh.rs` owns the procedural
//! geometry; `lab.rs` records the resulting plant CSVs.
//!
//! # Identity and regeneration
//!
//! [`PlantId`] is `(world UUID, generator version, block, slot)`. A block's random
//! sequence hashes the world seed, the cube face, the block coordinates and the
//! slot, so it does not depend on generation order, camera distance or runtime
//! timing. Two blocks on either side of a cube edge therefore produce the same
//! anchors, which the unit tests pin.
//!
//! [`PlantKey`] decides when the resident set is invalid. It couples the cut's
//! `SolidKey` (bed, grounded ice, regional runoff) with the raw bits of every
//! cell's `tree_fraction` and `grass_fraction`. A new snapshot pointer alone does
//! not evict. Snow, lake depth and palette are not inputs, so those changes reuse
//! the placements; anything that changes the solid revision or rooted cover
//! evicts every block and regenerates. "Same ID" is therefore only meaningful
//! within one `PlantKey` scope.
//!
//! See `docs/05-rendering-app.md` §8, `docs/program/results/T04C-2026-12-09.md`
//! and `PLAN/results/08-RESULTS.md`.

mod mesh;

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Instant,
};

use bevy::{
    ecs::system::SystemParam,
    light::NotShadowCaster,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
};
use glam::DVec3;
use terra_core::PLANET_RADIUS_M;
use terra_landscape::{Edge, Landscape, Overlay, SolidKey, TileKey, WaterKey, cut::Patch};

use crate::{
    Atlas, CameraRig, Origin, RenderOptions,
    camera::Mode,
    terrain_render::{PlanetPosition, TerrainView},
    worker::Speed,
};

/// Cube-sphere level of a vegetation block. Higher levels would multiply block
/// count for the same range; lower levels coarsen the candidate spacing.
const BLOCK_LEVEL: u8 = 16;
/// Candidate slots per block edge, so [`SIDE`]² = 256 slots per block.
const SIDE: u32 = 16;
/// Generator version stamped into [`PlantId`]. Bump it when the draw sequence
/// changes so future saved edits can tell old identities apart.
const VERSION: u32 = 1;
/// Resident block cap. Selection is nearest-first, so this is also the point
/// where the visible range is shortened (see [`Vegetation::budget_range_m`]).
const MAX_BLOCKS: usize = 256;
/// Maximum resident publication work items per frame. The cursor persists across
/// frames, so a large block set settles over several frames rather than stalling.
const UPDATES_PER_FRAME: usize = 128;
/// Maximum plant range in metres, regardless of focal length or altitude.
const MAX_RANGE_M: f64 = 1770.0;
/// Absolute eye distance beyond which grass is not spawned or kept.
const GRASS_RANGE_M: f64 = 76.0;
/// Index of the tenth prepared mesh, the single grass shape.
const GRASS_MESH: usize = 9;
/// Projected pixel size for the first tree detail step. Lower steps use 18/22 px
/// with hysteresis; see [`update_plant`].
const DETAIL_PIXELS: f64 = 100.0;

/// Stable generated identity of one candidate plant.
///
/// `world` scopes identities to a snapshot; `version` allows a future generator
/// change to be recognised; `block` and `slot` locate the candidate on the
/// cube-sphere. The identity does not include the camera pose, LOD, wetness or
/// mesh variant, so those can change without renumbering a plant. See
/// `PLAN/results/08-RESULTS.md` “Future persistent edits” for the saved-edit
/// contract this enables.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PlantId {
    world: u128,
    version: u32,
    block: TileKey,
    slot: u16,
}

/// A generated candidate: identity, canonical anchor and draw parameters.
///
/// `anchor` is a planet-fixed f64 position on the canonical surface; `up` is its
/// radial direction (also the collision axis). `size`, `width`, `yaw` and
/// `variant` are per-slot random draws, not simulation state.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plant {
    id: PlantId,
    anchor: DVec3,
    up: DVec3,
    variant: u8,
    size: f32,
    width: f32,
    yaw: f32,
    rank: f64,
}

impl Plant {
    fn grass(self) -> bool {
        self.variant == 3
    }
}

/// Cache identity of the resident plant set.
///
/// `solid` is the cut's solid revision (bed, grounded ice, drainage climate).
/// `rooted` hashes the raw `tree_fraction`/`grass_fraction` bits of every climate
/// cell. Snow, lakes and the palette are deliberately absent, which is why a
/// seasonal weather change reuses existing placements; temperature reaches this
/// key only through the solid revision's binned runoff.
#[derive(Clone, Copy, Eq, PartialEq)]
struct PlantKey {
    solid: SolidKey,
    rooted: u64,
}

impl PlantKey {
    fn of(source: &Landscape, solid: SolidKey) -> Self {
        let mut hash = DefaultHasher::new();
        for c in source.snapshot.climate.iter() {
            c.tree_fraction.to_bits().hash(&mut hash);
            c.grass_fraction.to_bits().hash(&mut hash);
        }
        Self {
            solid,
            rooted: hash.finish(),
        }
    }
}

/// SplitMix64 finalizer: mixes a slot key before it is turned into a draw.
fn mix(mut n: u64) -> u64 {
    n = (n ^ (n >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94d049bb133111eb);
    n ^ (n >> 31)
}

/// Uniform draw in `[0, 1)` from a slot key and a fixed channel.
///
/// Channels are a compatibility contract: reordering or reusing one changes the
/// world, not just the generator's implementation.
fn random(key: u64, channel: u64) -> f64 {
    ((mix(key.wrapping_add(channel)) >> 11) as f64) * (1.0 / (1_u64 << 53) as f64)
}

/// One generated block plus rejection counters and its wall-clock cost.
#[derive(Default)]
struct Generated {
    plants: Vec<Resident>,
    steep: usize,
    ice: usize,
    ms: f64,
}

/// Canonical root of a candidate, or `None` when the local bed is too steep.
///
/// The test uses the 2 m ground normal, not the 240 m ecological grade: a ledge
/// can be steep at stem scale while reading as a gentle slope to ecology. The
/// threshold is `cos(35°)`. Grounded ice is rejected before this call, so an icy
/// slot is counted as ice, not as steep.
fn root_anchor(source: &Landscape, direction: DVec3) -> Option<DVec3> {
    let ground = source.ground_at(direction);
    // A 2 m ground normal is separate from the ecological grade over 240 m.
    (ground.normal.dot(direction) >= 0.819152).then_some(ground.position_m)
}

/// Generate one block from the canonical landscape.
///
/// The slot key is derived from the world seed plus face/block coordinates, so
/// the result is independent of which block is generated first or on which face
/// the observer arrived. Each slot:
///
/// 1. samples a strictly-interior jittered direction (never a shared edge texel);
/// 2. rejects grounded ice above 4 cm;
/// 3. draws a tree with probability `-ln(1 - canopy) * slot_area / 53` (53 m² is
///    the nominal mean crown area) and otherwise a meadow stem with probability
///    `2.2 * rooted_meadow`;
/// 4. rejects a local slope above 35°;
/// 5. stores an immovable canonical anchor and the per-slot draw parameters.
///
/// `cancelled` is polled per slot so a discarded block stops early; the partial
/// result is returned and then dropped by the caller.
fn generate(source: &Landscape, block: TileKey, cancelled: &AtomicBool) -> Generated {
    let start = Instant::now();
    let mut result = Generated::default();
    let [x, y] = block.indices().map(u64::from);
    let block_key = mix(x | (y << 16) | ((block.face() as u64) << 32) | (u64::from(VERSION) << 40))
        ^ mix(source.snapshot.settings.seed as u64);
    let corners = [
        block.sample(1, 0, 0),
        block.sample(1, 1, 0),
        block.sample(1, 0, 1),
    ];
    let slot_area = (corners[1] - corners[0])
        .cross(corners[2] - corners[0])
        .length()
        * (PLANET_RADIUS_M / f64::from(SIDE)).powi(2);
    for slot in 0..SIDE * SIDE {
        if cancelled.load(Relaxed) {
            break;
        }
        let key = mix(block_key ^ u64::from(slot));
        // Strictly interior jitter on every face, including the seam slots.
        let jitter = |channel| 8 + (48.0 * random(key, channel)) as u32;
        let direction = block.sample(
            SIDE * 64,
            (slot % SIDE) * 64 + jitter(0),
            (slot / SIDE) * 64 + jitter(1),
        );
        let Some(ecology) = source
            .ecology_at(direction)
            .or_else(|| source.rooting_at(direction))
        else {
            continue;
        };
        if source.grounded_ice_m(direction) > 0.04 {
            result.ice += 1;
            continue;
        }
        // Approximate fractional canopy with jittered stems and ~53 m² mean crowns.
        let canopy = ecology.rooted_forest;
        let stem_probability = -(-canopy).ln_1p() * slot_area / 53.0;
        let tree = random(key, 2) < stem_probability;
        if !tree && random(key, 3) >= 2.2 * ecology.rooted_meadow {
            continue;
        }
        let Some(anchor) = root_anchor(source, direction) else {
            result.steep += 1;
            continue;
        };
        let plant = Plant {
            id: PlantId {
                world: source.snapshot.world_id.as_u128(),
                version: VERSION,
                block,
                slot: slot as u16,
            },
            anchor,
            up: direction,
            variant: if tree {
                (3.0 * random(key, 4)) as u8
            } else {
                3
            },
            size: (0.69 + 0.59 * random(key, 5)) as f32,
            width: (0.78 + 0.46 * random(key, 6)) as f32,
            yaw: (std::f64::consts::TAU * random(key, 7)) as f32,
            rank: random(key, 8),
        };
        result.plants.push(Resident {
            plant,
            surface: None,
            draw_bed: None,
            visual_offset_m: 0.0,
            wet: false,
            draw: None,
            hidden: false,
        });
    }
    result.ms = start.elapsed().as_secs_f64() * 1000.0;
    result
}

/// A generated candidate plus its current draw state.
///
/// `surface` records which `(WaterKey, Patch, liquid)` the wetness check last saw;
/// `draw_bed` caches the visual reconciliation delta for one drawable patch;
/// `visual_offset_m` is the applied offset; `hidden` means the entity exists but is
/// awaiting a compatibility recheck after a publication.
struct Resident {
    plant: Plant,
    surface: Option<(WaterKey, Patch, bool)>,
    draw_bed: Option<(Patch, f64)>,
    visual_offset_m: f64,
    wet: bool,
    draw: Option<(Entity, usize)>,
    hidden: bool,
}

/// In-flight generation work. Dropping the job cancels its cooperative loop.
struct Job {
    block: TileKey,
    cancelled: Arc<AtomicBool>,
    task: Task<Generated>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Relaxed);
    }
}

/// All vegetation state that survives between frames.
///
/// The resource owns the resident blocks, the desired block list, the single job,
/// the publication cursor and the rolling diagnostics. `scope` is the
/// [`PlantKey`] the residents belong to; `snapshot` is only used to detect a new
/// publication allocation, not to invalidate by itself.
#[derive(Resource, Default)]
pub struct Vegetation {
    scope: Option<PlantKey>,
    snapshot: Option<Arc<terra_core::simulation::WorldSnapshot>>,
    blocks: HashMap<TileKey, Generated>,
    desired: Vec<TileKey>,
    selection: Option<(TileKey, u32)>,
    budget_range_m: f64,
    job: Option<Job>,
    dirty: bool,
    cursor: (usize, usize),
    last_view: Option<(DVec3, f64, f64, u64)>,
    generated: usize,
    peak_generation_ms: f64,
    generation_ms: f64,
    uploads: usize,
}

impl Vegetation {
    /// Drop every resident block, cancel the job and reset the publication cursor.
    ///
    /// Used when the vegetation gates close (overlay, `Max`, `--nearest`) and when
    /// [`PlantKey`] changes. Entity despawns are queued through `commands`.
    fn evict(&mut self, commands: &mut Commands) {
        if let Some(job) = &self.job {
            job.cancelled.store(true, Relaxed);
        }
        self.selection = None;
        self.desired.clear();
        for (_, block) in self.blocks.drain() {
            unload(block, commands);
        }
        self.cursor = (0, 0);
        self.dirty = false;
    }

    /// True while the resident set is incomplete or publication work remains.
    /// Lab settlement predicates use this together with the terrain cut.
    pub(super) fn busy(&self) -> bool {
        self.desired.len() != self.blocks.len() || self.dirty
    }

    /// Sweep visible, non-grass trunks against the player's step this frame.
    ///
    /// This is the local collision test, independent of the rendered mesh and of
    /// any visual draw offset: it uses the canonical `up` axis and a radius of
    /// `0.37 × size × width + 0.24 m`. Only resident blocks around the target,
    /// plus the next side rows, are searched; only drawn, non-hidden trunks
    /// participate. `from`/`to` are unit directions; the segment is tested in
    /// geographic metres on the sphere.
    pub(super) fn blocks_step(&self, from: DVec3, to: DVec3) -> bool {
        let key = TileKey::at(to, BLOCK_LEVEL);
        let near = Edge::ALL.map(|edge| key.neighbor(edge));
        let step = (to - from) * PLANET_RADIUS_M;
        std::iter::once(key)
            .chain(near)
            .chain(
                [near[0], near[1]]
                    .into_iter()
                    .flat_map(|side| [side.neighbor(Edge::Bottom), side.neighbor(Edge::Top)]),
            )
            .filter_map(|key| self.blocks.get(&key))
            .flat_map(|block| &block.plants)
            .filter(|p| p.draw.is_some() && !p.hidden && !p.plant.grass())
            .any(|p| {
                let radius = f64::from(p.plant.size * p.plant.width) * 0.37 + 0.24;
                let relative = (p.plant.up - from) * PLANET_RADIUS_M;
                let projected = relative.dot(step);
                if projected <= 0.0 {
                    return false;
                }
                let closest = relative - step * (projected / step.length_squared()).min(1.0);
                closest.length_squared() < radius * radius
            })
    }

    /// Write the plant inventory CSV used by the visual lab.
    ///
    /// One row per resident candidate, sorted by `(block, slot)` so the file does
    /// not depend on hash-map order. `x_m,y_m,z_m` are the canonical anchor.
    /// `lod` is `-1` when no draw entity is visible. The two bed columns compare
    /// radii against the *drawn* cut at the plant direction:
    /// `canonical_minus_draw_bed_m = |anchor| - |drawn ground|`, and
    /// `visual_minus_draw_bed_m` adds the applied [`Resident::visual_offset_m`].
    /// The canonical value is the collision truth; the visual one is what the
    /// crown is drawn against.
    pub(super) fn record(
        &self,
        path: &std::path::Path,
        terrain: &TerrainView,
    ) -> std::io::Result<()> {
        use std::io::Write;
        let mut plants: Vec<_> = self
            .blocks
            .values()
            .flat_map(|block| &block.plants)
            .collect();
        plants.sort_by_key(|p| (p.plant.id.block, p.plant.id.slot));
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(
            file,
            "face,block_x,block_y,slot,x_m,y_m,z_m,family,wet,lod,canonical_minus_draw_bed_m,visual_minus_draw_bed_m"
        )?;
        for p in plants {
            let id = p.plant.id;
            let [x, y] = id.block.indices();
            let [a, b, c] = p.plant.anchor.to_array();
            let lod = p
                .draw
                .filter(|_| !p.hidden)
                .map_or(-1, |(_, lod)| lod as i32);
            let bed_offset = if lod >= 0 {
                terrain
                    .ground_at(p.plant.up, 0)
                    .map(|ground| p.plant.anchor.length() - ground.position_m.length())
            } else {
                None
            };
            writeln!(
                file,
                "{:?},{x},{y},{},{a:.9},{b:.9},{c:.9},{},{},{lod},{},{}",
                id.block.face(),
                id.slot,
                if p.plant.grass() { "grass" } else { "tree" },
                p.wet,
                bed_offset.map_or_else(String::new, |offset| format!("{offset:.6}")),
                bed_offset.map_or_else(String::new, |offset| format!(
                    "{:.6}",
                    offset + p.visual_offset_m
                ))
            )?;
        }
        Ok(())
    }

    /// One-line counters for the lab event log.
    ///
    /// `instances`/`triangles` count resident draw entities and their shared mesh
    /// triangles before frustum culling. `placement_capacity_bytes` is vector
    /// capacity for candidate records, not live bytes. `shared_mesh_payload_bytes`
    /// is the one-time sum of the ten procedural meshes, shared by all instances.
    pub(super) fn diagnostic(&self, assets: &PlantAssets) -> String {
        let (mut instances, mut triangles, mut wet, mut trees, mut grass) = (0, 0, 0, 0, 0);
        let (mut bytes, mut steep, mut ice) = (0, 0, 0);
        for block in self.blocks.values() {
            steep += block.steep;
            ice += block.ice;
            bytes += block.plants.capacity() * std::mem::size_of::<Resident>();
            for p in &block.plants {
                wet += usize::from(p.wet);
                if let Some((_, lod)) = p.draw.filter(|_| !p.hidden) {
                    instances += 1;
                    triangles += assets.shapes[lod].triangles;
                    grass += usize::from(p.plant.grass());
                    trees += usize::from(!p.plant.grass());
                }
            }
        }
        format!(
            "vegetation blocks={} instances={instances} trees={trees} grass={grass} triangles={triangles} placement_capacity_bytes={bytes} shared_mesh_payload_bytes={} generated={} peak_block_ms={:.2} total_block_ms={:.2} wet={wet} steep={steep} ice={ice}",
            self.blocks.len(),
            self.uploads,
            self.generated,
            self.peak_generation_ms,
            self.generation_ms
        )
    }
}

fn unload(block: Generated, commands: &mut Commands) {
    for plant in block.plants {
        if let Some((entity, _)) = plant.draw {
            commands.entity(entity).despawn();
        }
    }
}

/// One prepared shared mesh plus its triangle and payload accounting.
struct PlantShape {
    mesh: Handle<Mesh>,
    triangles: usize,
    bytes: usize,
}

/// Shared plant geometry and the two materials used by every instance.
///
/// The ten meshes are built lazily on the first drawable publication and kept for
/// the process lifetime; LOD, rebase, water and appearance updates never rebuild
/// them. `bark_leaf` covers trees; `grass` is a double-sided variant so blades are
/// visible from both sides.
#[derive(Resource, Default)]
pub struct PlantAssets {
    shapes: Vec<PlantShape>,
    bark_leaf: Handle<StandardMaterial>,
    grass: Handle<StandardMaterial>,
}

/// Create the two procedural materials from the shared render options.
///
/// `diffuse_transmission` is the foliage-only daylight fill; it is zero when
/// `--no-foliage-transmission` is set. The grass material is double-sided and
/// disables culling; it otherwise shares the same PBR settings.
pub fn setup(
    mut assets: ResMut<PlantAssets>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    options: Res<RenderOptions>,
) {
    let material = StandardMaterial {
        perceptual_roughness: 0.92,
        reflectance: options.reflectance(0.28),
        unlit: options.unlit,
        diffuse_transmission: if options.foliage_transmission {
            0.28
        } else {
            0.0
        },
        ..default()
    };
    assets.bark_leaf = materials.add(material.clone());
    assets.grass = materials.add(StandardMaterial {
        double_sided: true,
        cull_mode: None,
        ..material
    });
}

/// Lazily build the ten shared meshes and return their total payload bytes.
///
/// Order is three tree variants per detail row (`tree(variant, detail)`) followed
/// by the grass mesh at index [`GRASS_MESH`]. The meshes are `RENDER_WORLD` only:
/// they are not kept in the main world or saved.
fn prepare_shapes(assets: &mut PlantAssets, meshes: &mut Assets<Mesh>) -> usize {
    if assets.shapes.is_empty() {
        for shape in (0..GRASS_MESH)
            .map(|i| mesh::tree(i % 3, i / 3))
            .chain([mesh::grass()])
        {
            let (mesh, triangles, bytes) = shape.build();
            assets.shapes.push(PlantShape {
                mesh: meshes.add(mesh),
                triangles,
                bytes,
            });
        }
    }
    assets.shapes.iter().map(|shape| shape.bytes).sum()
}

/// Read-only access to the frame resources used by vegetation update.
///
/// Bundled as a `SystemParam` so [`update`] stays within Bevy's parameter limit.
/// `terrain` supplies the drawn cut and canonical queries; `atlas` supplies the
/// speed/overlay gates; `origin` converts absolute anchors to camera-relative
/// transforms.
#[derive(SystemParam)]
pub struct Scene<'w> {
    terrain: Res<'w, TerrainView>,
    rig: Res<'w, CameraRig>,
    atlas: Res<'w, Atlas>,
    origin: Res<'w, Origin>,
    options: Res<'w, RenderOptions>,
    assets: ResMut<'w, PlantAssets>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

/// Per-frame vegetation driver: gates, selection, generation, reconciliation and
/// publication.
///
/// # Gates
///
/// Vegetation is active only when all of these hold: `--vegetation` is on, the
/// mode is not `--nearest`, speed is not `Max`, both the atlas and the displayed
/// cut are natural, the computed range exceeds 60 m, the patch under the camera is
/// at least level 8, and Ground mode has a ready ground stand-in. When a gate
/// closes, every resident block is evicted (entities despawn) but the in-flight
/// job is polled to completion and dropped. `Max` therefore has no plant entities
/// at all and falls back to aggregate canopy appearance in the atlas.
///
/// # Selection and budget
///
/// The desired set is a nearest-first flood fill of level-16 blocks around the
/// camera, limited to [`MAX_BLOCKS`]. When the cap binds, `budget_range_m` is set
/// just inside the farthest selected block so publication stops before drawing
/// candidates outside the resident set. Selection is recomputed only when the
/// center block or radius changes.
///
/// # Generation
///
/// Exactly one cancellable job may exist. A new snapshot with a different
/// [`PlantKey`] evicts first; a snapshot with the same key keeps the residents and
/// only refreshes the stored allocation. A cancelled job's result is discarded
/// without touching the resident set.
///
/// # Publication and reconciliation
///
/// The cursor publishes at most [`UPDATES_PER_FRAME`] residents per dirty frame.
/// A view change (eye moved more than 4 m, altitude or focal length by more than
/// 1, or a new cut publication) marks the set dirty. On a new cut publication,
/// every visible entity is rechecked against `plant_surface`: solid plants need a
/// matching water revision, liquid plants also need the same patch. An
/// incompatible entity is hidden (not destroyed) and restored when a later
/// publication is compatible, so a cut change cannot leave a plant floating over
/// changed water.
pub fn update(mut commands: Commands, mut state: ResMut<Vegetation>, mut scene: Scene) {
    let rig = &*scene.rig;
    let terrain = &*scene.terrain;
    let focal = rig.terrain_view().focal_pixels;
    let range = (focal * 8.0 / 6.0).min(MAX_RANGE_M);
    let range = (range.powi(2) - rig.altitude_m.powi(2))
        .max(0.0)
        .sqrt()
        .min(350.0 + 1.3 * rig.altitude_m + 700.0 * rig.tilt.sin());
    let Some((source, revisions)) = terrain.landscape().zip(terrain.revisions()).filter(|_| {
        scene.options.vegetation
            && !scene.options.nearest
            && scene.atlas.latest.speed != Speed::Max
            && scene.atlas.overlay == Overlay::Natural
            && terrain.overlay() == Overlay::Natural
            && range > 60.0
            && terrain
                .patch_at(rig.direction)
                .is_some_and(|p| p.level() >= 8)
            && (rig.mode != Mode::Ground || rig.ground_ready)
    }) else {
        if state.selection.is_some() {
            state.evict(&mut commands);
        }
        if let Some(job) = &mut state.job
            && block_on(poll_once(&mut job.task)).is_some()
        {
            state.job = None;
        }
        state.snapshot = None;
        return;
    };
    if state
        .snapshot
        .as_ref()
        .is_none_or(|w| !Arc::ptr_eq(w, &source.snapshot))
    {
        let scope = PlantKey::of(source, revisions.solid);
        if state.scope != Some(scope) {
            state.evict(&mut commands);
            state.scope = Some(scope);
        }
        state.snapshot = Some(source.snapshot.clone());
    }
    let radius = (range.min(if rig.mode == Mode::Ground {
        350.0
    } else {
        MAX_RANGE_M
    }) / 50.0)
        .ceil() as u32;
    let center = TileKey::at(rig.direction, BLOCK_LEVEL);
    let selection = (center, radius);
    if state.selection != Some(selection) {
        state.selection = Some(selection);
        state.desired = select(center, f64::from(radius) * 50.0 + 80.0);
        state.budget_range_m = if state.desired.len() == MAX_BLOCKS {
            (state.desired.last().unwrap().center() - center.center()).length() * PLANET_RADIUS_M
                - 95.0
        } else {
            f64::INFINITY
        };
        let keep: HashSet<_> = state.desired.iter().copied().collect();
        state.blocks.retain(|key, block| {
            if keep.contains(key) {
                return true;
            }
            unload(std::mem::take(block), &mut commands);
            false
        });
        if let Some(job) = &state.job
            && !keep.contains(&job.block)
        {
            job.cancelled.store(true, Relaxed);
        }
        state.dirty = true;
        state.cursor = (0, 0);
    }
    if let Some(job) = &mut state.job
        && let Some(generated) = block_on(poll_once(&mut job.task))
    {
        let block = job.block;
        let cancelled = job.cancelled.load(Relaxed);
        state.job = None;
        if !cancelled && let Some(index) = state.desired.iter().position(|&key| key == block) {
            state.generated += 1;
            state.generation_ms += generated.ms;
            state.peak_generation_ms = state.peak_generation_ms.max(generated.ms);
            state.blocks.insert(block, generated);
            state.dirty = true;
            if index < state.cursor.0 {
                state.cursor = (index, 0);
            }
        }
    }
    if state.job.is_none()
        && let Some(&block) = state
            .desired
            .iter()
            .find(|key| !state.blocks.contains_key(key))
    {
        let source = source.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let task =
            AsyncComputeTaskPool::get().spawn(async move { generate(&source, block, &flag) });
        state.job = Some(Job {
            block,
            cancelled,
            task,
        });
    }
    if state
        .last_view
        .is_some_and(|(_, _, _, serial)| serial != terrain.publication())
    {
        for resident in state
            .blocks
            .values_mut()
            .flat_map(|block| &mut block.plants)
        {
            if let Some((entity, _)) = resident.draw
                && !resident.hidden
            {
                let compatible =
                    terrain
                        .plant_surface(resident.plant.up)
                        .is_some_and(|(patch, liquid)| {
                            if liquid {
                                resident.surface == Some((revisions.water, patch, true))
                            } else {
                                resident
                                    .surface
                                    .is_some_and(|(water, _, _)| water == revisions.water)
                            }
                        });
                if !compatible {
                    commands.entity(entity).insert(Visibility::Hidden);
                    resident.hidden = true;
                }
            }
        }
        state.cursor = (0, 0);
    }
    let range = range.min(state.budget_range_m);
    let view = (rig.eye_m, rig.altitude_m, focal, terrain.publication());
    if state
        .last_view
        .is_none_or(|(eye, altitude, prev_focal, publication)| {
            (eye - view.0).length_squared() > 16.0
                || (altitude - view.1).abs() > 1.0
                || (prev_focal - view.2).abs() > 1.0
                || publication != view.3
        })
    {
        state.last_view = Some(view);
        state.dirty = true;
        if state.cursor.0 >= state.desired.len() {
            state.cursor = (0, 0);
        }
    }
    if !state.dirty {
        return;
    }
    state.uploads = prepare_shapes(&mut scene.assets, &mut scene.meshes);
    let (mut block_index, mut slot) = state.cursor;
    for _ in 0..UPDATES_PER_FRAME {
        let Some(&key) = state.desired.get(block_index) else {
            break;
        };
        let Some(resident) = state
            .blocks
            .get_mut(&key)
            .and_then(|b| b.plants.get_mut(slot))
        else {
            block_index += 1;
            slot = 0;
            continue;
        };
        update_plant(resident, &scene, range, revisions.water, &mut commands);
        slot += 1;
    }
    state.dirty = block_index < state.desired.len();
    state.cursor = (block_index, slot);
}

/// Nearest-first block flood fill, bounded by `range` metres and [`MAX_BLOCKS`].
///
/// The queue stores `(distance from center, key)`, always pops the nearest and
/// expands its four cube neighbours. Level-16 neighbours are included across cube
/// edges, so the selected set wraps a face corner without duplicating slots.
fn select(center: TileKey, range: f64) -> Vec<TileKey> {
    let up = center.center();
    let mut seen = HashSet::from([center]);
    let mut queue = vec![(0.0, center)];
    let mut selected = Vec::new();
    while !queue.is_empty() && selected.len() < MAX_BLOCKS {
        let next = queue
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| f64::total_cmp(&a.0, &b.0).then(a.1.cmp(&b.1)))
            .unwrap()
            .0;
        let (_, key) = queue.swap_remove(next);
        selected.push(key);
        for neighbor in Edge::ALL.map(|edge| key.neighbor(edge)) {
            let distance = (neighbor.center() - up).length() * PLANET_RADIUS_M;
            if distance <= range && seen.insert(neighbor) {
                queue.push((distance, neighbor));
            }
        }
    }
    selected
}

/// Reconcile one resident with the current cut: wetness, LOD, draw transform and
/// the optional distant visual offset.
///
/// # Range and LOD
///
/// Visibility fades by `rank` so the boundary is not a hard ring:
/// grass `76 - 16·rank` m, trees in Ground mode `350 - 60·rank` m, trees aloft
/// `range·(1 - 0.28·rank)`. Grass additionally requires eye distance below
/// [`GRASS_RANGE_M`]. Projected tree size (`10·size·focal/distance` px) selects
/// detail 2 at 100 px (84 px to stay there), detail 1 at 18 px (22 px to enter) and
/// detail 0 otherwise; the mesh index is `variant + 3·detail`, or [`GRASS_MESH`].
///
/// # Wetness
///
/// A plant is withheld while wet. Wetness is sticky for one surface identity: it is
/// computed from the drawn water query *or* any canonical water at the direction,
/// so a stem on a bank can remain dry while a submerged candidate is skipped. The
/// cached `surface` tuple is re-read only when the cut's water revision or patch
/// changes.
///
/// # Draw reconciliation vs collision
///
/// Beyond 80 m, a tree's draw position blends toward the drawn cut with a
/// smoothstep that reaches full offset at 200 m. The offset is derived once per
/// drawable patch from `|drawn ground| - |canonical anchor|`, then cached. Only the
/// rendered transform moves: [`Plant::anchor`], [`Vegetation::blocks_step`] collision and the
/// CSV's canonical columns stay on the committed surface. Near trunks and grass
/// never move.
///
/// # Shadows
///
/// Only full-detail trees (`lod >= 6`) with `rank <= 0.52` cast shadows; every
/// grass, coarse LOD and far tree gets `NotShadowCaster` to keep the cascade cheap.
fn update_plant(
    resident: &mut Resident,
    scene: &Scene,
    range: f64,
    water: WaterKey,
    commands: &mut Commands,
) {
    let plant = resident.plant;
    let rig = &*scene.rig;
    let lateral = (plant.up - rig.direction).length() * PLANET_RADIUS_M;
    let visible_range = if plant.grass() {
        GRASS_RANGE_M - 16.0 * plant.rank
    } else if rig.mode == Mode::Ground {
        350.0 - 60.0 * plant.rank
    } else {
        range * (1.0 - 0.28 * plant.rank)
    };
    let distance = (plant.anchor - rig.eye_m).length().max(0.1);
    let valid = lateral < visible_range && (!plant.grass() || distance < GRASS_RANGE_M);
    let mut visual_offset_m = 0.0;
    let lod = scene
        .terrain
        .plant_surface(plant.up)
        .and_then(|(patch, liquid)| {
            let surface = (water, patch, liquid);
            if resident.surface != Some(surface) {
                resident.surface = Some(surface);
                resident.wet = (liquid && scene.terrain.drawn_water_at(plant.up).is_some())
                    || scene.terrain.canonical_water_at(plant.up).is_some();
            }
            if resident.wet || !valid {
                return None;
            }
            let pixels = 10.0 * f64::from(plant.size) * rig.terrain_view().focal_pixels / distance;
            let previous = resident.draw.map_or(0, |(_, lod)| lod / 3);
            let detail = if pixels >= DETAIL_PIXELS * if previous == 2 { 0.84 } else { 1.0 } {
                2
            } else if pixels >= if previous > 0 { 18.0 } else { 22.0 } {
                1
            } else {
                0
            };
            if !plant.grass() && distance > 80.0 {
                // Distant crowns follow the drawable terrain approximation. Keep
                // stem identity, collision and close roots on the canonical bed.
                if resident.draw_bed.is_none_or(|(key, _)| key != patch) {
                    let delta = scene.terrain.ground_at(plant.up, 0).map_or(0.0, |ground| {
                        ground.position_m.length() - plant.anchor.length()
                    });
                    resident.draw_bed = Some((patch, delta));
                }
                let t = ((distance - 80.0) / 120.0).clamp(0.0, 1.0);
                visual_offset_m = resident.draw_bed.unwrap().1 * (t * t * (3.0 - 2.0 * t));
            }
            Some(if plant.grass() {
                GRASS_MESH
            } else {
                usize::from(plant.variant) + 3 * detail
            })
        });
    if resident.hidden {
        if let Some((entity, _)) = resident.draw
            && lod.is_some()
        {
            commands.entity(entity).insert(Visibility::Inherited);
        }
        resident.hidden = false;
    }
    let Some(lod) = lod else {
        if let Some((entity, _)) = resident.draw.take() {
            commands.entity(entity).despawn();
        }
        return;
    };
    let visual_position = plant.anchor + plant.up * visual_offset_m;
    let spatial = || {
        let turn = Quat::from_rotation_arc(Vec3::Y, plant.up.as_vec3());
        let width = plant.size * plant.width;
        (
            PlanetPosition(visual_position),
            Transform {
                translation: (visual_position - scene.origin.0).as_vec3(),
                rotation: turn * Quat::from_rotation_y(plant.yaw),
                scale: Vec3::new(width, plant.size, width),
            },
        )
    };
    let geometry = || Mesh3d(scene.assets.shapes[lod].mesh.clone());
    let entity = if let Some((entity, previous)) = resident.draw {
        if (resident.visual_offset_m - visual_offset_m).abs() >= 0.005 {
            commands.entity(entity).insert(spatial());
            resident.visual_offset_m = visual_offset_m;
        }
        if previous == lod {
            return;
        }
        commands.entity(entity).insert(geometry());
        entity
    } else {
        resident.visual_offset_m = visual_offset_m;
        commands
            .spawn((
                spatial(),
                geometry(),
                MeshMaterial3d(if plant.grass() {
                    scene.assets.grass.clone()
                } else {
                    scene.assets.bark_leaf.clone()
                }),
            ))
            .id()
    };
    if lod < 6 || plant.grass() || plant.rank > 0.52 {
        commands.entity(entity).insert(NotShadowCaster);
    } else {
        commands.entity(entity).remove::<NotShadowCaster>();
    }
    resident.draw = Some((entity, lod));
}

#[cfg(test)]
mod tests {
    use super::*;
    use terra_core::simulation::{Simulation, WorldSettings};
    use terra_landscape::{Face, ParentSource, Revisions};

    fn flat_site() -> Landscape {
        let mut world = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        world.bed_m = vec![180.0; world.bed_m.len()].into();
        for c in Arc::make_mut(&mut world.climate) {
            c.grounded_ice_m = 0.0;
            c.lake_depth_m = 0.0;
            c.snow_mm = 0.0;
            c.tree_fraction = 0.74;
            c.grass_fraction = 0.48;
        }
        Landscape::with_parent(Arc::new(world), ParentSource::Physical)
    }

    #[test]
    fn ground_step_sweeps_visible_trunks_in_geographic_coordinates() {
        let source = flat_site();
        let key = TileKey::at(DVec3::X, BLOCK_LEVEL);
        let mut block = generate(&source, key, &AtomicBool::new(false));
        let index = block.plants.iter().position(|p| !p.plant.grass()).unwrap();
        let mut trunk = block.plants.swap_remove(index);
        trunk.draw = Some((Entity::PLACEHOLDER, 0));
        let up = trunk.plant.up;
        let (east, _) = crate::camera::tangent(up);
        let point = |metres: f64| (up + east * metres / PLANET_RADIUS_M).normalize();
        block.plants = vec![trunk];
        let mut vegetation = Vegetation::default();
        vegetation.blocks.insert(key, block);

        assert!(vegetation.blocks_step(point(-5.0), point(5.0)));
        assert!(!vegetation.blocks_step(up, point(-5.0)));
        vegetation.blocks.get_mut(&key).unwrap().plants[0].hidden = true;
        assert!(!vegetation.blocks_step(point(-5.0), point(5.0)));
    }

    #[test]
    fn neighboring_faces_regenerate_identical_anchors_in_reverse_order() {
        let source = flat_site();
        let first = TileKey::at(DVec3::new(1.0, 1.0, 0.23), BLOCK_LEVEL);
        let neighbor = first.neighbor(Edge::Right);
        assert_eq!(first.face(), Face::East);
        assert_eq!(neighbor.face(), Face::Forward);
        let cancelled = AtomicBool::new(false);
        let a = generate(&source, first, &cancelled);
        let b = generate(&source, neighbor, &cancelled);
        let anchors = |block: Generated| {
            block
                .plants
                .into_iter()
                .map(|p| p.plant)
                .collect::<Vec<_>>()
        };
        assert!(a.plants.len() > 15 && b.plants.len() > 15);
        let previous_a = anchors(a);
        let previous_b = anchors(b);
        assert_eq!(anchors(generate(&source, neighbor, &cancelled)), previous_b);
        assert_eq!(anchors(generate(&source, first, &cancelled)), previous_a);
        for p in previous_a.iter().chain(&previous_b) {
            assert_eq!(TileKey::at(p.up, BLOCK_LEVEL), p.id.block);
            assert!((p.anchor - source.ground_at(p.up).position_m).length() < 1e-7);
        }
        assert!(previous_a.iter().all(|p| {
            previous_b
                .iter()
                .all(|q| p.id != q.id && (p.anchor - q.anchor).length() > 1.0)
        }));
        assert!(
            generate(&source, first, &AtomicBool::new(true))
                .plants
                .is_empty()
        );
    }

    #[test]
    fn local_normal_excludes_a_steep_bed_independently_of_grounded_ice() {
        let mut source = flat_site();
        assert!(root_anchor(&source, DVec3::X).is_some());
        let mut world = (*source.snapshot).clone();
        world.bed_m = world
            .surface
            .cells()
            .iter()
            .map(|cell| 200.0 + 9_000_000.0 * cell.center.y)
            .collect::<Vec<_>>()
            .into();
        source.set_snapshot(Arc::new(world));
        let ground = source.ground_at(DVec3::X);
        assert!(ground.normal.dot(DVec3::X) < 0.75);
        assert_eq!(source.grounded_ice_m(DVec3::X), 0.0);
        assert!(root_anchor(&source, DVec3::X).is_none());
    }

    #[test]
    fn seasonal_snow_preserves_rooting_and_thick_ice_excludes_it() {
        let mut source = flat_site();
        let block = TileKey::at(DVec3::X, BLOCK_LEVEL);
        let cancelled = AtomicBool::new(false);
        let original = generate(&source, block, &cancelled);
        assert!(!original.plants.is_empty());
        let key = |s: &Landscape| PlantKey::of(s, Revisions::of(&s.snapshot).solid);
        let original_key = key(&source);
        let mut world = (*source.snapshot).clone();
        for c in Arc::make_mut(&mut world.climate) {
            c.temperature_c = -11.0;
            c.snow_mm = 150.0;
            c.lake_depth_m = 0.1;
        }
        source.set_snapshot(Arc::new(world.clone()));
        assert!(key(&source) == original_key);
        let updated = generate(&source, block, &cancelled);
        assert!(
            original
                .plants
                .iter()
                .map(|p| p.plant)
                .eq(updated.plants.iter().map(|p| p.plant))
        );

        for c in Arc::make_mut(&mut world.climate) {
            c.grounded_ice_m = 32.0;
        }
        source.set_snapshot(Arc::new(world));
        let frozen = generate(&source, block, &cancelled);
        assert_eq!(frozen.ice, (SIDE * SIDE) as usize);
        assert!(frozen.plants.is_empty());
    }
}
