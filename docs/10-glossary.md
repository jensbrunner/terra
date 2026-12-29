# 10 — Glossary

## World and simulation

**Authoritative / physical** — The `terra-core` state that advances geology and
climate. It is the source of truth; derived terrain may add detail but cannot
change physical history.

**Bed** — Solid surface height in metres relative to the snapshot’s sea datum.
Negative values are below sea level. Bed excludes seasonal snow and sea ice, but
the canonical solid surface may add grounded ice.

**Solid** — Bed plus grounded ice displacement. Used for terrain geometry,
ground queries and collision.

**Sea datum** — The absolute radius offset of the sea surface, solved from the
requested liquid ocean volume. Snapshot bed values are relative to it.

**Geological step** — One tectonic update. Its length depends on mesh
resolution: `min(500,000, 25,000,000 / round(sqrt(cells/6)))` years. At frequency
35 it is 390,625 years.

**Tick / geography revision** — Number of completed geological steps
(`Tectonics::tick`), exposed as `WorldSnapshot::geography_revision`.

**Fidelity** — Climate integration mode. `Representative` uses seasonal means;
`Weather` integrates 60 intervals per year.

**World ID** — A UUID for a generated/loaded world, used for cache isolation and
marker identity. It is not derived from the seed and does not itself define
content.

**PlanetTime** — Exact simulation clock: `years` plus `millis_of_year` in a fixed
365-day calendar.

## Mesh and geography

**Icosphere** — The authoritative triangular simulation mesh. Frequency `f` has
`20 f²` cells; default 35 gives 24,500. Maximum 128.

**Cell** — A triangular icosphere element with corners, centre direction, area
and neighbours.

**Edge neighbour / vertex neighbour** — The first three neighbours share an
edge; additional neighbours share a vertex. Climate and drainage use edge
neighbours; some material and placement queries use the wider set.

**Shared-corner interpolation** — The rule that samples cell-centred fields
through shared corner averages, making values continuous across mesh edges.

**Cube sphere** — The six-face quadtree used for tile addressing and LOD. It is
independent of the physical mesh and levels run 0–19.

**TileKey** — `(face, level, x, y)` identity of a cube-sphere tile.

**Patch** — A drawable cube-sphere tile with stitching metadata
(`coarser_edges`, `corner_levels`).

**Cut** — The selected set of resident patches for a camera view.

**2:1 balancing** — Neighbouring patches differ by at most one level, so
stitching is bounded.

**Stitching** — Dropping edge vertices on the finer side of a level transition
so both sides share positions and normals.

**Origin rebasing** — Moving the rendering origin near the camera and expressing
meshes/entities relative to it, preserving `f64` geographic precision.

## Landscape reconstruction

**Macro terrain** — Geology-conditioned parent surface anchored to a `BedKey`.
It adds structural relief, fold belts, coasts, shelves and broad valleys.

**Conditioning** — Dimensionless descriptors derived from geology: deformation,
ruggedness, plateau, foreland, erodibility, regional grade and across-strike
tensor.

**Relief spline** — Cubic Hermite correction to the core’s centre/corner
interpolation, clamped and faded near coasts.

**Regional domain** — A level-8 cube tile with a nested 24/48/96 erosion
reconstruction and cached channels.

**Macro drainage** — The coarse named drainage graph over the structural bed:
basins, reaches and outlets.

**Basin** — A depression with members, a spill elevation and an outlet.

**Reach** — A directed segment between two physical cells in the named drainage
network. Identity is `(from, to)`.

**Outlet** — Where a basin drains to the ocean or closes internally.

**Boundary crossing** — A reach crossing a tile boundary; used to make adjacent
regional domains agree.

**Routing grade** — A hydraulic control elevation along a reach, not necessarily
the visible water level.

**Potential storage** — A channel whose bed lies significantly below its routing
grade, indicating a possible lake/pond. It is not automatically water.

**Regional channel** — A reconstructed channel corridor with reach/basin IDs,
grade, width, bank distance, water level and storage flag.

## Water and ice

**Ocean** — Water where the solid surface is at or below the sea datum.

**Lake** — Water held in a basin, capped at its spill elevation; derived from
physical `lake_depth_m`.

**River** — Inferred surface water where a regional channel has enough runoff,
no potential storage and little grounded ice. It is a derived representation of
flow, not a solved volume.

**Inferred discharge** — Runoff × contributing area / seconds per year, printed
for rivers.

**Grounded ice** — Land ice that raises the solid surface. Stored as mm water
equivalent, exposed as metres.

**Sea ice** — Frozen ocean surface; affects appearance only.

**Seasonal snow** — Weather-driven cover; affects appearance and albedo, not
solid height.

**Calving** — Removing grounded ice when its cell becomes ocean after a sea-level
change.

## Appearance and ecology

**EnvironmentSample** — Continuous climate/land sample: bed, temperature,
precipitation, runoff, cover, snow, ice, soil water and wind.

**EcologicalCover** — Visual fractions of forest, herbaceous, dry cover, rock,
soil, alluvium, snow and land ice. They sum to one and are independent of the
physical carbon/albedo budgets.

**Rooting** — Potential for plants even where water currently covers the site;
placement must still exclude wet locations.

**Orbital atlas** — Independent six-face, 12-layer cube texture holding land
reflectance/roughness and water colour/sea ice.

**Regional clipmap** — 128-texel land-only window on one cube face, baked beside
the global atlas for closer orbit; outside the window, on water and with no
clipmap committed the shader uses the global atlas.

**Palette version** — Version tag in `AppearanceKey`; changing it invalidates
cached colours.

**Revision key** — Dependency identity used to reuse compatible caches:
`BedKey`, `SolidKey`, `WaterKey`, `AppearanceKey`.

## Rendering

**Terrain worker** — Background thread that selects/builds tiles and bakes the
orbital atlas.

**Prepared cache** — Up to 128 MiB of built geometry retained for reuse.

**Staged upload** — Hidden meshes/textures uploaded in bounded per-frame chunks,
then made visible atomically at commit.

**Displayed cut / visible terrain** — The currently published geometry. It may
lag the simulation; the UI shows its own time.

**Inspection lighting** — A view-relative light used to make orbital surfaces
readable without pretending to be physical sunlight.

**Physical lighting** — Calendar sun derived from the simulated date, including
day/night.

**Sky fill** — Local ambient approximation from sun incidence and altitude.

**Cascade anchoring** — Snapping shadow cascades to planet texels to prevent
swimming under origin rebasing.

**Max** — Throughput mode: six terrain roots, coarse atlas, no vegetation/clouds,
lookup atmosphere, simulation-first.

## Vegetation and exploration

**Plant ID** — Stable `(world, version, block, slot)` identity.

**Block** — A level-16 cube tile with 16 × 16 plant slots.

**PlantKey** — Solid revision + tree/grass hash; controls regeneration.

**Draw offset** — Visual offset applied to distant trees so crowns meet the
displayed terrain while anchors remain canonical.

**Shelter** — A small local structure shown near the survey marker when the local terrain is refined.

**Survey marker** — A durable, deployable marker carried in snapshots and
checkpoints.

## Project terms

**Phase / Plan 01–10** — The landscape and appearance work programme summarised
in [Project history and results](09-history-and-results.md).

**Fixture** — A fixed seed, age, camera pose, viewport, sun and option set used
for reproducible captures.

**Visual lab** — The `--lab` driver that emits captures, logs, ray CSVs and
manifests.

**Legacy fixture** — A CSV exported from the archived Kotlin physics, used as a
scientific regression reference.

**Max workload** — The 20–80 Myr simulation window used for throughput
comparison.

**Nadir coverage** — Whether a downward ray from the flight path hits the
displayed terrain; used to verify streaming and LOD.
