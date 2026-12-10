# 07 — Data, formats and conventions

This chapter documents the files Terra reads and writes, plus the units and
identities that make them meaningful.

## 1. Checkpoints

The desktop and CLI save a complete mutable world to a single binary file. The
format lives in `crates/terra-core/src/checkpoint.rs`.

### Container

| Field | Value |
| --- | --- |
| Magic | `TERRA3D\0` (8 bytes) |
| Version | `u16 = 1`, little-endian |
| Payload | `bincode` 2.0 with `serde`, standard config |
| Size limit | 512 MiB |
| Extension | None enforced; the UI defaults to `terra-world.checkpoint` |

### Payload

```rust
struct Checkpoint {
    settings: WorldSettings,   // seed, frequency, TerrainSettings
    time: PlanetTime,          // exact year + millis_of_year
    id: Uuid,                  // world_id
    water_m3: f64,             // total water inventory
    marker: SurfaceMarker,     // id, direction, deployed
    bed_m: Vec<f64>,           // per-cell solid bed relative to sea datum
    geology: GeologyCheckpoint,
    climate: ClimateCheckpoint,
}
```

`GeologyCheckpoint` contains:

- all `Plate`s: ID, rotation quaternion, angular velocity, birth time, and a
  full per-cell `Option<Column>` array in the plate’s local frame;
- tick, next plate ID, sea level and ocean volume.

`ClimateCheckpoint` contains:

- completed weather steps and fidelity;
- the four-season boundary (albedo, evaporation, lake depth), tree/grass/ice
  boundary, carbon;
- root demand/supply, vapour, evaporation, ice, runoff, ice balance, trees,
  grass, ordinary years, residual;
- `WaterState` (per-cell stores and lake volumes);
- optional representative-water base.

### Save semantics

- Writes to `.terra-<uuid>.tmp` in the destination directory with
  `create_new`, flushes and `sync_all`, then atomically renames.
- On Unix, also fsyncs the parent directory.
- A failed write removes the temporary file.
- Existing files are never partially overwritten.

### Load validation

Load rejects:

- files over 512 MiB, wrong magic/version or trailing bytes;
- invalid terrain settings, time, water volume, marker ID/direction;
- bed length mismatch or non-finite bed;
- invalid frequency, plate set, quaternion, crust mass or column length;
- climate arrays with wrong lengths, non-finite values, negative stores, carbon
  outside `(0, 100_000]`, inconsistent completed steps or representative base.

A loaded world preserves `world_id` and exact time. The desktop treats load as a
new presentation generation even when the world ID matches.

### Compatibility

Version 1 has **no migrations**. Bincode is not self-describing, so changing
struct field order or types breaks old saves. A format change requires a version
bump and an explicit migration or refusal path.

The checkpoint format is unrelated to the old Kotlin `.terra` version 7 format.
Legacy `.terra` files are for reference export only.

## 2. Legacy CSV fixtures

`tests/fixtures/legacy/*.csv` compare the Rust rebuild against archived Kotlin
physics. They cover initial state, one geological step and the first erosion
event.

### Metadata lines

Line 1 contains seed, frequency, years, quantum and radius. Line 2 contains the
sea datum, ocean volume, total water and CO₂. Example shape:

```text
# seed=31742 frequency=1 years=0 quantum_seconds=... radius_m=6371000
# sea_m=0.0 ocean_m3=... total_water_m3=... co2_ppm=280.0
```

### 29-column schema

| Index | Column | Meaning |
| ---: | --- | --- |
| 0 | `cell` | Physical cell ID |
| 1–3 | `x,y,z` | Unit direction, north +Z |
| 4 | `area_fraction` | Cell area / total sphere area |
| 5–7 | `corner0..2` | Corner vertex IDs, outward winding |
| 8–10 | `edge0..2` | Edge-neighbour cell IDs |
| 11 | `initial_height_above_sea_m` | Generator result before crust initialization |
| 12 | `initial_continental_fraction` | Generator field |
| 13 | `height_above_sea_m` | Current physical bed relative to sea |
| 14 | `ocean` | Boolean |
| 15 | `plate` | Plate ID |
| 16 | `boundary` | Boundary type |
| 17 | `continental_fraction` | Current crust fraction |
| 18 | `crust_km` | Crust thickness |
| 19 | `crust_age_myr` | Crust age |
| 20 | `mean_c` | Annual mean temperature |
| 21 | `annual_precip_mm` | Annual precipitation |
| 22 | `ice_m` | Grounded ice |
| 23 | `annual_runoff_mm` | Annual runoff |
| 24 | `receiver` | Downstream cell or −1 |
| 25 | `upstream_first` | Position in topological order |
| 26 | `soil_mm` | Soil water |
| 27 | `tree_cover` | Tree fraction |
| 28 | `grass_cover` | Grass fraction |

Rows are in physical cell order. Values are relative to the current sea datum.
Directions are unit length in the planet-fixed frame.

## 3. Terrain survey output

`terra-cli terrain` writes, per landform:

### `<name>.csv`

A comment header followed by 257 rows × 257 comma-separated bed heights in
metres, sampled over a 64 km square at 250 m spacing. Row 0 is the northern edge.

### `<name>.pgm`

A 257 × 257 binary P5 grayscale hillshade. With `--regional-fields`, a second
`<name>-opposite.pgm` uses the opposite light direction.

### `<name>-regional.csv`

One row per sample with:

```text
x_m, y_m,
physical_bed_m, macro_bed_m, regional_bed_m, routing_grade_m,
contributing_area_m2, sediment_m, annual_runoff_mm,
reach_from, reach_to, potential_storage
```

`physical_bed_m` is the authoritative core bed. `macro_bed_m` is the
geology-conditioned parent. `regional_bed_m` is the final reconstructed bed.
The reach columns are empty when no regional channel exists.

## 4. Visual-lab artefacts

`terra-app --lab DIR` writes:

| File | Contents |
| --- | --- |
| `fixture.toml` | Seed, age, frequency, viewport, poses, sun, options |
| `events.log` | Stage changes, terrain diagnostics, lighting, vegetation, route coverage |
| `*.png` | Settled/moving captures |
| `*-crop.png` | Centre crops for close review |
| `*-rays.csv` | Grid/probe rays with drawn/canonical water and reprojection |
| `*-plants.csv` | Plant IDs, anchors, LOD, visible state (forest/glacier fixtures) |
| macro-map files | Global/regional DEM, conditioning, rivers, PGM rasters |

`--flight-replay DIR` writes screenshots, coverage summaries and a final terrain
diagnostic. `--capture DIR` writes `orbit.png`, `flight.png`, `ground.png`,
`rebased.png` and console diagnostics.

These are illustrative/test artefacts, not runtime inputs. Large captures and
build outputs are ignored by Git and reproduce with the lab and replay commands
in the development guide.

## 5. Revision keys

`crates/terra-landscape/src/revision.rs`:

| Key | Fields | Consumer |
| --- | --- | --- |
| `BedKey` | world UUID, geological revision, sea-datum bits, generator version | Macro terrain, regional morphology, solid |
| `SolidKey` | `BedKey`, grounded-ice hash, binned-runoff climate hash | Solid meshes, normals, collision |
| `WaterKey` | `SolidKey`, lake-depth hash, stream-eligibility bits | Water meshes and queries |
| `AppearanceKey` | `SolidKey`, quantized field hash, palette version | Vertex colours, orbital atlas, material detail |

The appearance hash quantizes temperature (0.25 °C), precipitation/runoff
(4 mm/yr), cover/sea ice (0.004), snow (1 mm), soil water (2 mm) and wind
(0.1 m/s). This prevents per-frame repainting from tiny numerical noise while
still updating visible seasonal change.

`Revisions::of(snapshot)` is deterministic within a build and independent of
worker scheduling, but it is not a durable cross-version identifier:
`DefaultHasher` is not specified as stable across Rust versions, and
`world_id` is a random UUID. Use these keys for in-process cache invalidation,
not for saved feature identity. A feature that must survive a save needs an
explicit stable record in the snapshot/checkpoint, not a revision hash.

`GENERATOR_VERSION = 5` and `PALETTE_VERSION = 11` are part of the keys, so
changing reconstruction or palette code invalidates caches even when the physical
snapshot is unchanged.

## 6. Units and conventions

| Quantity | Unit / convention |
| --- | --- |
| Planet radius | 6,371,000 m |
| Geographic position | Unit `DVec3`, radius in metres |
| Bed / solid height | Metres relative to snapshot sea datum |
| Absolute radius | `PLANET_RADIUS_M + sea_level_m + height_m` |
| Time | 365-day year, milliseconds; `MILLIS_PER_YEAR = 31,536,000,000` |
| Temperature | °C |
| Precipitation / runoff / soil / snow | mm (water equivalent) |
| Grounded ice | stored mm, exposed m (`/900`) |
| Wind | m/s east/north tangent |
| Pressure | hPa |
| Crust / relief | metres; ages Myr |
| Plate speed | cm/year |
| Discharge | m³/s |
| Coordinates | latitude `asin(z)`, longitude `atan2(y, x)`, east = `Z × p` |

Sea level is an absolute datum offset. A snapshot’s `bed_m` values are already
relative to it; the same is true for checkpoint `bed_m`.

## 7. Determinism and IDs

- World content is determined by `seed`, `frequency` and `TerrainSettings`.
- `world_id` is a session UUID used for cache isolation and marker identity, not
  for content.
- Physical cell IDs are stable for a given frequency and match the legacy
  ordering.
- Cube tile IDs are `(face, level, x, y)` and can be reconstructed from a
  direction.
- Basin IDs are the last land cell; reach IDs are `(from, to)` physical cell
  pairs.
- Plant IDs are `(world, version, block, slot)`.
- Revision keys detect compatible cache reuse; eviction never changes world
  state.

## 8. Data that is intentionally not checked in

- Large checkpoint files and generated `.terra` exports.
- Captures and benchmark logs under `build/`.
- Native binaries and app bundles.
- Legacy Kotlin source (preserved in Git history, not active).
- External DEM/WorldCover/MERIT data used for evaluation.

The only scientific data in the repository are the six small legacy CSVs and the
fixture manifests written by the visual lab under `build/`.
