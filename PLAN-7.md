# Terra — full native 3D rebuild

**Architecture, research, migration and implementation plan**  
**Baseline:** `f79fc431eeea7c4976345d6ce5ee6180095c79e2` (`out-of-tokens`, 3 December 2026)  
**Target:** a Rust application using Bevy and a specialized planetary renderer, developed directly on `main`.

## 0. Mandate to the implementing agent

Terra has outgrown its original Kotlin/KorGE 2D prototype. The user authorizes a full rebuild and will preserve the present state separately. You may replace or delete any existing implementation. Work directly on `main`; there is no requirement to maintain two production implementations or preserve the Kotlin build after the replacement is functional. Do not force-push, rewrite history, or discard unrelated user work. Inspect the actual checkout first, since it may have advanced since this review. Existing code and experiments are scientific and engineering reference material, not interfaces that must survive.

This plan is a proposal to an intelligent, independent engineering agent. Challenge every technical recommendation that fails a prototype, benchmark, or compelling simpler alternative. The selected stack is the recommended default, not a command to defend it regardless of evidence. The goal is the world, not Rust, Bevy, wgpu, a particular algorithm, or a prescribed directory structure.

### The vision

A single, persistent, procedurally generated Earth-like world, in which the user can watch planets evolve across billions of years, watch life and civilizations emerge, descend from orbit to an aircraft view, then to the streets of a medieval city and observe or participate in its daily life. Think of the systemic historical depth of Dwarf Fortress combined with physical planetary evolution and embodied 3D exploration. Buildings, people, cultures, settlements and nations should have histories that matter. The world should feel lived in, not like a sequence of unrelated procedural scenes generated for the viewer.

The eventual game should be able to represent everything from continents and watersheds to settlements, buildings, items, animals, animated characters, occupations, family relationships, institutions, political change, trade, and individual daily activities. It should support different physical, temporal and behavioural simulation fidelities without losing meaningful persistent identity. This is a very long-term aspiration, **not the feature list for the rebuild**.

### Immediate project scope

Rebuild a functional, native, genuinely 3D version of the physical planet simulator. Retain the proven scientific behaviour unless a deliberate, validated replacement is better; eliminate the accumulated rendering workarounds; establish the data and coordinate architecture needed for future ground-level exploration. Deliver an interactive application, not merely a collection of libraries. Include a small ground-scale integration experiment, but do not build a civilization simulator or open-world RPG yet.

The current application already offers approximately 3–4 million simulated years per wall-clock second on the user's observed workload. Preserve this as a performance goal for the **physical geological phase**; it is not a promise that a future densely inhabited world can preserve that rate while explicitly simulating every life. Establish paired baselines before replacing the implementation.

### Principles that are requirements, not optional implementation details

1. **One authoritative world.** What exists, what happened, what is owned and where it is located must not depend on what the player has looked at, rendering hardware or the order in which assets finish loading. Derived visual detail can be inferred from stable inputs, but once a fact becomes authoritative it must be retained and reconciled with the underlying world.
2. **Multiple scales, not multiple unrelated worlds.** Physical simulation resolution, temporal integration, landscape generation resolution, rendering LOD, active entity representation, and behaviour fidelity are distinct concerns. Refine a common state rather than regenerate unrelated alternatives.
3. **Simulation is independent of rendering.** Headless core; explicit time; bounded background jobs; immutable committed snapshots. No per-frame changes to authoritative physics just because a camera moved.
4. **Stable geographical identity.** No view-dependent canonical height, no erosion patch flashes, no camera-driven reseeding or reshaping of mountains. Visible ground, picking, collision, navigation and water agree within their documented approximation error.
5. **Extensible toward actual 3D inhabited worlds.** Ground coordinates and persistent IDs must not be based on screen coordinates, temporary engine entities, a single finite flat map, or a 10 km camera floor.
6. **Measure before optimizing.** Keep the system simple; use standard engine facilities first. Evaluate numerical correctness, visual quality, transitions, performance and maintainability separately. Avoid speculative general-purpose engines, excessive abstraction, and large parallel production implementations.

## 1. Repository audit and lessons to preserve

Source inspection at [f79fc43](https://github.com/jensbrunner/terra/tree/f79fc431eeea7c4976345d6ce5ee6180095c79e2). The latest pushed state at review time was that commit. I did not run the project. The most useful reference files are listed here so the rebuild does not accidentally discard important physical semantics.

| Existing area | What exists | Recommended disposition |
|---|---|---|
| `build.gradle.kts`, `gradle/libs.versions.toml`, `DesktopMain.kt` | Kotlin 2.3.21, KorGE 7.0.0-SNAPSHOT, JVM-only target, AWT/Swing window and OpenGL context, custom pacing | Replace with Cargo, Bevy/winit and native wgpu backends |
| `world/IcosphereSurface.kt`, `SphereGeometry.kt`, `PlanetScale.kt` | Frequency-based triangulated sphere, metrics, interpolation and geographic lookup | Port and validate topology and units; reconsider algorithms only if necessary |
| `world/TerrainGenerator.kt`, `TerrainNoise.kt`, `TerrainGenerationSettings.kt` | Seeded initial elevation and continental composition | Port behaviour or use a validated replacement; preserve repeatability |
| `world/Tectonics.kt`, `TectonicCrust.kt` | Material-frame rotating plates, projection, overlaps, accretion, gaps, contacts, deformation, rifting, buoyancy, erosion and sedimentation, ocean inventory | Port physical algorithms in small verifiable stages |
| `climate/*` | Seasonal thermal solve, diagnostic circulation, conserved moisture, weather episodes, representative deep-time climate/water, grounded ice, simplified CO₂ feedback | Port as the initial physical baseline, not a new climate redesign |
| `hydrology/*` | Priority-Flood, drainage topology, surface/lake water, soil and water budgets | Port with explicit units, directed-graph tests, lake/storage semantics |
| `world/World.kt`, `WorldSnapshot.kt`, `PhysicalGeography.kt` | Physical heights and vegetation fields with geography and cover revisions | Preserve the principle; remove raster-oriented data model assumptions |
| `simulation/WorldSimulation.kt`, `PlanetTime.kt`, `SimulationSpeed.kt` | Coupled physical stepping, separate time/calendar, speed mapping, representative fast climate | Preserve time semantics and coupling order; generalize without building a generic framework |
| `jvmMain/.../SimulationWorker.kt` | One owner of mutable state, atomic latest mailbox, speed controls, regeneration, save/load | Retain single ownership and latest-snapshot architecture; replace JVM synchronization |
| `WorldCheckpoint.kt`, `WorldSaveFile.kt` | Versioned binary saves (v7, reader supports v4–7), atomic replacement | New Rust save schema; legacy reader optional, reference export essential |
| `render/CanonicalLandscape.kt`, `LandscapeAmplification.kt`, `LandscapeAddress.kt`, `LandscapeRiverCorridors.kt`, `LandscapeWaterSurface.kt`, `LandscapeLakes.kt` | Fixed cube-sphere page identities, multiscale erosion, parent halos, cross-boundary hydrology, derived water | Preserve useful algorithms, redesign data contract around complete heightfields and ground-safe persistence |
| `render/GlobeFields.kt`, `GlobeRaster.kt`, palettes and `WindOverlay.kt` | Project global fields to display textures and overlays | Port useful interpolation and palette semantics; replace graphics implementation |
| `render/PlanetTerrain.kt`, `PlanetFragment.kt`, `PlanetSurfaceView.kt`, `PlanetCamera.kt`, `GlobeMapView.kt`, `RegionalLandscape.kt` | Complex procedural ray marcher; residual atlas; manual texture packing; mixed presentation/geometry and camera logic | Do not port wholesale. Replace with canonical geometry, 3D depth rendering and coherent tile lifecycle |
| `ui/AtlasScene.kt`, `AtlasUi.kt`, `TerrainSettingsPanel.kt`, `TileInspector.kt` | Simulation controls, settings, layers, inspector, scenic presets, input | Reimplement useful UX using Bevy/egui or Bevy UI |
| `src/jvmTest/...` | 17 test source files, ~84 KB, including physics, topology, conservation and rendering | Extract behavioural intent and reference fixtures; port useful tests, add missing invariants |
| `tools/plan6/*`, `PLAN-6.md`, `PLAN-6-RESULTS.md` | Extensive visual/DEM experiments, fixed camera/flight replays, CPU and GPU mesh probes, ray hierarchy, benchmarks | Archive or reference from git, selectively reuse fixtures and benchmark methodology, not the experimental renderer |

Source-size audit: roughly 532 KB of production Kotlin, of which 226 KB is climate/hydrology/world/simulation, 242 KB rendering/landscape, 60 KB UI, 4 KB other; additional ~84 KB tests and ~191 KB Kotlin probes. This is not a line count or migration estimate. It indicates that much of the project is already due for redesign and the scientific core is tractable to port incrementally.

### Physical semantics that must not disappear in a naive port

- Default frequency 35 yields `20*f² = 24,500` spherical triangle cells, with actual areas and edge distances. Radius approximately 6,371 km. Mean area ~20,818 km², characteristic square-root spacing ~144 km. Actual cell shapes differ. Keep area weighting and topology explicit, not a latitude-longitude raster with uniform cell area.
- `IcosphereSurface.stepYears(35)` is 390,625 years. Tectonic erosion scheduled roughly every 2 Myr (five steps at this frequency). Max at 3–4 Myr/s means ~8–10 geological steps per wall second. At such speeds detailed regional reconstruction has little useful lifetime.
- `WorldSimulation.advance` advances climate to each geological event, evolves slow climate, advances tectonics, applies erosion using preceding representative runoff on newly displaced relief, recomputes ocean volume/height, calves newly flooded ice, replaces world geography, and re-equilibrates climate. This is an intentional operator split. Change it only with an explicit numerical reason and tests, not because Rust scheduling makes another order convenient.
- Crust thickness is not surface elevation. Plate-local material and isostatic/buoyancy response matter; sediment must transfer consistently between columns and water inventory controls sea level. Don't turn interpolated world samples into independent material stores.
- `PlanetTime` uses complete years plus milliseconds within a 365-day year; total floating seconds are only a convenience. At billions of years a single double cannot preserve fine time. Port exact calendar and checked arithmetic; use signed/unsigned integers with defined epoch and calendar. This matters when daily routines eventually coexist with geological ages.
- Weather and deep-time climate are already distinct approximation regimes. The present `deepTime` mode changes physical integration depending on requested speed; it is not a guarantee of identical trajectories across all fidelity modes. Preserve explicit semantics and add validation at handoffs rather than pretend all mode changes are exact.
- Saves include tectonic tick/next plate ID, crust, rotations, climate state and water inventory. A seed alone is not enough to reconstruct an evolved world.
- The current global erosion is genuine authoritative erosion. Local reconstruction is separate visual detail. Avoid accidentally double-applying erosion to the physical model.

### Rendering lessons (do not relearn them)

The original single regional patch reset opacity on replacement, causing the terrain to visibly revert to fallback. The agent's later fixed-position tests confirmed the original problem and improved initial publication substantially. The prettier transient image was reportedly the older procedural fallback, not the overly softened initial erosion. Thus continuity alone does not prove quality.

The new canonical builder computes `finalBed` but publishes residuals, reconstituted through distance-dependent procedural terms in CPU/GLSL. Repeated evaluation, independently carved rivers, ray intersection recovery heuristics and packed atlases complicate both quality and performance. The latest raw GPU rasterizer experiments succeeded in rendering a full view via a camera-relative spherical cap, but compared against the same old distance-dependent function. Mesh and ray paths have different approximation errors. The mesh sometimes wins, sometimes loses once transitions and extra coverage are included. No benchmark proves rasterization intrinsically worse or better. Hierarchical ray intersection probe is useful as a reference; do not mistake its 30 km fixed-distance sampling of old terrain for a canonical new surface.

**Stop work on reproducing the old ray marcher's output.** Establish a new geometry contract and judge all implementations against that. The last Plan 6 results are evidence, not acceptance targets for the new architecture. A modern API will not fix the old representation by itself.

## 2. Selected technology stack and alternatives

### Recommended default

| Layer | Choice | Reason |
|---|---|---|
| Language | Rust (stable toolchain, pinned) | Native data layout, memory control, safe concurrency, strong systems/graphics ecosystem |
| Application/game engine | Bevy | ECS, 3D meshes and materials, animation, glTF assets, input, audio, windowing, lighting and extensible render pipeline; future inhabited world benefits from these |
| Graphics | Bevy's wgpu backend; native Metal on macOS, Vulkan on Linux/Windows, DX12 as appropriate | Modern cross-platform graphics and compute without maintaining our own raw Vulkan/Metal implementations |
| Shaders | WGSL, Bevy-compatible WESL for engine shader imports | Portable native compilation; Bevy 0.20 shader import system |
| UI | `bevy_egui` for atlas/inspector/debug controls, optional Bevy UI for in-world UX | Useful scientific visualization and easy interactive tools; don't introduce two UI systems until needed |
| Maths | `glam` or Bevy's compatible re-export; `f64` global coordinates | Numeric consistency and low overhead |
| Numerical parallelism | Rust threads + bounded Rayon pool where justified | Predictable worker ownership, no GC; no need for a giant async runtime |
| Physics | Later evaluate Avian or Rapier; local-space only | Avoid custom rigid-body engine; no physics dependency needed for initial orbital renderer |
| Persistence | Explicit versioned schema, serde where helpful, atomic files, optional zstd; later indexed store if needed | Scientific checkpoints and durable IDs independent of ECS serialization |
| Build/test | Cargo, rustfmt, clippy, release benchmarks, CI | Simple standard toolchain and headless verification |

Bevy 0.20 was released 8 October 2026. Its WESL integration supersedes the old Bevy shader preprocessor; plain WGSL without imports is still viable. The [bevy_egui releases](https://github.com/vladbat00/bevy_egui/releases) show 0.43.0 updating to Bevy 0.20 and 0.43.1 following. Treat these as compatibility leads, check actual Cargo resolution, pin selected versions in Cargo.lock, avoid mixing unrelated wgpu versions. Use engine re-exports for GPU types or exactly the compatible wgpu dependency. `big_space`'s published support table at inspection stopped at Bevy 0.19; use it as a design reference, not a mandatory 0.20 dependency. Check Avian/Rapier and all plugins at implementation time; no unsupported plugin should force a large engine downgrade for a feature we do not yet need.

Start with Bevy's default viable 3D pipeline and selectively disable unneeded features after profiling. Do not implement a second wgpu device, swapchain, or scene graph inside Bevy. Use custom `Material`/`ExtendedMaterial`, `Mesh3d`, and existing render assets first; where necessary use a dedicated Terra render plugin with Bevy's RenderApp, extraction, preparation and render scheduling APIs. Use the pinned engine's examples, not stale blog code. Integrate with ordinary PBR geometry, depth, shadows and cameras from the beginning. If the planetary renderer cannot integrate cleanly, compare Bevy + more custom pass against direct wgpu as a fallback. Do not choose direct Vulkan just to get compute; wgpu exposes the necessary baseline. Avoid mandatory hardware ray tracing, mesh shaders, bindless descriptors or other adapter-specific features.

### Alternatives
Direct wgpu is a credible fallback if Bevy's integration fails, but the eventual animated, interactive world benefits from Bevy's assets, PBR, ECS and animation. Direct Vulkan/ash would add device, swapchain and synchronization work without a demonstrated missing capability; native Metal via wgpu avoids a translation layer on Macs. Unreal, Unity and Godot are viable mature engines but require custom integration with a headless scientific core and planet-scale geometry. Kotlin + LWJGL would minimize the port, but the user authorized a comprehensive rebuild. Rust's superiority is an architectural hypothesis, not a measured speedup.

### Initial graphics gate

Before building lots of application code, prove a minimal native Bevy application can:

1. Start on Apple silicon with native Metal and, where hardware is available, Windows/Linux Vulkan (DX12 optional). Log adapter, backend, limits, supported formats and GPU timing features. Exercise resizing/HiDPI, close/reopen, error handling and frame pacing.
2. Render a standard glTF/animated object and a custom curved/displaced terrain patch in the same camera and depth target. A cube/person partially occluded by terrain should render correctly, cast/receive a sensible shadow, and share coordinates. Include a local-origin movement test.
3. Upload `R32Float` height samples, use exact `textureLoad` or explicit interpolation when float filtering is unsupported, and dispatch a small compute shader. Verify GPU/CPU results. Do not assume all features/formats are portable.
4. Render an egui overlay without hijacking world input; test keyboard/mouse focus and pixel scaling. Take a screenshot at fixed pose. Log ordinary CPU frame time and delayed GPU timestamps if supported; no blocking readback in timed frames.

A successful standard Bevy scene and minimal custom terrain integration are enough to proceed. No need for three competing engine prototypes unless the selected stack actually fails a gate.

## 3. Architectural boundaries

Suggested Cargo workspace (adapt freely; start with fewer crates if simpler):

```text
terra/
  Cargo.toml
  Cargo.lock
  rust-toolchain.toml
  AGENTS.md
  crates/
    terra-core/           # NO Bevy, graphics, windowing or camera dependencies
      src/{math,mesh,time,world,tectonics,climate,hydrology,simulation,checkpoint}/
    terra-landscape/      # CPU generation, geographical addressing, terrain/water contracts
      src/{address,reconstruct,drainage,surface,cache}/
    terra-app/            # Bevy app, renderer plugins, local exploration, UI
      src/{camera,terrain,atmosphere,water,overlays,local,ui}/
      assets/shaders/
    terra-cli/            # headless simulate, export, compare and benchmark
  tests/fixtures/         # small, versioned reference inputs/outputs
  docs/                   # brief design decisions, research references, benchmark results
```

`terra-core <- terra-landscape <- terra-app` in dependency direction; app can directly depend on core, CLI on both core and CPU landscape. A separate renderer crate is optional; do not create it unless it improves boundaries. A later `terra-society` can use core's IDs/time/geographic contracts without importing Bevy. Bevy ECS is appropriate for **active, instantiated local world objects** and rendering entities, not for storing every numerical cell or every inhabitant of a planet as a runtime Entity. Headless core may choose a compact ECS for future persistent social data if useful, but no engine coupling. Persistent records use stable domain IDs, never `bevy::Entity`.

A schematic dependency/data flow:

```text
  user commands (pause, speed, seed, save, future world actions)
                    |
  simulation owner (physical state, clock, scheduler, authoritative records)
                    |
              committed WorldSnapshot
                    |
       +------------+----------------+
       |                             |
  analysis fields              landscape workers
  maps, metrics                immutable input -> canonical surfaces
       |                             |
       +------------+----------------+
                    |
  Bevy app: camera, render selection, active local entities, UI, input
                    |
           one Bevy/wgpu graphics pipeline
```

Simulation consumes explicit authorized commands, not a camera transform or graphics cache. A future active local simulation sends validated actions/deltas to the authoritative owner; there must not be two mutable owners of the same item/person/household. Renderer may interpolate presentation state but does not invent authoritative changes. Local entities are projections/leases of records, with their own transient animation state. More on future handoffs in section 9.

### Data layout and units

Use compact primitive arrays and typed indices. Prefer `Vec<f64>` or `Box<[f64]>` for scientific fields, `u32` indices and compact fixed arrays/CSR for adjacency, and `f32` visual buffers where precision permits. Profile array-of-structs vs struct-of-arrays; do not make all data SoA dogmatically. Keep dimensional units explicit (`height_m`, `area_m2`, `runoff_mm_per_year`, `discharge_m3_s`, `volume_m3`, `rotation_rad`) and use newtypes at dangerous API boundaries. Measure area-weighted conservative transfers for extensive quantities. Interpolate intensive quantities differently from volume and mass. No dependency on old `width`, `height` map-pixel coordinates in authoritative models.

Immutable `WorldSnapshot` contains epoch/generation, exact simulation time, geography revision, climate-normal revision, live appearance/water/ice revisions, shared mesh/topology, read-only physical fields, plate state summaries and whatever drainage graph is necessary. Use `Arc`-shared slices for unchanged fields rather than clone full arrays each frame. A single latest-value mailbox (e.g. `ArcSwap` or straightforward mutex/channel) can drop superseded presentation snapshots. Save requests and future causal commands must be reliable, ordered, acknowledged; do not use lossy mailbox for those. Snapshot publication at a bounded wall-clock cadence, independently of simulation steps.

## 4. Rebuild physical simulation without throwing away its science

### 4.1 Reference baseline before deletion

User is preserving the previous checkout; you do not need a maintained legacy branch or duplicate source tree in main. Still, **capture executable reference data before removing Kotlin build files**, or use the saved checkout/git worktree at the baseline commit. Existing instructions in `AGENTS.md` use `gradle compileKotlinJvm` and `gradle runJvm`; respect existing environment constraints. The README currently says the agent does not edit it; leave it alone unless the user authorizes changing it, and put new run instructions in AGENTS.md/docs. Update AGENTS.md to Cargo instructions when the build changes.

Capture small, self-describing fixtures from the Kotlin reference with seed, settings, frequency, units, step schedule, compiler/runtime version and commit. Store binary arrays with a documented endianness or compact JSON for small cases; avoid huge checked-in screenshot dumps. A simple export tool can be used temporarily. Record seed 31742 and 60821 (existing flight tests), small frequencies 1/2/8 and default 35. Choose additional varied seeds. Capture topology/areas/neighbours, initial geometry/plate state, crust/material/sea-water ledgers, climate season arrays, drainage receiver/order/runoff and checkpoints at known times, short-step and deep-time results, and fixed-pose terrain/camera data. Preserve representative realistic DEM fixtures only where license and size allow. Existing tests are valuable, but do not rely only on tests that compare final rendered RGB.

Benchmark old version after warm-up with equivalent seed/frequency, same fixed simulated duration and hardware: headless and interactive orbit/aircraft, Max, realtime, paused. Use existing `MaxSpeedProbe`, `InteractiveMaxProbe`, fixed flight route probes as references. Record p50/p95, allocation/memory and actual simulated years completed, not a peak label. If baseline cannot be run due environment, state it and use reported 3–4 Myr/s provisionally; do not claim paired speedup.

### 4.2 Migration sequence and verification

1. **Time, math and mesh.** Reimplement exact calendar (years + subyear integer ticks, or checked `i128` nanoseconds with defined calendar), spherical topology, area/distance, geographic lookup, reproducible rotations and random source. Port unit tests and compare vertex/cell mappings. If changing cell ordering, explicitly map fixtures. `f64` positions in metres; no renderer-specific normalization in physical core.
2. **Initial world and tectonics.** Port generator, material columns and plate-local rotation, projection, overlap resolution, gap filling, accretion/rifting, contacts and deformation. Match short-step state within documented tolerances. Keep stable plate IDs, never infer IDs from current vector indices. Validate nonnegative thickness, finite values, area and inventory accounting, valid geometry, meaningful continent survival and changing plate boundaries. Preserve actual old model behavior first; record intentional differences separately.
3. **Hydrology and erosion.** Port Priority-Flood and receiver graph with upstream-first order; identify true terminal basins and spill links. Route in SI with correct cell-area/discharge factors; preserve existing effective normalized erosion constants if reproducing baseline. Distinguish filled routing elevation from actual bed. Port sediment redistribution and sea-level calculation; profile existing `depositFan` worst-case search. A faster solver may replace it later if equivalent or demonstrably better. Test mass/water balance before/after isolated operations and full coupled steps. Do not change both tectonic mechanics and erosion law simultaneously during parity work.
4. **Climate, ice, vegetation.** Port diagnostic atmospheric winds, seasonal energy balance, moisture and surface water inventories, soil, vegetation cover, grounded ice and slow CO₂ feedback. Preserve representative fast-climate and ordinary weather paths with their explicit state handoff. Verify seasonality, area-weighted temperatures, vapor/water conservation, runoff, ice/ocean coupling, and convergence in long fast-forward. Keep detailed new ocean dynamics, carbon cycle and biogeography for later research.
5. **Coupling and worker.** Implement exact stepping with fixed geological quantum and boundary events, as described in audit. Provide a synchronous `advance_to(target, fidelity)` API that runs without engine and a single-owner interactive worker. Pausing does not advance physics. Max means run the next permitted quantum whenever ready, not `dt=∞`. Paced speed can accumulate target time with bounded catch-up and expose actual achieved pace; never silently discard elapsed time or skip physical events. Distinguish simulation state from rendering interpolation.
6. **Checkpoint.** Write/read versioned full authoritative state, including RNG state or explicitly defined counter-based streams, scheduler progress, inventories and revisions. Re-run from a checkpoint to compare continuous evolution. Atomic temp file + replace, clear corruption/version errors and bounds on allocation. Existing Kotlin binary reader compatibility optional; the user saved old state and did not request importing it, but an exporter can preserve a particular evolved planet if desired. Do not auto-overwrite `~/.terra/world-v7.terra` with incompatible format.

### 4.3 Scientific verification philosophy

Rust's math, standard random generators, floating-point contraction and parallel reduction ordering will differ from Kotlin. Do not promise bit-for-bit identical continents over a billion years after tiny numerical changes. Use deterministic stable ordering and explicit RNG algorithm for reference tests; compare short-horizon state and conservation with tolerances justified by physical units. Compare distributions and long-run behavior across multiple seeds. For stochastic kernels use injected draws or common fixture random sequences if parity requires them. Never use Rust `HashMap` iteration order as a causal random seed or update ordering.

The authoritative simulation should be reproducible for identical inputs, algorithm versions, event order and fidelity schedule on a documented target; cross-platform bitwise parity is optional and must be measured, not presumed. Compare trajectories at identical model times rather than wall-clock duration. Parallel reductions that affect branching decisions may need stable chunk/reduction order. Keep strict conservation tests for mass/energy/water where modeled; be honest about existing heuristic processes that aren't conservative.

### 4.4 Future physical improvements, deliberately not part of language port

Once equivalent baseline runs, research faster coarse erosion (Braun & Willett's downstream implicit stream-power pass, Yuan et al. deposition), dynamic oceans with low-cost heat transport, richer biosphere, reservoir geochemistry, and physical weather at slower speeds. Do not add any of these while debugging the language port. Porting a scientifically imperfect but tested model is useful; it can then be improved in isolation. Preserve performance headroom rather than immediately increase global resolution.

## 5. Planetary coordinates: design for orbit to ground, not just 10 km

The old 10 km camera floor is a temporary limitation, not a design principle. Initial visual success still means a beautiful aircraft view; the rebuilt geometry must also allow later walkable local landscapes. An early ground-level integration probe is necessary because float precision, collision, camera and terrain interfaces become more difficult at human scale.

### 5.1 Authoritative positions and reference frames

- Use planet-fixed Cartesian `f64` metres and explicit frame ID (planet-centered, local tangent, future moving object reference). `DVec3`/`DQuat`, normalized unit vectors, conversions to/from latitude/longitude for UI only. Never store a building/person as an engine `Transform` or terrain LOD tile index alone.
- Surface anchors use stable geospatial coordinates plus altitude/reference type (absolute radial height, ground-relative, building-local). Do not confuse instantaneous sampled ground with authored absolute position. A future settlement can have a tangent east/north/up frame with its own persistent ID; buildings and local nav/collision use that frame, with deterministic transform to planetary coordinates.
- Define handedness, face axes and winding explicitly. Existing cube faces share axes but some have opposite winding; test normals and cross-face edge orientation. Handle poles/antimeridian without singular local frames; choose deterministic tangent basis including pole fallback. Gravity is radial at planet scale, approximately constant downward in a small tangent region.
- Render camera-relative `f32`, subtract in f64 before conversion. For terrain tile vertices use local offsets plus f64-computed tile origin relative to floating origin. Do not subtract two Earth-radius f32 vectors in the shader; at radius 6.37e6 m spacing is roughly 0.5 m, unacceptable for nearby characters. Tile curvature must be represented locally, including high-precision basis/offset calculations. Test cancellation and vertex jitter with camera moving centimetres in local space.
- A moving floating origin is a presentation/physics coordinate rebase, never change persistent identity or geography. Rebase all active entities, camera, terrain, lights, collision/nav and temporal-history buffers coherently. Reset/reproject temporal history when the origin changes. If using `big_space`, verify compatible version and behavior; a small explicit origin system is enough for initial scope.

### 5.2 Cameras and depth

Use Bevy's 3D camera and projection as much as possible. Provide orbit/arcball or free planetary view, smooth descent, aircraft tilt/heading, and an initial walking/free-fly local camera. Use stable absolute camera position on terrain publication; clearance derived from the committed collision/reference surface, never force eye position to jump with asynchronous refinement. Terrain-aware zoom/picking should match displayed geometry within documented error. Ground camera speed and near plane must adapt sensibly to altitude; avoid orbital near plane cutting nearby objects. Investigate Bevy's reversed-Z projection/depth conventions and compatible `Depth32Float` before inventing custom depth transforms. If a multi-frustum or logarithmic depth solution becomes necessary, integrate with shadows, transparency, standard meshes and atmospheric depth; start with one ordinary compatible camera/depth pipeline. Use actual world distance reconstructed from the projection, not raw depth as physical metres.

At ground level, terrain may eventually include caves, bridges, overhangs, mines and building foundations. A heightfield cannot express all geometry; keep it as the broad terrain foundation and allow local meshes/volumes and explicit persistent edits. No need to implement voxel terrain or caves in the rebuild. The data model must not assume a single ray intersection with solid ground describes every visible object.

## 6. Canonical landscape: one physical substrate from orbit to ground

### 6.1 Explicit distinction between scales

The icosphere is the authoritative numerical grid, not the visible geometry. Use a fixed geographic hierarchy for reconstructed terrain. A cube-sphere quadtree is the recommended baseline because the existing landscape implementation already has cube-face addresses, and the scheme supports complete globe coverage and regular height rasters. Do not make the rendering hierarchy the only storage format for all future entities.

| Representation | Candidate physical spacing | Intended role |
|---|---:|---|
| Authoritative icosphere | ~100–150 km default characteristic spacing | Global geology, climate, hydrology and future biosphere |
| Global rendered base | ~20–100 km | Continuous planet, always available, cheap at Max |
| Macro landscape | ~1–4 km | Broad mountain structures and major catchments |
| Regional landscape | ~100–500 m | Individual mountains, tributaries and landforms |
| Aircraft foreground | ~25–100 m | Fine ridges, gullies, river valleys, vegetation patches |
| Ground-level substrate | ~0.5–5 m where justified | Walkable slopes, riverbanks, small landforms, local construction |
| Materials, geometry instances | centimetres to tens of metres | Rocks, plants, building surfaces and individual objects |

Illustrative resolutions, not fixed mandates. Ground-level terrain is not a reason to simulate erosion at 0.5 m across the entire regional watershed. Refine geomorphology at meaningful scales, then add stable conditioned detail, materials and local modifications where appropriate. Terrain generation, mesh tessellation, collision and visual texture resolutions can be independent approximations of the same canonical data. An Earth-sized global raster at 50 m would require ~204 billion samples, ~408 GB even at 16 bits per sample; never allocate this.

### 6.2 Define an actual terrain contract

A terrain revision is an immutable physical/geological input and a declared landscape-generator version. Define solid height `H_G(p)` for a geographic point `p` at revision `G`. Each supported level is a sampled, specified interpolation approximation of it. No dependence on camera position, view distance, current FPS, weather frame, selected map layer or residency. Fine reconstruction may be unavailable, so a coarser approximation is displayed; refinement changes only previously unresolved detail within explicit bounds. Do not promise that finite samples completely specify true natural terrain; this is the canonical modeled surface, not a claim to know every historical rock.

A useful output type, illustrative rather than a fixed ABI:

```rust
pub struct TileKey {
    pub face: Face,
    pub level: u8,
    pub x: u32,
    pub y: u32,
}
pub struct LandscapeRevision {
    pub world_id: WorldId,
    pub generation: u64,
    pub geography: u64,
    pub conditioning: u64,
    pub generator_version: u32,
}
pub struct BedTile {
    pub key: TileKey,
    pub revision: LandscapeRevision,
    pub samples_per_edge: u16,
    pub bed_m: Box<[f32]>,
    pub min_m: f32,
    pub max_m: f32,
    pub geometric_error_m: f32,
    // Derivable or separate fields: material, sediment, drainage, bounds.
}
```

Use complete absolute bed heights initially. Residual compression relative to a canonical, compatible parent is fine later, but not residuals added to a separate distance-dependent procedural function. `CanonicalLandscapeBuilder` currently already computes `finalBed`; use that as a porting lead, not assume that it is the final desired output. Audit any later legacy channel carving or extra shader displacement when constructing an equivalent explicit reference. Freeze a world revision and sample all generation inputs consistently. Use `R32Float` storage initially; use manual bilinear loads if filterability is unavailable. Consider compact normalized/integer heights after error/format tests; at 1 m integer quantization signed 16-bit covers about ±32.8 km, but future ground collision may need finer resolution, offsets or local higher-precision storage. Never silently saturate.

Distinguish bedrock/solid bed, surface sediment, live water level and wet footprint, grounded ice thickness, temporary snow, vegetation and other appearance. A lake's level should not force a geological heightfield rebuild; changing ice thickness may affect visible ground/physics, but must be represented with the same revision semantics as its authoritative state. Displayed glacier surface can be bed plus ice thickness, subject to realistic smooth geometry. Keep derived bed, current water and solid visible surface queries separate. Future local buildings, mines, foundations and earthworks are not just procedural noise: they are explicit persistent changes layered over or incorporated into the underlying canonical substrate.

### 6.3 Hierarchical generation and continuity

Use parent/child dyadic addresses, shared cube-face orientation and exact shared edge sample mapping. A parent stores broad landform and drainage context. Child adds detail; filtering fine data back to parent should preserve broad hypsometry, coastline and major watersheds within tolerance. Do not lock every parent sample so rigidly that unnatural plateaus or ridges emerge. Instead, distinguish parent interpolation, explicit shared boundaries and coarse low-frequency constraints. Select a representation with consistent triangulation and interpolation. For heightfields, a piecewise triangular interpolant is simplest for matching raster mesh, CPU picking and collision at full grid resolution. Bilinear interpolation is also viable, but differs from two planar triangles per cell; define and measure that error rather than comparing inconsistent surfaces as if exact.

The current fixed 128×128 addresses per cube face correspond to one useful level of this hierarchy. Reuse the projection and shared hydrological ideas; replace fixed-size page addressing and single far-field cap with a coherent spatial tree. Use generation domains larger than rendered tiles: a watershed or macro patch may be solved once and split into multiple render pages. The simulation/reconstruction resolution is independent of render-patch size. Fixed generation keys include world/epoch, immutable geometry/conditioning revision, generator version, parent/boundary contract and address; avoid relying on object identity or current weather. Keyed randomness (stable integer hash or explicitly seeded streams) must be independent of request order, thread count, arrival route and cache eviction.

Independently eroded rectangular domains can disagree even with identical seeds. Use a parent drainage skeleton, prescribed outlet elevations and river crossings, incoming discharge from exterior catchments (without double-counting local rain), true ocean/lake/closed basin semantics, overlapping solve halos and deterministic shared boundaries. A halo is not a substitute for missing upstream river flow. Existing `LandscapeRiverCorridors.kt`, `transferExteriorRunoff`, `macroInflow`, `landscapeWaterSurface`, shared lake IDs and parent-domain reconstruction are useful starting points. Test cross-face boundaries, confluences, mixed LOD and neighboring domains. Feathering every boundary toward low-detail procedural terrain can produce a visible geographic grid of weak morphology even when edges match. Measure roughness/drainage near seams, not just height equality.

### 6.4 Erosion and terrain quality research

The existing global erosion is authoritative; regional reconstruction infers fine detail. Port the useful existing multiscale algorithm as a baseline, compare actual raw heightfields and drainage against research and real DEMs. Do not merely borrow heuristic constants or hide bad relief with shaders.

- [Schott et al., Terrain Amplification using Multi-Scale Erosion, SIGGRAPH 2024](https://h-schott.github.io/p/mserosion/), [DOI](https://doi.org/10.1145/3658200), [source](https://github.com/H-Schott/MultiScaleErosion). Primary candidate for constrained multiscale fluvial/thermal/depositional amplification. Reference requires OpenGL 4.3 compute; verify license, port relevant stages to WGSL or CPU rather than its GUI.
- [Tzathas et al., Physically-based analytical erosion for fast terrain generation, 2024](https://doi.org/10.1111/cgf.15033), [project](https://www-sop.inria.fr/reves/Basilic/2024/TGSC24/). Analytical stream-power transients and multigrid iteration for effective terrain age without explicit geological-time loops.
- [Cordonnier et al., Large Scale Terrain Generation from Tectonic Uplift and Fluvial Erosion, 2016](https://doi.org/10.1111/cgf.12820). Uplift-conditioned macro-landforms; crust age is not landscape age. Any new history fields must move with material and be checkpointed.
- [Real-time Terrain Enhancement with Controlled Procedural Patterns](https://doi.org/10.1111/cgf.14992). Structured residuals for Max fallback/subgrid details; do not add high-amplitude generic noise that erases valleys.
- [Braun & Willett (2013), implicit stream-power solver](https://www.sciencedirect.com/science/article/pii/S0169555X12004618), [Barnes et al., Priority-Flood](https://doi.org/10.1016/j.cageo.2013.04.024). Given fixed receiver graph, n=1 in `dz/dt = U - K A^m S^n` permits downstream-first solve `a=dt*K*A^m/L`, `z_new=(z_old+dt*U+a*z_receiver_new)/(1+a)`. Reroute after changes, avoid incision on virtual uphill links, never apply uplift twice or equate surface incision with crust removal. O(N) incision does not imply O(N) whole routing/erosion or unlimited timestep accuracy.

Prototype a mountain and coastal/lowland region. Constrain macro relief, alternate routing and incision, hillslope transport and deposition, introduce progressively finer conditioned residuals, reroute final bed and export drainage and materials. Vary climate, substrate, uplift and maturity; compare grayscale hillshade, drainage and real DEMs before lighting. GPU local stencils (procedural sampling, normals, diffusion, error/min-max reductions) are good candidates; routing, basin flood and accumulation may remain simpler/faster on CPU. No mandatory GPU readback in the global solver. Fine ground-level detail can use stable conditioned geometry instead of erosion at every metre.

### 6.5 Terrain residency and speed-aware work

Maintain separate states for requested, building, ready, resident, pinned/displayed. Worker output immutable; upload on the render lifecycle and publish only when ready. Old resident pages are retained while needed; unrelated completion never clears displayed terrain. Prioritize missing visible foreground, prefetch probable neighboring pages, add hysteresis, bounded LRU and cancellation. Do not continually restart generation on camera movement. Pin required parents and active local terrain. Store low-cost coarse coverage always; refine spatially where appropriate. A return to a location at the same revision must yield the same terrain regardless of cache history. Cache is derived and disposable; authoritative edits are not.

At Max, cancel/suspend expensive optional regional jobs and avoid new work, excessive uploads and optional GPU compute. Render a cheap coarse planet; refine only if meaningful life of geography exceeds build and upload time by a margin. Realtime and paused allow local generation. Intermediate speed policy can estimate revision lifetime, visible projected error and costs; do not key solely on a named speed threshold. No queue of every old geography revision. A late result from old generation/parent cannot publish. If a geological revision supersedes displayed data, transition deliberately to a coherent new epoch; do not mix unrelated continents. During actual geological change movement is expected; distinguish that from arbitrary camera-driven morphs. At ground level, pin the collision surface and persistent modified terrain; terrain refinement that would change occupied land/buildings requires an explicit authoritative event or resolution of a compatible visual approximation, not spontaneous geometry shifts.

Raw budget example: 513² R32Float height samples ~1.05 MB, eight float scratch fields ~8.42 MB, excluding halos, extra resources and engine overhead. Use bounded caches and worker scratch pools; initial 64–128 MB geometry/cache and similar bounded scratch budgets are experiments, not fixed requirements. Report actual CPU/GPU allocation and resource residency. Keep global simulation unaffected by landscape CPU/GPU contention; no unnecessary GPU compute at Max.

## 7. Rendering architecture: Bevy-integrated spherical terrain

### 7.1 Establish a clean baseline first

Create a genuinely 3D sphere/terrain using ordinary Bevy meshes and a standard directional light. Initially CPU-generated meshes are acceptable (and easier to verify) if their local precision and LOD work. Add custom vertex height sampling/reusable grids when measured costs warrant it. This avoids repeating the previous probe's expensive procedural vertex function. An erosion job produces complete terrain; shader samples terrain and handles visual appearance. Do not reimplement large parts of Bevy's PBR or its render scheduling without a specific need. One graphics device, one scene depth convention, one application lifecycle.

Use standard glTF meshes for trees/rocks/buildings/animated test character, compatible material/light pipeline. Custom terrain must integrate with default depth and shadow passes: a displaced vertex shader used only in color pass but not in depth/shadow will fail. Set conservative AABBs for displaced geometry (Bevy's automatic AABB sees the un-displaced mesh). If using custom phases, check visibility/extraction, draw ordering, HDR targets, depth formats/MSAA, shadow and prepass variants. Disable incompatible effects initially rather than silently get wrong depth. Make shader and layout types explicit; bytemuck and well-defined alignment for GPU buffers, no raw layout assumptions across Rust/WGSL. Query device limits and `TextureUsages`; don't depend on desktop-only formats/features unless gracefully fall back.

### 7.2 Unified spherical quadtree rendering

Start with six cube roots and recursively choose visible leaves. Coarse parent geometry remains resident so the world never has holes. Prefer one geographic partition rather than overlapping camera-relative spherical cap and local pages with stencil masks. Draw ordinary depth-tested geometry that shares consistent parent/child borders. Start with 33×33 or 65×65 reusable grids per render patch, independent of generation-domain grid size. Use frustum and conservative horizon culling; include min/max elevations, planet curvature and tile bounding volume. Do not cull a high mountain merely because its sea-level point lies below horizon.

Estimate geometric error from actual fine vs coarse approximation and spherical curvature, not grid spacing alone. For approximate projected error `e_pixels = f_pixels * error_m / d_m`, use conservative distance to a bounding volume and account for oblique silhouettes. Compute error per subpatch or hierarchical node; split when error exceeds a threshold, merge with hysteresis, impose bounded draw/resource budget and prioritize foreground. Start with 1–2 px target error as experiment, not guarantee for grazing rays. An initial simple regular mesh works; compare adaptive RTIN/MARTINI or simplification only if measured geometry cost warrants. Don't allocate millions of unique vertices per frame. Avoid requiring mesh shaders/GPU-driven draw selection for the first implementation.

Parent-to-child refinement: child starts as exact parent triangles (not merely interpolating unrelated sampled heights); use compatible morphing and common edge tessellation. Restrict neighbor level differences, stitch edges with reusable index patterns or use skirts as temporary safety only. Skirts should not mask real terrain/water/collision discontinuities. At cube-face borders, validate shared edge orientation, corners, normal gradients and mixed levels. Parent fallback when children missing: keep parent or render nonoverlapping child/parent subregions with correct ownership; never double-render unrelated surfaces with stencil tricks. Validate same-camera publication and moving paths. On arrival, geometry must not suddenly reset to old fallback; on zoom, small details emerge rather than entire mountain masses change.

Relevant prior art: [Losasso & Hoppe, Geometry Clipmaps (2004)](https://hhoppe.com/proj/geomclipmap/), [GPU Gems implementation](https://developer.nvidia.com/gpugems/gpugems2/part-i-geometric-complexity/chapter-2-terrain-rendering-using-gpu-based-geometry), [CDLOD](https://github.com/fstrugar/CDLOD), [Cesium Quantized Mesh](https://github.com/CesiumGS/quantized-mesh), [Mapbox MARTINI](https://github.com/mapbox/martini). All suggest useful techniques; no obligation to implement every one. Clipmaps are an attractive resident representation but not a replacement for stable geographic generation keys. RTIN can reduce triangles in smooth terrain, but seam constraints and curved coordinate error need care. The unified quadtree is a starting choice, not a promise it will win.

### 7.3 Picking, collision and scientific overlays

Use Bevy mesh/raycast facilities or CPU hierarchical terrain bounds to query displayed geometry. `FlightHierarchyProbe.kt` is a useful reference for min/max height hierarchy and ordered traversal, [Tevs et al., Maximum Mipmaps](https://doi.org/10.1145/1342250.1342279) for acceleration; don't port its old view-dependent sampling. For exact ground collision use canonical triangulated surface at chosen collision LOD and same interpolant. A CPU ray oracle can compare with GPU depth; distinguish canonical approximation error from renderer error and compare projected silhouette and depth. The old heuristic ray marcher is not ground truth. Select visible surface (terrain, water, ice, entity) with appropriate query semantics. Analytical inspection of a physical cell is a separate geographic lookup, not a claim that every local procedural rock exists in the coarse model.

Map layers can sample the same global fields on the 3D surface or use a cheap analytical globe/2D projection view if desirable. Preserve meaningful palettes/legends: elevation, plates, boundaries, age, temperature, precipitation, winds, ice, runoff, hydrology. Keep overlays independent of terrain geometry and refresh only when corresponding snapshot revisions change. Ground units and dates must be intelligible. Render simple lines/decals with robust depth; no need for legacy raster mapping constraints. Support screenshot capture at specified seed/time/camera for comparisons.

## 8. Visual world: coherent materials, water, atmosphere, vegetation

Initial goal is a beautiful planet from space and aircraft altitude, with a small ground-level test, not finished photorealistic assets. Use Bevy's standard PBR/lighting where possible. Local cover should follow slope, curvature, height above drainage, sediment, geology, climate normals, elevation-adjusted temperature, ice and exposure. Forests have irregular edges and canopy structure, exposed rocks follow cliffs, floodplains align with rivers; do not paint uniform noise-tinted land. Use filtered normal/material detail at scales below geometry. No agricultural fields before civilization. Near ground, stable keyed vegetation/rock instances; distant canopy proxies. If an interactable tree is cut later, persist that authoritative edit instead of respawning it on tile reload.

Use the final drainage network rather than carving independently in a shader. Preserve major parent crossings, connected lakes, monotonic channel surfaces, bank and floodplain geometry, filtered unresolved river coverage. Render explicit spherical sea, lake and river surfaces with depth, absorption, Fresnel and shoreline based on canonical bed. Keep bathymetry independent. Grounded ice thickness should displace the visible surface rather than only color it. Live water and seasonal snow are separate revisions.

Evaluate Bevy atmosphere features before writing custom sky. [Hillaire 2020](https://doi.org/10.1111/cgf.14050) and [Bruneton/Neyret](https://ebruneton.github.io/precomputed_atmospheric_scattering/) offer efficient planet-aware scattering from ground to orbit. Stable physical sun, linear HDR, correct depth composition for terrain, water, objects and characters, tone mapping and anti-aliasing. Test low sun, dark side and atmosphere limb. Later clouds can use bounded volumetric ray marching, depth occlusion, shadows and temporal accumulation. Ray techniques are legitimate for participating media and terrain queries; only the heuristic solid-terrain ray marcher is slated for replacement. No mandatory path tracing, mesh shaders or Solari.

## 9. Foundations for the long-term living world (design now, implement incrementally)

The user's far-future goal changes architectural boundaries, not the initial feature list. Do not implement a full civilization simulator in this rebuild. Preserve the ability to add one without another rewrite.

### 9.1 Independent spatial, temporal and behavioural fidelity

Physical timestep, spatial field resolution, agent behaviour and rendered representation are distinct. A location and person have persistent meaning; computation can vary. At geological Max, use coarse physics and future evolutionary proxies, not hours of weather. At centuries/s, demographic and political events; years/months/s, harvests, households, trade, population and life events; days/hours/s, work and travel events; real time, nearby detailed behaviour, animation and collision. Remote world continues at appropriate abstraction. Fast-forward is explicit model approximation (analytic jumps, representative cycles, aggregated rates, scheduled events), not simply huge dt. Document handoffs and fidelity schedules. Max in a mature inhabited world need not be 3–4 Myr/s: preserve target for the physical planet and expose actual rate as complexity grows. Do not promise exact simulation of every biography or exact equivalence across different approximation schedules.

### 9.2 Durable identities and records

Use stable typed domain IDs scoped to a world (persons, households, buildings, settlements, items, polities, events as introduced), never Bevy Entity or mutable tile/vector indices. IDs survive serialization, unloading, region changes and movement; no accidental reuse. Retain historical/tombstone records where references require it. Persistent person record may contain birth/death, home, kinship, occupation, relationships, resources, obligations, activity and location/route. Nearby engine entity is a projection/lease with local transform, animation, physics and controller; despawning does not delete the person. A return after decades should reveal aging, migration, descendants, death or actual change. Items and buildings have durable ownership and lifecycle too.

Earth-scale population cannot assume rich explicit histories for every individual. Use compact individuals for meaningful simulated people and population cohorts/households where necessary. [Dwarf Fortress's historical figures](https://dwarffortresswiki.org/index.php/Historical_figure) are useful precedent. Deterministic materialization must respect totals, lineage, known history and prior commitments; consume an existing population slot, not manufacture additional people/wealth. Promote encountered/important people to durable records as appropriate, without erasing known facts. Do not misrepresent inferred unobserved backstory as exact simulated past.

### 9.3 Fidelity transition protocol

One authoritative owner, not competing global and local simulations. Future local control submits validated intents/deltas or uses versioned execution leases. On a traveller's promotion, evaluate progress on committed route, preserve destination/time/ownership/inventory and begin local motion. On demotion reconcile remaining travel into an event, preserve changes, cancel/retire outstanding scheduled events by token, never resolve purchase/arrival twice. Define ordering by time, priority and stable ID, keyed RNG substreams. Don't create one heap event per person per minute. Start with current geology/climate scheduler, not generic simulation DSL; introduce discrete events as actual needs emerge. Test repeated promotion/demotion, identity/stock/ownership conservation, no duplicate events, save/reload and time-jumps. Visibility may select representation or approximation but cannot erase authoritative facts; an intentional player action is an explicit causal command.

### 9.4 History and persistent geography

Keep distinct current state, checkpoints, selected historical records/metrics, disposable derived caches. Initially record global metrics (sea level, ice, temperature, CO₂, land area) periodically if useful. Later retain important births/deaths, construction/destruction, property transfers, wars, migration, treaties, ecological changes and family lineages. Do not log every simulation tick forever; compact/index selected history. Exact replay/rewind requires algorithm version, event order, seeds and fidelity schedule; otherwise use saved snapshots and label visual interpolation. Consider an indexed database only once data justifies it. Save global and local state at a coherent time. Generator upgrades must not spontaneously move an inhabited settlement or undo a persistent terrain edit.

A city is a historical object, not an asset regenerated at sight. Geography constrains agriculture, water, resources, transport and settlement placement. Households and trade influence growth; store local frame, street graph, parcels, building footprints/use/ownership, infrastructure and dates. Generate geometry from records, preserve foundations and road grades, record construction, repair, fire, abandonment and rebuilding. Distinguish land use from visual vegetation scatter. Hierarchical navigation: continental maritime/road network, regional routes, urban streets/building access, local navmesh, locomotion/collision. Only active local regions need rigid-body physics; no global navigation mesh. Research later: [Parish & Müller, Procedural Modeling of Cities](https://doi.org/10.1145/383259.383292), [Rangel et al., ecology/evolution](https://pubmed.ncbi.nlm.nih.gov/30026200/), [Declarative Specification of Temporal Entities](https://ojs.aaai.org/index.php/AIIDE/article/view/36809). Start with demographics and resource ledgers before sophisticated agent AI.

### 9.5 Small integration test, not scope creep

After the physical planet and terrain work, build one deterministic walkable terrain fixture, one structure and one suitably licensed animated glTF object/person. Test near-camera precision, collision, origin rebasing, stable geographic anchors, unload/revisit and a small persistent ID/state (e.g. moved marker/object). Optional scheduled departure/arrival handoff. No actual medieval settlement, LLM agents, sophisticated physics or dialogue required. This tests the long-term architecture without implementing society prematurely.

## 10. Application, tooling and user experience

Rebuild the application's useful capabilities, not necessarily its exact layout. The default view should be a beautiful unobstructed 3D planet, with compact controls and an optional analytical inspector. Restore: generate new seeded world with configurable initial terrain/frequency, pause and paced/max time controls, exact date and achieved rate, orbit/pan/zoom/tilt and scenic presets, physical/elevation/geology/climate/ice/wind/water overlays and legends, cell/terrain inspector, save/load, screenshot and help/shortcuts. Current `AtlasScene.kt`, `TerrainSettingsPanel.kt`, `TileInspector.kt` and `SimulationDisplayText.kt` provide functional references. Initial UI can be egui; prioritize legibility and responsiveness over elaborate styling. Handle egui input capture, selection, focus, HiDPI and fullscreen. Show actual achieved speed and when optional reconstruction is suspended; no fake progress numbers. Keep diagnostics hidden in default cinematic mode.

A tiny headless CLI should exercise the same scientific core without GPU or desktop dependencies. Example desired commands (names are proposals):

```sh
cargo test -p terra-core
cargo test -p terra-landscape
cargo run --release -p terra-cli -- simulate --seed 31742 --frequency 35 --years 100000000
cargo run --release -p terra-app
```

Add fixture export/compare, deterministic camera/route playback and screenshot capture as needed. Preserve the valuable experiment workflow from Plan 6 without bringing 191 KB of old GL probes into production. A `--capture` mode or integration test scene can render fixed viewpoints and compare depth, masks and pixel differences. Log `tracing` spans for simulation stages, snapshot publication, queue, tile build, upload, draw and frame presentation. Use `cargo fmt`, `cargo clippy`, normal unit tests and release-mode benchmarks. Commit Cargo.lock and pin compatible stable Rust/engine versions. Consider CI headless physics on Linux and native compile/smoke tests on macOS/Windows; don't claim graphics compatibility until actually tested. Avoid embedding large licensed assets or benchmark dumps. Keep source and fixtures attributable; verify research code and glTF/texture asset licenses.

## 11. Acceptance gates and measurements

The rewrite is not complete because it compiles, renders a sphere or has a faster native executable. Test the complete product. Benchmarks must use identical scene quality, geometry, seed, simulation quantum, time horizon, viewport and hardware. Compare median and tail; warm up JVM for legacy baseline, Rust release optimizations for new. Distinguish GPU execution from CPU frame, upload, waits and synchronous screenshot readback. Collect delayed GPU queries when supported; otherwise report honest available metrics. Measure actual live integrated simulation as well as recorded camera replays. The M5 Pro is a relevant historical development machine, not an assumed universal target.

| Gate | Initial target / test |
|---|---|
| Physical parity | Short-step reference fixture agreement within documented physical tolerances; comparable long-term distributions across seeds; no missing physical systems unless explicitly agreed |
| Geological performance | At least broadly match measured legacy Max ~3–4 Myr/s target at frequency 35; aim within ~5% or better of paired baseline, investigate sustained >10% regression; do not claim speedup without equivalent work |
| Independence | Same physical state with headless app, orbit camera, aircraft camera and optional terrain enabled/disabled at identical explicit fidelity schedule and time |
| Time and persistence | Pause/resume, deep-time transitions, exact calendar at billion-year ages, save/reload continuation; different worlds and stale worker results cannot mix |
| Full globe geometry | Correct planet outline, depth, curvature, horizon, no missing tiles at all viewpoints; ordinary mesh overlaps terrain correctly |
| Terrain identity | Same world point/revision yields stable canonical height, drainage and geometry after revisit, eviction, request ordering and camera paths; no arbitrary geometry reset |
| Mixed LOD | Parent/child transitions and cube seams, no terrain hole or double surface; compatible water crossing and silhouettes; approximately 1–2 px target foreground geometric error |
| Ground scale | Stable local object anchors, near-depth precision, gravity/camera/collision against canonical surface, no rebase jitter or identity reset |
| Rendering performance | Aim 60 FPS on capable hardware, p95 frame time in ~16.7 ms budget where practical, stable 30 FPS minimum provisional experience at comparable quality; no arbitrary rendering-resolution collapse during motion |
| Refinement | Immediate coarse fallback, bounded async work, useful first refinement in seconds or less where feasible, no blocking frame or unbounded queue, promptly stops at Max |
| Visual quality | Ground/aircraft and orbit screenshots compared to old renderer and real reference landscapes. Clearly better coherent terrain, not merely more detail or prettier color |
| Platform | macOS native Metal primary feasibility, Windows/Linux target; verify adapter capabilities, resize, assets, UI, shutdown; document untested targets |
| Maintainability | No Kotlin/Gradle or obsolete raw GL production renderer once migrated; no parallel active engines; tests and concise documented design decisions |

Numbers are experimental targets and can be revised with evidence. Prioritize stability and quality over meeting a speculative latency by hiding or dropping geometry. Do not artificially disable physical events at Max to meet throughput.

### Suggested automated tests

- Existing suites: `IcosphereSurfaceTest`, `TerrainGenerationTest`, `WorldTerrainUpdateTest`, `AtmosphereTest`, `SoilWaterBalanceTest`, `SurfaceWaterTest`, `DeepTimeTest`, `WorldArchitectureTest`, `SimulationSpeedTest`. Port meaningful cases and add regression tests, not a line-by-line duplication of obsolete renderer tests.
- Spherical topology: `20f²`, three neighbors per triangle, reciprocal adjacency, shared vertices, sum of area, consistent face orientation, lookup at boundaries/poles, normalized rotation, metric distance and interpolation tests. Property tests for finite values and arbitrary seeds.
- Drainage: acyclic graph and ordering, true outlets and closed basins, wet/dry incision, no uphill dry flow, discharge balance including exterior inputs, connected lake level and monotonic channel profile. Isolated sediment mass ledger, ocean/ice/soil/vapor water budget, bounded nonnegative stores, valid crust ownership.
- Time/worker: advancement split at geological events, exact long calendar, comparison of fast and ordinary climate regimes within their stated differences, commands during pause, regeneration, save/load, cancellation/stale completion, bounded publication, no GPU dependence.
- Terrain hierarchy: same point at stable keys, parent/child exact border mappings including cross-face orientation, no low-frequency drift, seam roughness, immutable input hash, cache/revision identity, bounds and projected error, fixed camera arrival/eviction. Picking ray vs CPU triangles and GPU depth. Near/far depth and object occlusion. Camera relative precision at 1 m and orbit.
- Future local slice: persistent ID survives unload/load, position stays fixed under rebase, state change not lost, event progress if implemented; ensure collision does not change spontaneously beneath active object on terrain tile arrival. Do not introduce future societal data merely to satisfy this test.

### Visual reference suite

Use [Copernicus DEM GLO-30](https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM) (surface model, not always bare earth), SRTM or other appropriately licensed datasets as offline reference, not as a required map of real Earth. Downsample real terrain and evaluate candidate amplification at same scale. At least: wet young Alpine-like mountains, old humid hills, arid badlands, lowland river/floodplain, coast/lake/delta, glaciated/high-latitude region. Compare raw hillshade, drainage, elevation/roughness distributions, shaded scene, silhouette and moving-camera sequence. Test multiple seeds, fixed physical sun, nadir and tilted 10 km camera, 100–500 km regional view, full orbit, and a ground-level fixture. Reproduce known problematic 440 km flight route or equivalent. Record fixed-pose before/after tile publication; old and new images need not match exactly because the new surface intentionally differs. Evaluate actual visible changes, projected errors and canonical geometry, not only worst first-hit depth discrepancy (a grazing ray can switch between distant ridges with negligible pixel change). Never label reference photographs as Terra screenshots.

## 12. Practical implementation sequence on main

The following staged delivery is deliberately designed to avoid a single giant untestable rewrite. Work directly on main as requested. Commit logically coherent milestones; temporary parallel files are acceptable during migration, but the end state has one production implementation. If user requests later changes, follow current direction rather than blindly executing this whole plan. Keep a short `REBUILD-RESULTS.md` or equivalent with decisions, tests, baseline and before/after images/paths. Avoid long speculative reports instead of implementation.

### M0 — Baseline and scientific reference

Read current code and Plan 6 results. Confirm old reference commit and user backup; no need to create another permanent branch. Export representative fixtures and collect headless/interactive baseline if possible. Existing data and test intent must be available after deleting old code. Record build environment and known issues. Agree on selected stack after the minimal graphics feasibility below, not a months-long comparison.

### M1 — Native application and 3D integration proof

Initialize Cargo workspace, stable Rust, Bevy/egui. Native window, a basic textured/displaced sphere, camera orbit and local 3D object sharing ordinary depth, compute dispatch and adapter check. Ground scale coordinate/rebase experiment. If Bevy terrain integration fails, identify actual blocker and evaluate minimal custom pass or direct wgpu fallback before committing; do not spend weeks recreating Bevy itself. Use minimal assets and simple shading. Establish headless core crate build, CLI and CI. No need to implement erosion here.

### M2 — Physical port and parity

Implement time/mesh/initial world, tectonic mechanics, hydrology/erosion, climate/ice/vegetation, coupling and checkpoint. Use the existing scientific code as reference and port in functional increments with tests. CLI can generate/evolve 100 Myr and 1 Gyr. Benchmark performance against old reference. Parallel independent work on static renderer is fine; avoid linking physical tests to GPU. Defer new ocean, ecology or society model until baseline works. The final app should use native Rust core, not shell out to Kotlin.

### M3 — Functional planet and app

Bind immutable live snapshots, cheap global terrain, basic physical and scientific overlays, controls, seed settings, inspection, save/load and actual time display. Implement continuous 3D planet navigation. Keep render data independent of map/raster dimensions. Demonstrate visible tectonic evolution at Max, smooth pause/resume, stable geometry at fixed revision. Remove obsolete Gradle/KorGE production entrypoint once replacement and reference tests are available. Update AGENTS.md and other authorized build instructions. Preserve old commit references; no need to maintain two production trees.

### M4 — Canonical regional terrain and modern rendering

Implement complete bed heightfields, stable parent constraints and water/drainage contract. Start with one fixed region and adjacent tiles, prove continuity and visual quality in grayscale; then integrate spherical quadtree selection, bounded worker/residency and terrain rendering. Use ordinary Bevy meshes first, adopt reusable displaced grids and geometric-error subpatch selection only if needed. Add stable water/ice geometry, terrain-conditioned material and lighting, atmosphere. Compare actual 10 km views. Delete old residual/view-distance height concept and heuristic solid-terrain ray marcher; a robust hierarchical CPU ray query may remain. Do not build a new GPU performance probe zoo that obscures the actual game. Optimize representative full-scene performance with live simulation.

### M5 — Ground-level architecture check and polish

Build tiny local fixture with terrain, simple structure, animated asset and persistent marker/state, test local coordinates and rebase, near/far geometry, stable unloading/revisit, basic movement and surface query/collision. This is validation of future extensibility, not a medieval game. Ensure orbit and Max are not penalized by local detail. Improve UI, screenshot/diagnostics and build/test workflow. Run full gate matrix, clean legacy Kotlin/Gradle and experimental GL dependencies (keep references in git and concise docs). Deliver native desktop app runnable from Cargo.

### M6 — Review and decide the next scientific direction (separate scope)

After rebuild, independently reassess dynamic oceans, vegetation/ecology and biogeochemistry, then broader civilization simulation. Do not treat the following as mandatory rebuild work: species evolution, intelligent agents, cultures, nations, medieval settlements, families, item economy, politics, wars, complex routines, dialogue, real-time local fluid dynamics, caves/mining, historical timeline branching or photorealistic global vegetation. The eventual roadmap is physical planet → living planet → inhabited planet → historical world → rich local exploration. Ground-level probes should occur early to validate architecture, but avoid adding society before foundational physics and geometry are trustworthy.

## 13. Research and dependency verification

References are embedded in the relevant sections. Read Bevy's pinned-version [custom render phase example](https://bevy.org/examples/shaders/custom-render-phase/), [release notes](https://bevy.org/news/bevy-0-20/), [wgpu](https://wgpu.rs/) and [bevy_egui releases](https://github.com/vladbat00/bevy_egui/releases) before graphics integration. For terrain, prioritize CDLOD, Schott and Tzathas, then conservative heightfield tracing as a reference oracle. Public bibliographic/project links were checked in this and prior reviews; full reproduction, platform support, and code/asset licenses require implementation-stage verification.

## 14. Final instructions and reporting

Choose Rust + Bevy + a custom integrated terrain renderer unless the feasibility gate exposes a material issue. Preserve scientific knowledge, not old source structure. Design for orbit-to-ground exploration, a canonical geographic substrate, headless physical evolution, and future persistent people/places/events. Do not introduce thousands of speculative types or build an entire engine to prepare for a distant vision. Prefer one small functioning end-to-end world and a clear path to extend it.

At each milestone report: what works, what changed, scientific deviations, actual tests run, timings and hardware, remaining blockers, and why decisions differ from this plan. Record representative visual comparisons and real-time camera tests, not just successful compilation. If a target cannot be tested, explicitly mark it unverified. No need to defend the selected stack or any previous plan if a better architecture emerges. Do not claim arbitrary cross-platform determinism, full scientific parity or improved geological throughput without evidence.

The desired end state of the rebuild is a better, native 3D Terra that can already watch a planet evolve and explore it at multiple scales, and whose design does not need to be replaced again merely to add the first tree, house, animated person or settlement. It is a foundation for a world that exists and evolves independently of the observer.
