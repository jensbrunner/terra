# 02 — Architecture

## Layering

Terra is a four-crate workspace with a strict dependency direction:

```mermaid
flowchart TD
    CLI[terra-cli<br/>headless commands] --> LS[terra-landscape<br/>canonical geography]
    APP[terra-app<br/>Bevy desktop] --> LS
    LS --> CORE[terra-core<br/>authoritative simulation]

    CORE --> SNAP[(WorldSnapshot<br/>immutable)]
    SNAP --> LS
    LS --> CUT[(Terrain cut<br/>tiles + water)]
    CUT --> APP
```

| Crate | Owns | Must not own |
| --- | --- | --- |
| `terra-core` | Mesh, time, terrain generation, tectonics, climate, drainage, snapshots, checkpoints | Camera, GPU, cube-sphere LOD, presentation palette |
| `terra-landscape` | Cube-sphere addressing, macro/regional terrain, named drainage, canonical surface and water queries, ecology, appearance, LOD cut selection | Authoritative geological state, windowing, threads tied to a renderer |
| `terra-app` | Bevy app, simulation worker, terrain streaming, materials, lighting, clouds, vegetation, UI, capture, replay | New physical laws that would diverge from the CLI |
| `terra-cli` | Simulation command, survey export, legacy reference comparison | Rendering |

`terra-core` depends only on `glam`, `serde`, `bincode` and `uuid`.
`terra-landscape` adds no heavy dependencies. `terra-app` is the only crate that
depends on Bevy.

## The authoritative state

`Simulation` in `crates/terra-core/src/simulation.rs` is the mutable model.
`WorldSnapshot` is the immutable published view:

```rust
pub struct WorldSnapshot {
    pub world_id: Uuid,
    pub time: PlanetTime,
    pub geography_revision: u64,
    pub settings: WorldSettings,
    pub surface: Arc<Icosphere>,
    pub bed_m: Arc<[f64]>,          // solid bed relative to sea datum
    pub geology: Arc<[Geology]>,    // plate, boundary, crust, motion
    pub drainage: Arc<Drainage>,    // receiver graph, filled bed, basins
    pub climate: Arc<[ClimateCell]>,
    pub sea_level_m: f64,
    pub ocean_m3: f64,
    pub water_m3: f64,
    pub carbon_ppm: f64,
    pub marker: SurfaceMarker,
}
```

Everything downstream reads snapshots, never the live `Tectonics` or `Climate`
structs directly. Snapshot fields are `Arc`-shared so a new publication is cheap
when only some components change.

`world_id` identifies a generated or loaded world. `geography_revision` counts
geological steps. Neither is a cache ID for a session: `world_id` is generated
with `Uuid::new_v4()` on `Simulation::new`, while the seed and settings define
the deterministic content.

## Step and publication pipeline

```mermaid
sequenceDiagram
    participant W as Simulation worker
    participant S as Simulation
    participant L as Latest (mutex)
    participant A as Bevy main world
    participant T as Terrain worker
    participant G as GPU

    W->>S: advance_to(target, fidelity)
    loop each geological step ≤ target
        S->>S: climate.advance_to(step)
        S->>S: climate.evolve_slow()
        S->>S: geology.step() (maybe erosion interval)
        S->>S: geology.erode(runoff, years, ocean)
        S->>S: heights(ocean), calve flooded ice
        S->>S: climate.update_geography()
    end
    W->>S: climate.advance_to(target)
    W->>L: snapshot() + revisions (≥150 ms cadence)
    A->>L: latest()
    A->>T: select cut, build tiles and atlas
    T->>G: upload staged meshes/textures
```

The desktop worker owns the only mutable `Simulation`. The Bevy main world sees
a cloned `Latest` containing `Arc<WorldSnapshot>`, publication timestamps,
`Revisions`, generation counter, speed, achieved years/second and status text.

The terrain pipeline is a second asynchronous stage. It computes an LOD cut from
the camera, builds missing tiles under a single coordinator, stages uploads in bounded
chunks, and keeps the previous compatible cut visible until a replacement is
ready. See [Desktop application](05-rendering-app.md).

## Coordinate and unit conventions

| Quantity | Convention |
| --- | --- |
| Planet radius | `PLANET_RADIUS_M = 6_371_000.0` metres |
| Frame | Planet-fixed, right-handed, north along `+Z` |
| Geographic positions | `DVec3` unit direction plus radius; `f64` metres |
| Rendered positions | `f32`, relative to a moving `Origin` |
| Bed height | Metres relative to the snapshot’s sea datum |
| Sea datum | Radius offset computed from the requested liquid ocean volume |
| Time | `PlanetTime { years, millis_of_year }`, fixed 365-day calendar |
| Wind | Tangent `DVec3` in m/s, east/north components in `ClimateCell` |
| Longitude | `atan2(y, x)`; latitude `asin(z)` |
| Cube faces | Six named faces (`East`, `West`, `Forward`, `Back`, `North`, `South`) |
| Tile level | `0..=19`; level `L` has `2^L × 2^L` tiles per face |

Normal vectors and interpolation are shared across icosahedron edges and cube
faces. Positions use integer lattice coordinates before normalization so shared
dyadic samples agree bit-for-bit (`crates/terra-landscape/src/address.rs`).
The core’s `Icosphere::visit_interpolation` samples cell-centered fields through
shared corner averages, which keeps values continuous across the physical mesh
and across cube seams (`crates/terra-core/src/mesh.rs`).

## Two independent spatial structures

Terra deliberately keeps two grids:

1. **Physical icosphere** (`terra-core`): the simulation’s finite-volume mesh.
   Default frequency 35 gives 24,500 triangular cells; frequency 1..128 is
   accepted. Cell area comes from spherical excess. Cells have three edge
   neighbours plus vertex neighbours and a barycentric `locate`.
2. **Cube-sphere quadtree** (`terra-landscape`): a purely geographic addressing
   and LOD structure. Six faces are subdivided to level 19. Tiles are not
   simulation cells; they are reconstruction domains and draw patches.

The cube sphere exists so rendering, materials and terrain detail can refine
independently of the physical discretization. Natural-colour boundaries and
coastlines must not follow icosphere triangles.

## Revision-scoped lifetimes

`crates/terra-landscape/src/revision.rs` defines a hierarchy of identities:

| Key | Contains | Invalidates |
| --- | --- | --- |
| `BedKey` | world UUID, geological revision, sea-datum bits, generator version | Macro terrain, regional morphology, solid geometry |
| `SolidKey` | `BedKey` + hash of grounded ice + regional climate key | Solid terrain meshes, normals, collision |
| `WaterKey` | `SolidKey` + lake depths + stream eligibility | Water meshes and water queries |
| `AppearanceKey` | `SolidKey` + quantized field hash + palette version | Vertex colours, orbital atlas, material detail |

The hierarchy is intentionally one-way: a snow change updates appearance but not
solid geometry; a lake change updates water but not solid geometry; a geological
change invalidates all three. The renderer’s build cache and `Landscape` use
these keys to retain compatible resources. `Revisions::of` hashes quantized
field values, so it is deterministic within a build and independent of worker
scheduling. It is an in-process cache identity, not a durable saved ID.

## What changes at each fidelity

Two climate fidelities exist:

- `Fidelity::Representative` — seasonal means, one representative water cycle
  replayed per season. Faster; used by the CLI by default and by the desktop at
  `1,000 years/s` and `Max`.
- `Fidelity::Weather` — 60 weather intervals per year with rain timing,
  pressure offsets and per-interval water stores. Used at real time and
  `1 year/s`, and by `terra-cli --weather`.

The geological step cadence is independent of climate fidelity. At frequency 35
it is 390,625 years; erosion runs about every 2 Myr of ticks; accretion and rifting
run on 8 Myr and 4 Myr schedules respectively.

## Boundaries and invariants

- The physical bed remains the authority for land/sea sign. Derived macro and
  regional relief may add up to ±900 m but must preserve the shoreline sign when
  the physical bed is more than 85 m from the datum
  (`crates/terra-landscape/src/macro_terrain.rs`).
- Grounded ice adds to solid height; seasonal snow and sea ice only affect
  appearance and water classification.
- Lake levels come from basin member depths and are capped at the spill
  elevation. Rivers are inferred where a regional channel has sufficient
  runoff; they are a derived representation, not an authoritative water volume.
- The displayed cut may lag the simulation. The UI must show the displayed
  snapshot’s time and never relabel old geometry with a newer time.
- `Max` keeps six level-zero roots and a coarse 64-texel atlas, suspends
  vegetation, long shadows and clouds, and prioritises simulation throughput.

## Module map

### `terra-core`

| Module | Responsibility |
| --- | --- |
| `mesh` | Icosahedron topology, cell areas, neighbour lists, locate/interpolate |
| `terrain` | Seeded initial continents, shelves, mountains, initial erosion |
| `tectonics` | Plates, columns, rotation, boundaries, deformation, sea level |
| `climate` | Grid, heat balance, atmosphere, moisture, surface water, ice, plants |
| `hydrology` | Priority-flood drainage graph and basins |
| `simulation` | Step ordering, snapshots, markers, save/load entry points |
| `checkpoint` | Versioned binary serialization and validation |
| `time` | Exact calendar and arithmetic |

### `terra-landscape`

| Module | Responsibility |
| --- | --- |
| `address` | Cube-sphere faces, tiles, neighbours, deterministic sampling |
| `macro_terrain` | Conditioning fields, structural bed, relief spline, macro valleys |
| `macro_drainage` | Coarse drainage graph, named reaches, basins and outlets |
| `regional` | Nested 24/48/96 erosion reconstruction and channel routing |
| `surface` | Tiles, canonical bed/water/ground queries, ray hits, overlays |
| `fields` | Continuous land/ocean climate sampling and coastal blending |
| `ecology` | Derived cover fractions, sediment, grade, rooting |
| `appearance` | Orbital cover, palette, reflectance, frozen filtering |
| `revision` | Dependency keys |
| `cut` | Error-driven cut selection with radial, shoreline and vertex-spacing terms, 2:1 stitching and a patch budget |

### `terra-app`

| Module | Responsibility |
| --- | --- |
| `main` | App setup, flags, sun, capture, local objects |
| `worker` | Simulation thread and command channel |
| `camera` | Continuous first-person rig, input, origin rebasing |
| `terrain_render` | Cut requests, tile build cache, staged uploads, orbital atlas |
| `material` | `GroundSurface` material extension and shader uniforms |
| `lighting` | Atmosphere medium, cascades, sky fill, inspection lighting |
| `clouds` | Weather-driven cloud shell |
| `vegetation` | Deterministic plant blocks, meshes, streaming, collision |
| `orbital` | Cube atlas bake, regional clipmap, mip chain, sampling |
| `ui` | egui atlas, inspection panel, shortcuts |
| `photo` | PNG capture from the render target |
| `lab` | Fixed-pose visual fixtures and diagnostics |
| `replay` | Flight/Max/stress benchmark drivers |
| `gpu_check` | Texture compute/load sanity check |

See the dedicated chapters for behaviour and contracts.
