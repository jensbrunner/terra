# 03 — Simulation core (`terra-core`)

`terra-core` is the authoritative, headless planet model. It has no camera,
window, GPU or cube-sphere code. Its public surface is deliberately small:
`simulation`, `mesh`, `terrain`, `tectonics`, `hydrology`, `time` and the
`PLANET_RADIUS_M` constant.

## 1. Time

`crates/terra-core/src/time.rs` defines an exact, fixed-calendar clock:

```rust
pub const MILLIS_PER_YEAR: u64 = 31_536_000_000; // 365 × 24 h
pub struct PlanetTime { years: u64, millis_of_year: u64 }
```

- `PlanetTime::new(years, millis_of_year)` rejects sub-year values at or beyond
  one year.
- Checked addition supports overflow-safe advances to arbitrary future times.
- Display is `Year N · Day D HH:MM:SS.mmm` with a 365-day calendar and no leap
  years.
- The simulation never advances backwards; `Simulation::advance_to` returns an
  error for an earlier target.

## 2. Physical mesh (`mesh.rs`)

### Topology

`Icosphere::new(frequency)` subdivides each of the 20 icosahedron faces into
`frequency²` triangles:

| Frequency | Cells | Uses |
| ---: | ---: | --- |
| 1 | 20 | Unit tests, tiny reference worlds |
| 2 | 80 | Checkpoint and fixture tests |
| 8 | 1,280 | Coarse experiments |
| 35 | 24,500 | Default and scientific fixtures |
| 128 | 327,680 | Maximum accepted grid |

Cell and vertex ordering intentionally matches the archived Kotlin
implementation so legacy fixture CSVs can be compared cell-for-cell.

Each `Cell` stores:

- three corner vertex IDs in outward winding;
- a normalized centre direction;
- spherical-excess area in m²;
- three edge neighbours in winding order;
- additional vertex neighbours (used by drainage and climate stencils).

`CELL` construction is deterministic. The base icosahedron is built once in a
`OnceLock` with a 20-entry face lookup for fast location.

### Queries

- `locate(direction)` returns the containing triangle and barycentric weights.
  It works for any finite non-zero direction and canonicalizes cube-face ties.
- `interpolate(direction, f)` evaluates a cell-centered field. It blends the
  containing centre with shared corner averages, so the result is continuous
  across edges. This is the single interpolation rule used by climate sampling,
  macro terrain, ice, and pick queries.
- `distance_m(i, j)` is great-circle distance on the planet radius.

### Step cadence

```rust
geological_step_years =
    min(500_000, 25_000_000 / round(sqrt(cells / 6)))
```

At frequency 35 this is **390,625 years**. Smaller grids use coarser steps,
capped at 500,000 years. Geological steps are therefore not one million years;
the UI’s “Myr/s” rates count simulated years, not steps.

## 3. Initial terrain (`terrain.rs`)

A new world begins with a generated continent layout, not with tectonic history.

### Settings

`TerrainSettings` (`terrain.rs`, `TerrainSettings::default`) controls:

| Field | Default | Meaning |
| --- | ---: | --- |
| `base_elevation` | 0.29 | Global terrain offset |
| `continent_scale` | 85.0 | Broad continent wavelength |
| `continent_octaves` | 4 | Continent fBm octaves |
| `continent_strength` | 0.56 | Continent amplitude |
| `regional_scale` | 13.0 | Regional noise wavelength |
| `regional_octaves` | 4 | Regional octaves |
| `regional_strength` | 0.08 | Regional amplitude |
| `detail_scale` | 6.0 | Detail wavelength |
| `detail_octaves` | 3 | Detail octaves |
| `detail_strength` | 0.02 | Detail amplitude |
| `noise_persistence` | 0.5 | fBm amplitude falloff |
| `noise_lacunarity` | 2.0 | fBm frequency growth |
| `sea_level` | 0.32 | Initial sea level in generator units |
| `mountain_relief` | 0.32 | Uplift multiplier |
| `erosion_strength` | 0.45 | Initial erosion strength |

`TerrainSettings::valid()` bounds every field. Checkpoints re-validate them.

### Generation

1. `footprints(seed, scale)` draws 2–4 continental blocks. Each has a centre,
   major/minor axis, length and breadth, plus a lobe and an offshore island
   chain. Separation is maximized so continents do not overlap.
2. For each cell, `sample()` combines:
   - an implicit-continent field from elliptical footprints;
   - continent, regional and detail value-noise fBm;
   - platform/abyss shaping and coastal shelf;
   - ridged uplift weighted by continental interior;
   - roughness that increases with relief.
3. `erode()` performs three passes of local downhill transfer and then a
   drainage-guided smoothing pass using `Drainage::build`. This produces
   inherited valleys before tectonics starts.
4. Elevation is converted from generator units to metres relative to the chosen
   initial sea level (`× 10,000 m` per unit), and a continental-fraction field is
   retained for initial crust.

Value noise is a deterministic 3-D lattice hash (`value_noise`), so changing the
seed changes the world without any global RNG state. Discrete choices (number of
continents, island chains, plate nuclei, rifting) use `Random`, an Xorwow
generator with Kotlin’s seeded initialization and draw order. That draw order is
part of the legacy parity contract: inserting or removing a draw changes worlds
and fixture comparisons.

## 4. Tectonics (`tectonics/`)

### Material model

The simulation stores plate-local `Column`s rather than interpreting the visible
mesh as crust:

```rust
struct Column {
    continental_m: f64,
    sediment_m: f64,
    ocean_formed_myr: f64,
    continent_formed_myr: f64,
    relief_m: f64,
    arc_m: f64,
    overlap_myr: f64,
}
```

- `continental_fraction() = clamp(continental_m / 32_000, 0, 1)`.
- a column is continental when `continental_m >= 15_000 m`.
- thickness is buoyant material plus 7 km of oceanic crust.
- oceanic floor subsides with age: `-2450 - 3110 × sqrt(1 - exp(-age/54))`.
- continental elevation uses a buoyant root with a soft excess term.
- sediment adds isostatic uplift, with deep sediment buried.
- total elevation = ocean floor × (1 − fraction) + continental elevation ×
  fraction + sediment uplift + relief + arc.

### Plates

`initialize_plates` (in `tectonics/mod.rs`) chooses up to 11 well-separated
nuclei (limited to `cells / 3`) with a small random bias, then assigns every
cell to the nearest nucleus. Each plate has:

- a rotation quaternion and angular velocity `omega`;
- a birth time;
- a full `Vec<Option<Column>>` in its own rotated frame.

Initial ocean crust ages and continental roots come from the generated terrain.

### Projection and ownership

Plates move by rotating their local frame. `project()` maps every world cell
through each plate’s inverse rotation, samples the plate’s columns, and chooses
the plate with the highest `strength()`:

```text
strength = 2 × continental_fraction
         + 2 if continental
         + 0.85 × (1 − ocean_age / 180)
         + 0.07 × ln(1 + normalized_area)
         + plate_id × 1e-7
```

The tiny plate-ID term makes ties deterministic. Cells not covered by any plate
borrow a display column from a neighbour without creating material. This keeps
the visible world complete while material remains plate-local.

### One step

`Tectonics::step()` (in `tectonics/mod.rs`) runs:

1. increment tick;
2. `move_plates()` — blend inherited mantle forcing, plate memory and boundary
   torques; limit angular speed; rotate;
3. `project()`;
4. `consume_overlaps()` — where stronger crust overrides weaker crust for long
   enough, transfer columns and sediments;
5. `fill_gaps()` — create new oceanic crust at spreading gaps, with some
   stretching of adjacent continental shelves;
6. prune empty plates;
7. `refresh_view()` (project + contacts);
8. `deform()` — relax relief, subside roots, build arcs, spread sediment,
   apply boundary uplift/subsidence;
9. every 8 Myr, `accrete_fragments()`;
10. every 4 Myr, `try_rift()`;
11. prune and refresh again;
12. every ~2 Myr, return the erosion interval in years.

### Boundaries

`contacts()` classifies each cross-plate edge using the relative angular
velocity projected on the edge axis:

- closing and both continental → **Collision**, with resistive torque;
- closing and at least one oceanic → **Subduction**; the weaker/colder plate
  sinks, the overriding margin uplifts;
- opening → **Spreading**, with a pulling torque;
- otherwise → **Transform**.

It also stores per-cell `Boundary`, `boundary_strength`, vertical displacement
and uplift rate. These feed both `Geology` (for rendering/diagnostics) and the
landscape’s conditioning fields.

### Sea level and ocean volume

`heights(ocean_volume_m3)` computes bed elevations, then solves for the sea
datum whose spherical-cap capacity equals the requested liquid ocean volume. The
solve iterates area and capacity until the level converges; a world with no
ocean uses the lowest bed as datum. Returned heights are **relative to that
datum**.

The buoyant volume is conserved by transfers and is asserted in the reference
test (`tectonics::tests::reference_crust_initial_and_first_step`). Sea level
itself is a derived datum, not a stored
geological material.

### Geology view

`geology()` exposes per world cell:

- plate ID and boundary type;
- continental fraction and crust thickness;
- crust age (continental or oceanic, depending on type);
- plate speed in cm/year and heading in degrees.

This is what the atlas shows under “Plates” and “Crust age” and what the
landscape uses to condition landforms.

## 5. Hydrology (`hydrology.rs`)

`Drainage::build(mesh, bed_m, ocean)` computes a complete downhill routing graph:

1. **Priority-Flood depression filling.** Ocean cells and an optional closed
   terminal basin seed a min-heap. Unvisited neighbours are assigned a receiver
   and filled to `max(bed, flood height)`.
2. **Steepest filled slope.** Each filled receiver is replaced by the neighbour
   with the largest positive `filled_drop / distance`.
3. **Basin discovery** (`hydrology/basins.rs`) identifies depressions, spill
   elevations and outlets.
4. **Topological order.** A queue of cells with no incoming flow produces
   `upstream_first`; accumulated land area and cell counts propagate downstream.

Properties:

- Ocean cells and a closed world’s lowest cell have no receiver.
- On an all-land planet, all area drains to one terminal cell.
- The filled graph is acyclic; construction asserts that every cell appears in
  `upstream_first`.
- `land_area_m2` and `upstream_land_cells` are available for erosion and
  discharge estimates.

This graph is rebuilt whenever the bed changes and underpins lakes, erosion and
the landscape’s named drainage.

## 6. Climate (`climate/`)

The climate is a coarse energy-and-water model on the same physical mesh, not a
general circulation model.

### Time structure

- 4 seasons per year;
- 15 weather intervals per season → **60 per year**;
- `WEATHER_MILLIS = MILLIS_PER_YEAR / 60`;
- representative mode samples seasonal means; weather mode steps all 60.

### Grid (`climate/grid.rs`)

`Grid` adds to the mesh:

- cell area;
- centre direction;
- east/north tangent basis;
- three edge neighbours;
- conductance (edge length / distance);
- a least-squares tangential gradient per cell.

### Heat (`climate/heat.rs`)

The heat solver represents each cell’s seasonal cycle as three harmonics
(mean, cosine, sine) and solves an implicit diffusion/energy-balance system:

- insolation from a 1361 W/m² solar constant with daily-mean geometry and
  ±23.44° obliquity;
- albedo by season from water, lake, vegetation, snow and ice;
- heat capacity higher over ocean than land;
- ocean heat exchange modulated by sill depth;
- longwave loss and CO₂ forcing `5.35 × ln(ppm / 280)`;
- a geometric multigrid preconditioner over coarsened icospheres;
- convergence tolerance `0.025`.

Temperatures are solved per season in parallel when the grid has at least 10,000
cells (`Air::solve` in `climate/air.rs`).

### Atmosphere and winds (`climate/air.rs`)

For each season the model diagnoses:

- pressure from temperature and latitude, with an elevation correction;
- a Hadley-like meridional circulation, mid-latitude westerlies and polar
  easterlies;
- Coriolis deflection and surface drag (higher over forest);
- pressure-gradient winds from the grid gradient;
- convergence, storm-track and orographic lift;
- condensation and precipitation, scaled to conserve evaporated water;
- `east_m_s`, `north_m_s`, `pressure_hpa`.

Weather mode interpolates between seasons and adds a moving synoptic anomaly
field for temperature, rain start time and pressure offset. Rain falls in a
0.38-of-interval window; the UI uses that to show instantaneous precipitation.

### Surface water (`climate/water.rs`)

Each cell has a `Store`:

| Store | Meaning |
| --- | --- |
| `soil_mm` | Plant-available soil water |
| `snow_mm` | Seasonal snow |
| `groundwater_mm` | Slow reservoir |
| `channel_mm` | Fast channel storage |
| `recharge_mm` | Deep recharge |
| `runoff_mm` | Local runoff |
| `discharge_m3_s` | Routed river discharge |
| `precipitation_mm` | Last interval rain |
| `evaporation_mm` | Last interval evaporation |
| `drainage_mm` | Drainage to downstream |
| `overflow_mm` | Lake overflow |

Lakes are basin volumes: each basin has a spill level, elevation–area curve and
volume. Infiltration depends on slope; soil capacity is 250 mm scaled by
infiltration. The water step handles rain, snow accumulation/melt, infiltration,
groundwater, channel routing, lake storage and overflow, and river discharge.

### Ice and carbon (`Climate::evolve_slow`)

Per geological step:

- grounded ice relaxes toward `ice_balance × 8,000 years` with an 8,000-year
  response, capped at 2.7 km;
- grounded ice is capped at 40 % of total water, with proportional scaling;
- chemical weathering depends on runoff, temperature and exposed land;
- CO₂ relaxes toward `280 / weatherability`, where weatherability is clamped to
  `[0.07, 12]`;
- ice on cells that become ocean is calved.

`calve_flooded_ice` is called after each sea-level update and forces another bed
solve if any ice was removed.

### Vegetation

`evolve_vegetation(years)` computes per-cell tree and grass fractions from:

- winter minimum and growing degree days;
- root-zone wetness (supply/demand);
- lake/ice exposure;
- rooting potential from soil and slope;
- smoothstep thresholds for warmth, wetness and herbaceous cover.

Trees grow slowly (25-year response) and retreat quickly (5 years); grass
responds in about 3 years. These are **physical cover fractions** used by
climate albedo; the landscape also derives a richer visual cover from them.

### Representative vs weather fidelity

`Climate::advance_to(time, fidelity)`:

- **Representative** restores the water state at the start of a season, runs the
  season once, and advances whole seasons. It keeps the model cheap during Max.
- **Weather** clears the representative snapshot and steps every weather interval
  through `apply_weather`, updating stores and plant growth. Every 20 years it
  re-settles the seasonal boundary.

`snapshot()` emits `ClimateCell` values with annual means, instantaneous weather,
wind, soil, snow, ice, cover, lake depth and river discharge. This is the struct
the landscape and UI consume.

## 7. Simulation orchestration (`simulation.rs`)

`Simulation::advance_to(target, fidelity)` is the only public evolution path:

```text
while next geological step <= target:
    climate.advance_to(step, fidelity)
    climate.evolve_slow(step_years, total_water)
    erosion_years = geology.step()
    if erosion_years:
        geology.erode(climate.runoff(), years, ocean)
    bed = geology.heights(ocean)
    while climate.calve_flooded_ice(bed):
        bed = geology.heights(total_water - retained_water)
    publish bed
    climate.update_geography(bed, step, step_years)
    geology_view = geology.geology()
    time = step
climate.advance_to(target, fidelity)
time = target
```

`total_water_m3` is conserved as a simulation invariant: ocean volume plus
retained lake/ice/vapour water. Sea level is recomputed from the ocean portion,
so adding grounded ice lowers sea level.

`WorldSnapshot` also carries a `SurfaceMarker` (stable ID, direction, deployed
flag). Marker changes are durable in checkpoints but do not alter geography or
appearance revisions.

## 8. Checkpoints (`checkpoint.rs`)

The save format is described in [Data and formats](07-data-formats.md). From the
simulation’s perspective, save/load round-trips:

- settings and exact time;
- world UUID and total water;
- marker;
- the physical bed;
- complete plate columns, rotations, tick, sea level and ocean volume;
- complete climate boundary, stores, lakes, ice, vegetation, carbon and
  representative state.

Loading validates bounds and reconstructs the mesh from the frequency. The test
`save_and_resume_weather_and_deep_time` advances both original and loaded worlds
through weather and deep time and asserts identical beds, carbon and climate
stores.

## 9. Reference parity

`tests/fixtures/legacy/` contains CSVs generated by the archived Kotlin physics
at seeds 31742 (frequency 1) and 60821 (frequency 2), for years 0, 500,000 and
2,500,000. `terra-core` includes tests that compare:

- cell centres, areas, corners and edge neighbours;
- initial terrain heights and continental fractions;
- drainage receivers and upstream order;
- bed heights, annual temperature, precipitation, ice, runoff, soil water and
  tree/grass fractions after geological steps.

These tests are the scientific regression anchor. They intentionally cover tiny
grids where every cell can be compared exactly; they do not prove that
frequency-35 visual results are unchanged.
