# 04 — Landscape layer (`terra-landscape`)

`terra-landscape` turns an authoritative `WorldSnapshot` into the canonical
geography that the renderer, picking, collision and placement share. It is
headless and deterministic.

The layer solves three different problems:

1. **Addressing** — a cube-sphere quadtree independent of the physical mesh.
2. **Landform reconstruction** — geology-conditioned macro relief plus nested
   regional erosion and named drainage.
3. **Publication** — tiles, water meshes, appearances, ecology and LOD cuts.

## 1. Cube-sphere addressing (`address.rs`)

```rust
pub const MAX_LEVEL: u8 = 19;
pub enum Face { East, West, Forward, Back, North, South }
pub struct TileKey { face: Face, level: u8, x: u32, y: u32 }
```

- Level 0 is one tile per face; level `L` has `2^L × 2^L` tiles.
- `TileKey::at(direction, level)` maps a unit direction to a face and tile.
- `sample(segments, x, y)` uses integer lattice coordinates before normalization,
  so two tiles that share a dyadic sample return bit-identical directions.
- `neighbor(edge)` crosses faces by projecting a point just outside the edge.
- `local_coordinates` maps a direction into tile-local `(u, v)`.

Face axes are chosen so increasing U then V produces an outward-facing normal.
This is a pure addressing structure: a tile is not a physical cell.

## 2. Macro terrain (`macro_terrain.rs`)

The macro surface is a planet-fixed parent anchored to a `BedKey`. It is built
once per compatible snapshot and cached in `Landscape`.

### Conditioning fields

For every physical cell the model derives dimensionless descriptors from the
bed, its neighbours, and the plate state:

| Field | Meaning |
| --- | --- |
| `deformation` | Collision/subduction/convergence intensity |
| `ruggedness` | Combined local grade and deformation |
| `plateau` | Elevated, low-gradient interior |
| `foreland` | Low, concave, relatively smooth land |
| `erodibility` | Material susceptibility to erosion |
| `regional_grade` | RMS local slope |
| `across_strike` | Second-moment tensor of the compressional axis |
| `across_strike_cross_terms` | Off-diagonal components of that tensor |

Boundary signals are smoothed twice across the physical mesh so mountain belts
and forelands extend into the hinterland rather than stopping at a cell edge.

### Structural bed

`structural_bed()` adds scale-dependent structure:

- **Coast and shelf:** noise around the shoreline, a shelf profile and a seabed.
- **Lowlands:** broad folds and gentle inherited relief across the low valleys.
- **Fold belts:** an upland blend adds warped ridges and shorter spurs, oriented
  by the across-strike tensor. Relief tapers before the macro clamp to retain
  separate summits.
- **Shore preservation:** the result is clamped so it cannot flip the land/sea
  sign near the physical shoreline; beyond ±85 m the sign is preserved exactly.

A cubic Hermite `ReliefSpline` (`macro_spline.rs`) corrects the core’s
center/corner interpolation. The correction uses shared anchors, so it is
continuous across edges, and is clamped to ±360 m and faded near the coast.

Macro drainage (`macro_drainage.rs`) then carves broad valleys:

- a coarse priority-flood graph over the structural bed;
- named basins and reaches, with contributing area;
- valley incision up to 145 m, faded at the upstream end and near the coast;
- a filtered `valley` influence for materials and orbital appearance.

The final macro bed is limited to ±900 m from the physical bed. This is a
deliberate compromise: derived terrain may express unresolved landforms but
cannot invent a different continent.

### Public queries

`MacroTerrain` exposes:

- `sample(direction, spacing_m) -> MacroSample`;
- `basin_at`, `basin_at_cell`, `reach_from`, `reach`, `reaches`;
- `outlet`, `outlets` (with ocean-mouth truncation);
- `boundary_crossings(domain, minimum_area)`.

`MacroSample` contains `physical_bed_m`, `bed_m`, `conditioning` and `valley`.
`ParentSource::Physical` is a diagnostic mode that uses the raw physical bed as
`bed_m` and reports zero `valley`; conditioning still comes from the macro
build.

### Named drainage (`macro_drainage.rs`)

Identities are geographic and stable for the life of a link:

- `BasinId(u32)` is the basin’s last land cell.
- `ReachId { from, to }` orders two physical cell IDs along flow.
- `Reach` carries start/end directions, optional bend, elevations and
  contributing area.
- `Outlet` carries basin, kind (`Ocean` or `Closed`), direction, elevation,
  spill elevation and area.
- `BoundaryCrossing` describes where a reach enters or leaves a cube tile, used
  to make regional domains agree on shared edges.

Ocean outlets are moved to the actual coastline by bisection on the macro bed;
their elevation is set to zero. This prevents a reach from ending offshore in
deep water or stopping short of the sea.

## 3. Regional reconstruction (`regional.rs`)

Regional domains live at cube level **8** (`REGIONAL_DOMAIN_LEVEL`), about
50 km across at a face centre. Each domain is solved independently but shares its
boundary conditions through macro reach crossings. During tile construction
normal and ecology samples can reuse the tile's solved region. Each sample
still resolves its own domain key. A stencil that crosses an edge uses the
neighbour's region, and a stitched vertex below level 8 uses the macro tier.

### Solver structure

`Region::new` runs three nested regular grids (`SCALES = [24, 48, 96]`):

1. Sample the macro parent and its conditioning.
2. Add deterministic seed relief at roughly 9, 5 and 2 km. Upland relief
   develops narrower crests and taller headwalls. This extra relief fades
   with elevation, toward the coast and inside the protected reach corridors.
3. Route water through the domain, including reach inflows from the macro
   network and neighbouring regions.
4. Incise channels, deposit sediment, and stabilize the bed.
5. Carry the previous scale’s solution into the next finer scale.

Constants of note:

| Constant | Value | Meaning |
| --- | ---: | --- |
| `LEVEL` | 8 | Domain quadtree level |
| `SCALES` | 24, 48, 96 | Nested grid intervals |
| `MIN_REACH_AREA_M2` | 2.5 × 10¹⁰ | Minimum represented contributing area |
| `MAX_CORRIDOR_M` | 2,800 | Maximum channel corridor half-width |
| `CACHE_SIZE` | 72 | LRU domain cache |

The cache is keyed by `TileKey` and invalidated when the bed or binned runoff
climate changes. Evicting a region does not change its samples; a test rebuilds
after eviction and compares.

### Regional sample

`RegionalSample` contains:

```rust
pub struct RegionalSample {
    pub bed_m: f64,
    pub routing_grade_m: f64,
    pub contributing_area_m2: f64,
    pub sediment_m: f64,
    pub channel: Option<RegionalChannel>,
}
```

`RegionalChannel` adds reach/basin identity, hydraulic grade, contributing area,
bankfull half-width, potential-storage flag, signed bank distance and water
level. `potential_storage` means the bed is significantly below the routing
grade; a renderer must evaluate actual water separately. This is why a regional
channel can exist without visible water.

## 4. Canonical surface (`surface.rs`)

`Landscape` is the public façade. It holds:

```rust
pub struct Landscape {
    pub snapshot: Arc<WorldSnapshot>,
    regions: Arc<Mutex<Regions>>,
    parent: Arc<OnceLock<MacroTerrain>>,
    parent_source: ParentSource,
    lakes: Arc<OnceLock<Box<[Option<LakeCondition>]>>>,
}
```

`set_snapshot` compares `BedKey`s. A new bed resets regions and the parent; a
climate-only change may keep regional morphology if the binned runoff key is
unchanged; water/lake changes reset only the lake cache.

### Walking-height relief

The regional solver operates on a grid with hundreds of metres between
samples. The final regional query adds a continuous 310 m to 5 m hierarchy
of rises, hollows and smaller banks. It uses the world seed and geographic
position, and varies amplitude with the macro terrain conditioning. Low
coasts and protected river corridors fade these landforms out. A separate
low berm signal adds variation to dry coastal benches while retaining the
parent shoreline sign. The regional flow graph and physical simulation
still use their own resolved scales.

Canonical height evaluates the full hierarchy. Draw vertices attenuate
wavelengths as spacing approaches the sampling limit. Stitched vertices
use the common coarser tier, including when a normal's samples cross a cube
face. The camera uses the finest available grid around the walker. The
materials and small surface objects described in the desktop chapter
supply detail below that grid spacing.

### Canonical queries

| Query | Result |
| --- | --- |
| `bed_m(direction)` | Complete reconstructed bed relative to sea datum |
| `regional_sample(direction)` | Bed, routing grade, area, sediment, channel |
| `solid_m(direction)` | Bed + grounded ice height |
| `grounded_ice_m(direction)` | Ice displacement only |
| `ground_at(direction)` | Geocentric position and terrain normal |
| `water_at(direction)` | Ocean/lake/river sample or `None` |
| `water_m(direction)` | Water surface level or `None` |
| `ecology_at(direction)` | Derived cover if dry and exposed |
| `rooting_at(direction)` | Cover potential even under water |

All of these use the same reconstructed bed, normals and water rules as the
meshes. Picking, collision, camera clearance and plant placement therefore agree
with what is drawn (subject to the displayed cut’s LOD).

### Water semantics

Water is committed geographic water relative to the snapshot’s sea datum:

- **Ocean** whenever solid height ≤ 0.
- **Lake** when a basin has positive `lake_depth_m`; the level is the minimum
  member water level, capped at the basin spill elevation. Lake support is
  resolved by competing interpolation taps, not blended levels.
- **River** when a regional channel has:
  - no `potential_storage`;
  - annual runoff at the reach source ≥ 25 mm/yr;
  - grounded ice < 0.2 m.

A provenance warning: `BasinId` is a bare `u32` used by both macro drainage
(terminal/receiver-less land cell) and core lake routing (`Drainage::Basin::outlet`).
They can refer to different objects in different queries; do not assume a lake
`BasinId` is a macro reach basin without checking the query that produced it.

River level comes from the regional channel; river depth is level minus solid.
In `Landscape::water_at`, inferred discharge is
`runoff_mm × 0.001 × contributing_area / 31,536,000`. This is a runoff-weighted
estimate, not a core water store.

`WaterSample` carries kind, level, depth, sea-ice fraction, basin, reach and
inferred discharge. The UI inspection panel renders these fields.

### Grounded ice

`solid_m` adds grounded ice from `ClimateCell::grounded_ice_m`, faded near the
coast. Seasonal snow and sea ice do **not** change solid height; they change
appearance and water classification only. This keeps collision and terrain
stable through weather.

### Tiles

`Landscape::tile(patch)` builds a drawable patch:

- 24 × 24 segments (`SEGMENTS = 24`) → 625 vertices before channel refinement.
- Positions are `direction × (planet radius + sea datum + solid height)`.
- Boundary normals use solid samples filtered to the shared patch tier. Interior
  normals use centred chords of the drawn grid.
- Near a regional channel above level 8, a `ReachMesh` bisects the longest
  triangle edges to follow the channel, with shared endpoint tiers on stitched
  edges.
- The water geometry is generated per triangle from water candidates, clipped
  at shoreline crossings. Ocean, lake and river polygons can coexist.
- Wet vertices are indexed and reused; `bounds_radius_m` supports ray tests.
- `Tile::min_m` / `max_m` are bed extents, not solid-with-ice extents.
- `Tile::ground_at` returns the flat hit triangle normal; `Landscape::ground_at`
  returns the analytic canonical normal. Use the canonical query for stable
  placement and the tile hit for what is actually drawn.

`Tile::ground_at` and `Tile::hit`/`hit_surface` provide local placement and
ray-casting. `Tile::buffer_bytes` accounts for prepared-cache memory.

### Geometry error

`geometric_error(key)` samples sparse subcell probes and measures the maximum
radial deviation from the current draw grid. Coarse macro patches add unresolved
regional uncertainty. The result includes an error in metres and conservative
min/max radii for culling. The estimate does not bound between-probe extrema; it
is a practical LOD signal, not a mathematical guarantee.

It also reports a horizontal `shore_error_m` when the patch centre or a probe is
land and another is water: `0.20 × patch edge span`, zero otherwise. This is the
displacement a vertex-grid coastline hides inside the patch. It shrinks with the
level, so the cut stops on its own; 20 % of the span is the cap that avoids the
over-refinement of a raw half-span term.

## 5. Cut selection (`cut.rs`)

`cut::select(view, previous_splits, error_fn)` builds the resident patch set:

1. Start with the six level-zero faces.
2. For each candidate, project its geometric error to pixels:
   `focal_pixels × error_m / distance`.
3. When `target_vertex_pixels` is set, also project the patch's drawn vertex
   spacing (`2R / (2^level · SEGMENTS)`) and rescale it so the same pixel
   threshold is the spacing target. Close air views use this because radial
   relief can already be below the pixel target while vertices are far apart.
4. Above 200 km, a mixed land/water patch's `shore_error_m` joins the priority,
   so coastlines refine by horizontal displacement rather than radial relief.
   Below 200 km the radial/spacing cut already dominates and the term is ignored.
5. Split while the priority exceeds `target_error_pixels` and the level is
   below `maximum_level` and the patch budget.
6. Split neighbours toward coarser leaves to keep a **2:1 balanced** cut.
7. Mark edges whose neighbour is coarser (`coarser_edges`) and record the
   coarsest incident level at each corner.
8. Track how many patches are budget-limited or level-limited.

A previous split remains eligible down to 75 % of its threshold, reducing
flicker. `refine_at` prioritizes a specific direction/level for ground mode.
The renderer supplies revision-scoped error estimates from the terrain worker.

`SEGMENTS = 24` is the number of intervals per patch edge, independent of level.
A level-`L` patch covers `1/2^L` of a face, so a face edge spans `24 × 2^L`
intervals. Stitching uses a shared lower tier on coarse edges; both sides of a
seam drop odd vertices in the same pattern so positions, normals and water
crossings agree.

## 6. Continuous fields (`fields.rs`)

`sample_environment(world, direction)` returns an `EnvironmentSample`:

- bed and land reference bed;
- instantaneous and annual temperature;
- annual precipitation and runoff;
- tree and grass fractions;
- snow, grounded ice and sea ice;
- soil water;
- tangent wind in m/s.

Land and ocean climate means are computed separately with cell-area weighting
and blended over a 60 m sea-relative coastal transition. This prevents ocean
temperatures from cooling a coastal land pixel and vice versa. The sampler uses
the same shared-corner interpolation as the core, so fields are continuous across
icosphere edges and cube seams.

An important scope note: `sample_environment` interpolates the **physical**
snapshot `bed_m` and `ClimateCell` fields. It does not itself apply macro or
regional relief. Callers such as `OrbitalAppearance` combine it with
`MacroTerrain` slope/valley data, while the mesh and canonical queries use the
reconstructed bed. Do not use `base_bed_m` from this sample as the final
displayed elevation.

`snow_cover(bed)` applies a visual lapse adjustment and a snowline; it is used by
the palette, not by the physical climate.

## 7. Ecology (`ecology.rs`)

`EcologicalSurface` is a **visual** cover reconstruction, independent of the
physical model’s carbon, albedo and hydrology budgets:

```rust
pub struct EcologicalCover {
    pub forest: f64,
    pub herbaceous: f64,
    pub dry_cover: f64,
    pub rock: f64,
    pub soil: f64,
    pub alluvium: f64,
    pub snow: f64,
    pub land_ice: f64,
}
```

The fractions sum to 1. Inputs include:

- climate tree/grass fractions, precipitation and soil water;
- local grade over a 240 m baseline;
- reconstructed sediment and depression, faded out as the vertex spacing
  approaches the ~400 m regional grid so coarse cover does not alias;
- erodibility province;
- patch noise at metre, 120 m, 490 m, 1.4 km and 710 km scales. The 120 m and
  490 m patterns fade toward their 0.5 mean as `spacing_m` approaches their
  Nyquist limits (120 m/2 and 490 m/2), so coarse vertex colour does not alias;
  spacing 0 keeps the original values bit-for-bit.
- grounded ice and snow;
- water exclusion.

Steep faces expose rock; low-gradient floors accumulate alluvium; wetness
darkens and smooths material without moving the cover fractions. Rooting can be
queried under water with `rooting_at`; callers must still exclude wet placements
at publication.

## 8. Orbital appearance (`appearance.rs`)

`OrbitalAppearance` bakes a separate globe texture independent of terrain mesh
resolution. For each sample it combines:

- continuous climate fields;
- macro slope, ruggedness, plateau and drainage;
- crust maturity and erodibility province;
- snow/ice cover, optionally smoothed by a spherical `FrozenFilter` to remove
  stencil gradient turns at ice margins;
- elongated tonal bands at 143 km and 55 km wavelength, each faded as the atlas
  sample spacing approaches its wavelength.

`palette()` returns two four-component values:

1. land linear RGB + squared perceptual roughness;
2. water linear RGB + sea-ice fraction.

`surface_reflectance()` mixes eight material families by area (forest,
herbaceous, dry cover, rock, soil, alluvium, snow, land ice). It is shared by the
orbital atlas and the regional terrain materials, so orbit and ground use the
same physical colour vocabulary.

Bands below the atlas sample spacing are not baked; the terrain shader adds the
~0.25–33 km range procedurally (see `docs/05-rendering-app.md` §5), so the atlas
does not need a larger face to show midsize structure.

`PALETTE_VERSION = 12` participates in `AppearanceKey`, so palette changes
invalidate cached appearance without touching geometry. Version 12 covers the
coarser vertex-colour meaning after the 120 m/490 m ecology spacing gates.

## 9. Overlays

`Overlay` lists 21 atlas modes:

`Natural`, `Elevation`, `Plates`, `CrustAge`, `Temperature`, `Rainfall`,
`Runoff`, `Ice`, `Wind`, `Tree`, `Grass`, `Snow`, `GroundedIce`, `Soil`,
`CurrentTemperature`, `CellGrid`, `PatchLevel`, `Normal`, `Coverage`, `Depth`,
`Revision`.

Geometry-only overlays avoid consulting climate. Data overlays use continuous
sampling unless `nearest` is requested. `Revision` is filled by the renderer from
the committed resource keys. See [Desktop application](05-rendering-app.md) for
how overlays are painted and published.

## 10. Known limits

- The physical mesh (24,500 cells by default) still bounds geographical detail;
  reconstruction adds plausible structure, not hidden precise physics.
- Regional channels are a single inferred reach corridor. Straight reaches,
  simple banks and featureless shorelines remain visible at close range.
- The parent can move the exact shoreline within the coastal height band.
  Regional relief uses the parent shoreline sign outside low river mouths.
- The geometric-error estimate is sampled, not a strict bound.
- `Conditioning.across_strike_cross_terms` is carried but not consumed by the
  current structural relief; only the diagonal `across_strike` axis is used.
- `sample_environment` reports physical bed/climate, not reconstructed macro or
  regional bed; combine it with the parent sample when slope/relief matters.
- Lakes are categorical basin volumes; rivers are inferred from runoff and a
  routing grade, not solved free-surface hydraulics.
