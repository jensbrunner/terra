# Terra — erosion and multiscale landscape evolution

## Brief to the implementing agent

This is a research and design proposal, not an implementation contract. Challenge its assumptions, inspect the current code, measure the actual bottlenecks, and choose the simplest solution that achieves the goals. You may replace or delete existing terrain, erosion, hydrology, rendering, or geological abstractions if a more coherent design warrants it. Do not retain redundant systems merely for compatibility with this proposal. Prefer an elegant working implementation to a comprehensive framework.

**Goal:** a genuinely Earth-like evolving planet, with beautiful mountains, drainage networks, valleys, plains, deltas and coastlines when viewed from an airplane, without materially reducing the current maximum geological speed of roughly **3–4 Myr per wall-clock second** (user-observed, not independently benchmarked).

Two distinct problems must be solved:

1. **Planetary evolution:** erosion and deposition genuinely modify the simulated world, compete with tectonics, redistribute material, and affect climate, hydrology and sea level over millions to billions of years.
2. **Landscape reconstruction:** infer the unresolved terrain between coarse simulation samples, using erosion and geological constraints to produce plausible high-resolution landscapes. Spend computation only when the view and the rate of geological change justify it.

The second is not a second authoritative world. It is a plausible conditional realization of the first. There is no reason to run a detailed erosion solver for millions of local cells when a continent will have moved appreciably by the time the result is ready. Conversely, when the user pauses above a mountain range, give the renderer enough time to create something genuinely impressive.

## 1. Current repository and important discoveries

Reviewed [Terra commit `8583401`](https://github.com/jensbrunner/terra/tree/858340128d3a92b242db319018bf86bc5e23c610) (2 Dec 2026). Recheck HEAD before implementation. This proposal is based on source inspection, not a build, GPU profiling or screenshots.

| Existing code | Relevance |
|---|---|
| `world/IcosphereSurface.kt`, `PlanetScale.kt` | Spherical triangular mesh; default frequency 35 = 24,500 cells; Earth radius 6,371 km. Mean cell area ≈20,820 km², characteristic spacing ≈144 km. Actual areas and distances vary. |
| `simulation/WorldSimulation.kt` | Owns geology, climate, water budget, committed snapshots. Advances climate, tectonics, periodically erosion, then recalculates sea level and geography, calving flooded ice before updating climate geography. |
| `world/Tectonics.kt` | Existing physical erosion **already present** (`erode`, `depositFan`, around lines 688–763). Do not accidentally add another erosion model on top. |
| `world/TectonicCrust.kt` | Plate-local crust columns with continental material, sediment, relief, arc elevation, formation ages; quaternion material rotations; compensated sediment elevation and continental buoyancy. |
| `hydrology/DrainageFlood.kt`, `HydrologyTopology.kt` | Priority-Flood, downstream receiver graph, upstream-first processing order, catchment areas, virtual spill links, lake candidates. |
| `climate/ClimateSimulation.kt` | `representativeRunoff()` supplies long-term runoff; climate/ice respond to geography. |
| `render/GlobeFields.kt` | Reconstructs continuous fields from spherical cells into textures. Default terrain atlas roughly 982 × 491 including guard columns. Geometry texture cached by geography identity; appearance separate. |
| `render/PlanetTerrain.kt`, `PlanetFragment.kt` | CPU and GLSL height sampling, six warped relief bands, distance-dependent amplitude, procedural shoreline displacement. Ray-marched 3D terrain, not a tessellated mesh. |
| `render/PlanetChannels.kt` | Major river reaches derived from coarse drainage, curved paths, monotonic profiles and valley carving; currently only high-discharge, very large catchments. |
| `render/PlanetCamera.kt`, `PlanetSurfaceView.kt`, `GlobeMapView.kt` | Perspective camera, adaptive rendering budget, CPU picking, cached asynchronously prepared atlases. Min nominal flight clearance 10 km. |
| `simulation/SimulationSpeed.kt`, `jvmMain/.../SimulationWorker.kt` | Max runs geological steps as quickly as possible; deep-time mode above 10 simulated years/s. This flag alone is not a good criterion for regional erosion quality. |
| `WorldCheckpoint.kt`, `WorldSaveFile.kt` | Authoritative persistent state; any new physical history fields must be transported, saved and restored consistently. Regional render caches need not be serialized. |

### Current physical erosion is already a useful baseline

`IcosphereSurface.stepYears(35)` returns 390,625 years (64 rounded linear resolution). `Tectonics.step()` schedules erosion every `round(2 Myr / dt)` geological steps: five steps, or about 1.95 Myr at default resolution. At 3–4 Myr/s this means roughly 8–10 geological steps and 1.5–2 erosion events per wall second.

The existing event constructs a fresh `HydrologyTopology` over newly displaced relief, routes the preceding climate's annual runoff, computes slope and a capped square-root discharge proxy, removes sediment then continental thickness, routes sediment up to a capacity, and deposits leftovers through a breadth-first fan search. Limits based on 35 Myr (height) and 330 Myr (thickness) prevent extreme stripping. Sea level is recomputed from ocean water volume. `area` inside Tectonics is normalized by mean cell area, not SI m²; the existing erosion coefficients are effective game parameters, not portable physical constants.

This already produces physically consequential erosion. Determine whether it actually needs replacing by examining long-run landscapes, mass budgets and timings. In particular, investigate:

- Erosion uses world-space samples but updates material-space columns. The current center-mapping guard reduces double-removal. Partial coverage, overlaps and repeated deposition into the same material column deserve care; do not turn display samples into independent stores of mass.
- Each erosion call builds a full lake-aware topology, even if a cheap receiver graph would suffice. Climate builds geography-dependent hydrology separately. Profile whether that duplication is meaningful before optimizing it.
- The present slope uses actual terrain, not filled elevation; uphill virtual spill links do not incise by that rule. Preserve this distinction: routing through a hypothetical overflow path is not proof of a flowing river.
- `depositFan` may visit a large part of the planet per sediment source, especially when local deposition capacity is exhausted. Potential superlinear worst case; measure visits and wall time before adding more elaborate processes.
- Removing one metre of continental thickness does **not** directly lower the surface by one metre: buoyancy, continental fraction and sediment compensation mediate the response. A new surface-height solver cannot blindly subtract its height change from crust thickness.
- `CrustColumn.continentFormed` measures crust formation, not landscape exposure or mountain uplift age. Old crust can host young mountains. Existing `TectonicSnapshot.materialRotation(tile)` is an opportunity for crust-attached visual detail.

The recent renderer deliberately separates physics and presentation. Preserve the useful separation, not necessarily the individual implementations. The current shader's `watershed` function is a noise/ridge profile, not a hydrologically solved watershed; global-coordinate noise changes relative to a drifting plate; relief bands and shoreline displacement vary with ray distance. These limitations are reasonable for a cheap fallback but undesirable as the canonical detailed landscape.

## 2. Target architecture and invariants

```text
 tectonics + climate + water inventory
                |
        coarse physical erosion / deposition
                |
      authoritative committed geography
                |                 
     coarse terrain + geology + drainage + climate normals
                |
     fast deterministic erosion-informed reconstruction (always available)
                |
     optional regional multiscale numerical refinement (bounded work)
                |
     shared terrain / channel / sediment / material fields
                |
     ray-marched surface + water + picking + lighting
```

Three scales, not necessarily three separate codebases:

| Scale | Approximate sampling | Lifetime | Authority |
|---|---|---|---|
| Planet | Existing ~100–200 km simulation spacing | Persistent geological state | Physical truth |
| Region | ~0.25–2 km, covering hundreds of km | Derived from a stable snapshot; cacheable | Visual realization |
| Fine | ~30–250 m height detail, and finer shader material detail where resolvable | Derived progressively near view | Visual realization |

These resolutions are experiments, not requirements. A well-designed procedural method may eliminate a tier; a coarse global intermediate drainage network may be more useful than an arbitrarily fine local grid. At 10 km altitude, use the screen footprint and obliquity to determine needed resolution. Do not target ground-level fidelity.

**Invariants:**

- Simulation outcomes must not depend on where the camera looks, GPU speed, pause duration, regional task completion, or cache history. Changing render quality must not affect the planet's authoritative trajectory.
- No mandatory high-resolution work on the simulation worker. No global high-resolution arrays, no per-frame global erosion, no detail jobs while they cannot finish usefully.
- Preserve the coarse simulation's broad hypsometry, land/ocean identity, major drainage connectivity and uplift signals in expectation. Small local shoreline/basin details may emerge within the uncertainty of a coarse cell. Do not demand impossible exact agreement with every center sample and every inferred drainage edge.
- Canonical detailed geometry should not depend on camera distance; filtered approximations may. Water, terrain, material slope, ray intersection, shadows and picking must use a coherent representation.
- Determinism derives from stable geographic/material coordinates and physical inputs, not frame count or requested tile order. Regional detail is an inference, not a claim that exact historical valleys were physically simulated.
- Keep mass bookkeeping in the physical simulation; optional local erosion/deposition can conserve local volume or respect coarse aggregate constraints, but never feed unaccounted changes back into global climate or sea level.

## 3. Persistent physical erosion: candidate replacement / improvement

### 3.1 The simplest scientifically grounded kernel

A standard detachment-limited stream-power model [1,2] is

```
dh/dt = U - K A^m S^n
S = max(0, (h_i - h_receiver)/L_i)
```

where `U` is rock uplift, `A` upstream area, `S` dimensionless slope, and `K` effective erodibility. Prefer long-term discharge `Q` (or runoff-weighted area) for Terra's climate coupling: aggregate `runoff_mm_per_year * 0.001 * area_m2` upstream to obtain m³/year, then normalize with an explicit reference discharge. Do not use both area and discharge as independent multiplicative drivers unless justified; that double-counts catchment size. Candidate starting exponents `m ≈ 0.4–0.6`, `n = 1`; do not treat these as universal values.

A convenient parameterization is `E = E_ref * k_rel * (Q/Q_ref)^m * (S/S_ref)^n` with `E_ref` in m/year, explicit references, and dimensionless relative erodibility. Calibrate effective parameters at the actual coarse resolution rather than transferring river-channel parameters directly to a 20,000 km² cell. Coarse slopes omit almost all channel relief.

For `n = 1`, a frozen receiver graph and runoff, implicit Euler gives an especially simple downstream-first solve:

```
alpha_i = dt * K_i * A_i^m / L_i
h_new_i = (h_old_i + dt*U_i + alpha_i*h_new_receiver) / (1 + alpha_i)
```

Here `K*A^m` has units of length/time. If the tectonic step has already supplied uplift, use the post-tectonic height as `h_old` and `U=0` in this operator. Never apply uplift twice. Only incise actual downhill links; clamp erosion-only behavior rather than raising a depression toward its receiver. Treat sea and legitimate lake/outlet boundaries appropriately. For nonlinear `n`, solve a monotone scalar equation with bounded Newton/bisection only if it improves results. [1] establishes a linear-time implicit pass for a given flow graph, not a linear-time guarantee for all routing, lake construction and feedbacks.

The appeal is numerical stability at long timesteps and a simple downstream-first traversal (reverse existing `processingOrder`). It does not remove timestep accuracy concerns: catchment capture, changed receivers, deposition, rapid climate variation and plate remapping are nonlinear. Compare long steps with split steps. A single implicit pass is a candidate, not mandatory if the current capped explicit scheme is already robust and cheaper.

### 3.2 Coupling to the actual crust

Separate desired surface incision from material removal. Candidate approaches:

- Preserve the current mass-based erosion law but improve its implicit or exponential limiter, treating it as coarse effective denudation.
- Compute target surface-height changes, map to sediment and bedrock removal using the local crust elevation response, and re-evaluate the effect of isostatic compensation. Avoid ill-conditioned inversion at land/ocean transitions. Make the approximation explicit.
- Change the crust representation if its elevation/material coupling prevents understandable erosion. A model with sediment thickness and rock surface height plus a simple compensated rock-uplift law can be clearer than many ad hoc offsets; it must remain coherent with plate accretion, rifting, subduction and volume.

Use material ownership, actual surface/material cell area and overlap weights as needed. One authoritative material store. Limit erosion to available material. Test continental material removed + sediment produced before/after the erosion operator, independently of subduction and other real geological sinks/sources. Any density/porosity conversion must be explicit. A height balance alone is not a mass balance. Ocean volume, ice and surface-water inventories remain governed by the existing water model or a coherent replacement.

### 3.3 Sediment transport without a per-source flood

A small upstream-first flux pass may suffice:

1. Gather incoming sediment volume plus locally eroded volume.
2. Estimate transport capacity from runoff and gradient; optionally account for cover shielding bedrock.
3. Export a bounded fraction to the receiver and deposit the excess locally (or over a small, bounded coastal stencil).
4. At an ocean/terminal basin deposit onto a shelf or into a basin reservoir; account for any explicit export/subduction sink. No disappearance of material and no unbounded search.

Calibrate capacity and incision separately. Sediment supply and transport can be limiting at different places. A shallow alluvial layer can shield bedrock and yield wider valley floors. The 2019 implicit deposition extension of FastScape [3] is a strong alternative to hand-tuned capacity; SPACE [4] is a richer reference for separating sediment and bedrock, not a requirement to port an entire model. Compare these approaches to the existing `depositFan`. Avoid forcing all sediment to remain in the source cell merely because a numerical event cap was exhausted; a persistent reservoir is cleaner if local deposition really needs a limit.

### 3.4 Hillslopes, glaciers and other mechanisms

For fine-scale terrain, linear hillslope diffusion `dh/dt = D∇²h` rounds hills and distributes sediment. On the sphere use area-weighted edge fluxes, equal-and-opposite volume transfers, metric distances and edge lengths. Explicit diffusion has a stability restriction proportional to `dx²/D`; use a conservative bounded relaxation, a small implicit solver or a timestep that actually respects it. Critical-slope landsliding or nonlinear slope-dependent transport [5] is a possible improvement. At global resolution, ordinary physical hillslope diffusion is not a meaningful model of individual hillslopes; use an effective coarse relaxation only if necessary and distinguish it from existing tectonic relief/sediment spreading. Do not erase tectonically maintained ranges via arbitrary smoothing.

Glacial erosion can eventually add U-shaped valleys, fjords and cirques; use long-term ice occupation and slope/ice flux rather than instant snow. Climate already tracks grounded ice. Initially limit coarse glacial effects to a cheap, defensible erosion proxy only if it has measurable value. Fine-scale glacial synthesis may be more impactful. Wind erosion, chemical weathering, coastal wave erosion and karst are optional later research, not prerequisites.

### 3.5 Timing and budget

Keep the existing ~2 Myr erosion cadence initially. Global erosion must run identically for the same simulated time regardless of requested playback speed. Accumulate actual elapsed geological time, not wall time. Consider cheaper per-geological-step erosion only if it improves accuracy without reducing throughput. Do not skip real physical erosion at Max merely to make the FPS counter look better.

Profile phases separately: tectonic movement/project/contacts, climate normals, runoff, topology, incision, sediment redistribution, sea-level calculation, snapshot publication and renderer field preparation. Optimize the expensive operation, not the impressive-looking formula. Reuse routing primitives and work arrays. A lightweight erosion-only graph may use `DrainageFlood` + topological ordering without constructing complete lake candidate trees, but must preserve valid basin semantics. Never use an old drainage graph after a large tectonic relocation just because it is cached.

## 4. Regional landscape reconstruction: research alternatives

The key research is not traditional droplet erosion. We want landforms over hundreds of kilometres, reconstructed from very sparse data, with realistic drainage and tectonic structure.

| Method | Strength | Limitation / role |
|---|---|---|
| Cordonnier et al. 2016 [6] | Uplift + stream-power erosion yields organized ridges and watersheds | Generates landscapes from uplift; Terra must also condition on already evolved elevation |
| Schott et al. 2024 [7] | Multi-scale erosion amplification of an existing terrain; combines several erosion/deposition mechanisms | Closest conceptual match to detailed regional refinement; study author code and cost before porting |
| Tzathas et al. 2024 [8] | Analytical stream-power evolution, age as a parameter, multigrid iteration, complementary hillslope processes | Not a constant-time closed-form answer for arbitrary 2D routing; promising fast reconstruction of geological maturity |
| Controlled procedural patterns [9] | Spatially directed erosion-like ravines, GPU-friendly | Excellent cheap fallback; no assurance of globally coherent watershed routing |
| Explicit shallow-water/droplet erosion | Visually rich local sediment detail | Usually too costly and local for the primary regional or geological solver; maybe a final limited refinement |

### 4.1 Candidate first regional prototype

Start with a representative mountain range and an adjacent coastal/plain scene. Offline or in a development command, create an overlapping regional patch from an immutable snapshot and use the same physical inputs as production. Avoid building a streaming framework before demonstrating visual superiority.

1. Construct a metric local grid (e.g. 256² or 512² over 128–256 km; increase domain as necessary). Use tangent/cube-sphere projection with correct scale, not longitude/latitude Euclidean distances. Include upstream catchment context beyond the visible viewport. Interpolate coarse elevations, long-term runoff, cover, ice, age, sediment and any meaningful uplift/strain data. Seed a deterministic broad perturbation to break coarse interpolation degeneracies; condition its orientation and amplitude on geology.
2. Determine boundaries from a coarser parent: ocean/lake base levels, outlet heights, incoming catchment discharge and major river crossings. Do not interpret every patch edge as sea level or a wall. Existing coarse river graph is useful for coarse portals, not as a precise line constraint hundreds of kilometres long. Derive a consistent cross-patch drainage skeleton.
3. Compute depression-aware routing and accumulation. Priority-Flood [10] is already implemented in Terra. Distinguish closed basins and genuine lakes from routing-only filled depressions. On regional grids, experiment with D8 versus multiple-flow directions or staggered/irregular samples to avoid obvious grid-aligned valleys.
4. Apply a few implicit stream-power iterations (or a multiscale/analytical erosion method). Re-route after meaningful relief changes. Include modest hillslope redistribution and alluvial deposition. Use the coarse surface as a soft long-wavelength constraint: a trial update can be split into low-pass and high-pass components, preserving regional mass/mean and large-scale trends without locking every sample. At coastlines, outlets, water surfaces and boundaries, constrain explicitly. Apply a physically meaningful residual correction, not repeated pointwise clamping that creates terraces or uphill channels.
5. Refine on progressively finer grids. Prolongate the existing height field, preserve large drainage channels, introduce smaller headwaters and detail. Fine passes should not rearrange the continent, or undo major valleys from parent levels.
6. Produce height, flow/river mask, basin or water elevation, sediment/rock exposure and optionally slope/curvature. Prefer a compact output that improves materials as well as geometry. Compare against existing ray-marched relief at the same camera pose and climate.

For `n=1`, equilibrium channel slope is `S = U/(K A^m)` (with consistent area or discharge convention). Integrate upstream from base level on a fixed graph to obtain a candidate profile; blend toward this in proportion to effective maturity. It is not a complete solution for a mountain range, and zero present uplift does not mean flatten ancient mountains immediately. Channel drainage and hillslope relief need separate treatment. Analytical transients [8] are more attractive than arbitrarily simulating 100 Myr of timesteps on every request.

### 4.2 Conditioning on geological history

Useful input hierarchy, from cheap to optional:

- Existing coarse elevation, relief, runoff normals, climate, grounded ice, plate boundary type and crust composition.
- Sediment fraction/thickness already stored in `CrustColumn` (expose to snapshots if helpful).
- Recent uplift/shortening or strain orientation from tectonics, with a cheap material-attached exponentially decaying activity/history scalar if needed. Do not store a full history per cell. If present, transfer/split/merge it with the material column and serialize it.
- Effective time since uplift, exposure or deglaciation, distinct from crust age. Only add if simpler instantaneous proxies fail visual comparisons.

Use these to control erodibility, drainage density, ridge anisotropy, alluvial deposition and hillslope shape. Young wet collision ranges, old rounded hills, arid plateaus, glaciated mountains and lowland sedimentary plains should differ in *geometry*, not just palette. Existing world seed and plate material rotation can anchor detail. Plate boundaries can be discontinuous in material coordinates, so use stable soft blending in deformed/contact regions; avoid obvious seams or sudden reseeding when plates accrete or rift. Do not freeze a plate's landscape against real uplift, erosion or drainage changes.

## 5. Adaptive scheduling: spend effort according to usefulness

Use a measured budget and expected lifetime of inputs, not hardcoded named speed categories alone.

| Situation | Preferred behavior |
|---|---|
| Orbit, any speed | Coarse physical globe + cheap filtered procedural morphology. No regional jobs. |
| Max geological playback, even when zoomed in | Cheap coherent fallback; do not start expensive high-resolution jobs. Existing reusable detail may be faded or advected only if still compatible. |
| Intermediate speeds, regional view | Parent-level or analytic reconstruction, if geometry changes slowly enough for result reuse. |
| Slow / realtime, close view | Numerical regional refinement on idle/background worker with bounded resources. |
| Paused, close view | Same immediate fallback, then progressively converge to full detail. |

Compute expected useful lifetime from time until the next physical geography change, regional displacement/strain, runoff/climate-normal changes and desired error. For example, if the solver takes `T_job` wall seconds and speed is `v` simulated years/s, compare `T_job*v` to the regional geological decorrelation timescale. Include the cadence of snapshots. At 4 Myr/s a 0.5-second job spans 2 Myr, already one erosion event and several plate steps. This is a reason to suppress refinement, not a reason to stop physical erosion. At real time, weather changes can update appearance without invalidating height geometry.

Suggested implementation, if needed:

- One bounded regional work queue, latest visible requests prioritized; at most one or a small number of concurrent jobs; use a bounded executor separate from the simulation worker. Avoid a shared saturated `Dispatchers.Default` pool that steals geological CPU throughput. Cooperatively cancel at pass/row boundaries. At Max, zero new high-res work and cancel remaining jobs promptly; defer GPU uploads and cache maintenance if costly.
- Start with one patch + parent and a memory cap. Add a small LRU only when profiling demonstrates reuse. Canonical patch IDs are stable in sphere/material space; never use screen pixel rectangles as identity. Key by world generation/seed, algorithm version, spatial domain, resolution and meaningful physical input revision/signature. Do not invalidate on unrelated weather frames or time alone. Ensure load/reset cannot publish stale results.
- Publish immutable results atomically; blend old/new detail in and out over a short wall-time window, with water and channels coherent. Never blend unrelated rivers into phantom double channels or interpolate water elevations indiscriminately. Prefer blending band-limited terrain residuals and regenerate dependent water representation from the same state. During large topology changes fall back to the cheap parent until a coherent result exists.
- Hysteresis around view/error/speed thresholds prevents repeated cancellation/restart. Camera movement should reuse regional results where possible. A paused view should settle to a deterministic result independent of arrival path and time spent paused.
- Rendering may use a slightly older coherent snapshot while physics advances, but must not queue every intermediate revision. Display age/quality in a diagnostic overlay only if useful.

## 6. Integration with the ray-marched renderer

Retain ray marching if it remains the simplest performant architecture; changing to a mesh or hybrid is allowed if measured results warrant it. A numerical heightfield is naturally sampled by the existing ray marcher. Do not run a complete erosion solver per fragment.

A candidate canonical definition is `H(p) = H_coarse(p) + R_regional(p) + R_fine(p)` with regional residuals constrained to the parent; optional tiny shader noise only below solved scales. Replace equivalent existing `terrainBands` rather than stacking several kilometres of old noise on eroded terrain. Replace the independent river valley carve inside `PlanetChannels` wherever detailed solved valleys exist; retain major graph constraints and cheap fallback. Use the same regional height and water in the CPU picker, GPU surface hit, slope, normals, shadow rays, camera clearance and map inspection. Keep the CPU/GLSL contract testable (shared constants, coordinate and texture decode rules). If different LODs sample filtered heights, use actual pixel/ray footprint and compatible parent mips, not a view-dependent canonical mountain.

Regional textures can be sampled through a local projection and a bounded coverage window; use guard/halo cells and blend residuals to a common parent. Avoid borders and mismatched drain crossings: a global/coarse watershed skeleton plus overlapping solve domains is more robust than independent tile erosion. For a first implementation, one sufficiently large overlapping patch may be enough; a hierarchy is only necessary if seams/cache misses become apparent. If available texture samplers are constrained (the current KorGE view packs channels and noise into one texture), investigate replacing redundant data, packing a residual field, or alternative binding paths. Do not build an atlas framework solely to support speculative future needs.

Ray-marching step bounds must reflect the new terrain gradients. Existing estimated slope allowance can miss narrow peaks/grazing hits; compare against a dense reference or conservative hierarchy (min/max height pyramid) before increasing roughness. GPU costs may actually fall if precomputed heightfields replace repeated multiband noise evaluation. Check rather than assume. Water depths and actual lake surfaces should use coherent local basins; render river channels from the local flow graph and profile, with no uphill segments except represented spillways/water bodies. Material distribution should follow reconstructed slopes, sediment, humidity, altitude-adjusted snow and drainage.

## 7. Experiments, milestones and stop conditions

The order is a recommendation. If the current physical model works well, the highest visual return may be starting with regional reconstruction and leaving the global kernel alone.

**A. Establish baseline.** Run `gradle compileKotlinJvm`, JVM tests and `gradle runJvm` per AGENTS.md. Warm up JVM/GPU. Measure identical seeds, default frequency and larger/smaller frequencies, fixed simulated durations, Max with orbit and close-up views, paused camera motion. Report simulated Myr/s (median and tail), CPU phase timings, GPU/frame times, allocations and memory. Compare with the actual current branch rather than claiming 3–4 Myr/s on different hardware. Proposed provisional acceptance: no more than ~5–10% regression in median Max throughput and no material deterioration in interaction/frame pacing; user should decide acceptable tradeoff. At 3.5 Myr/s and 1.95 Myr erosion cadence, 10% additional wall budget is only ~56 ms per erosion event if spent entirely there. Actual available budget must be measured.

**B. Prototype visually first.** Same seed and camera, compare existing shader, structured erosion patterns [9], and one regional numerical method [7/8/1]. Save before/after views and overhead drainage maps. Include a wet young range, a dry canyon/plateau, a lowland old range, a river mouth, a glaciated region. Measure generation latency and quality; do not assume full physical simulation is the only way to get excellent morphology. Prefer the fastest method that produces convincing connected drainage. Keep only useful code.

**C. Integrate regional prototype.** One patch, asynchronous bounded work, shared CPU/GPU height, coherent river/water/material outputs. Demonstrate orbit → airplane → orbit; pause and resume Max while a job is running. Verify immediate fallback, no blocking, deterministic refinement, no obvious shoreline jumps. Expand caching/hierarchy only as necessary.

**D. Improve global erosion if justified.** Compare existing model with the minimal implicit kernel and bounded sediment pass; inspect changes in mountain height distributions, sediment fans, long-term climate feedback and continental survival over 100 Myr and 1 Gyr. Rebalance tectonic uplift and erosion jointly if needed; do not tune erosion in isolation. Test multiple mesh frequencies (coefficients may require effective resolution scaling). Remove superseded code.

**E. Optional distinctive landforms.** Glacial valleys and fjords, floodplains/deltas, arid drainage and rock layering; only add mechanisms whose morphological benefit can be seen. Avoid a long list of processes that are too small at flight altitude.

### Suggested tests and metrics

- Synthetic tilted plane, single river with known `n=1` implicit update, wet vs dry otherwise identical terrain, flat land, closed basin, all-ocean and no-ocean worlds; finite values, valid DAG, nonnegative stores, no uphill dry incision, no unintended material creation.
- A two-cell and converging tributary sediment ledger, erosion across rotating plates, sediment transfer at contacts, sea-level response, save/load determinism. Compare one large erosion step against smaller ones and check expected convergence, not just stability.
- Regional seam tests on neighboring patches, antimeridian/poles, deterministic outputs regardless of request order, boundary discharge and water-level agreement, parent low-pass elevation error, local river monotonicity; CPU/GPU comparison and oblique ray correctness. Geometry cannot depend on weather appearance updates.
- Same physical history with renderer disabled, paused/exploring and Max (compare at identical geological times). Regional jobs must not affect physics. Under sustained camera movement, ensure bounded queue/cache, no stale publication, no starvation or simulation throughput regression.
- Quantitative morphology: hypsometric distribution, slope/curvature histograms, drainage density, slope–area relationship, basin organization and sediment mass. Compare to real DEMs at comparable scale, not absolute pixel matches. Real references: [Copernicus DEM](https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM), [USGS SRTM](https://www.usgs.gov/centers/eros/science/usgs-eros-archive-digital-elevation-shuttle-radar-topography-mission-srtm), [HydroSHEDS](https://www.hydrosheds.org/). Compare screenshots side by side; visual success matters more than matching a single statistical exponent.

## 8. Research references and implementation leads

Read the original papers for equations, algorithm details and constraints. The following are verified bibliographic/abstract/project-page leads, not a claim that their implementations were benchmarked or fully reproduced here. Check source-code licenses before copying anything.

1. **Braun & Willett (2013)**, *A very efficient O(n), implicit and parallel method to solve the stream power equation governing fluvial incision and landscape evolution*, Geomorphology 180–181, 170–179. [Article](https://www.sciencedirect.com/science/article/pii/S0169555X12004618), [ETH repository](https://www.research-collection.ethz.ch/items/6c13ed83-705c-46c3-9743-d5c8f51e0d8c). Main reference for downstream-first implicit incision. [FastScape project](https://www.gfz.de/en/section/earth-surface-process-modelling/projects/current-projects/fastscape-landscape-evolution-model-development).
2. **Whipple & Tucker (1999)**, *Dynamics of the stream-power river incision model: implications for height limits of mountain ranges, landscape response timescales, and research needs*, JGR. [Paper link](https://geosci.uchicago.edu/~kite/doc/Whipple_and_Tucker_1999.pdf). Parameter interpretation and transient adjustment; useful caution against instant equilibrium.
3. **Yuan et al. (2019)**, *A New Efficient Method to Solve the Stream Power Law Model Taking Into Account Sediment Deposition*. [DOI 10.1029/2018JF004867](https://doi.org/10.1029/2018JF004867). Implicit linear-complexity approach including deposition. Consider instead of a separate ad hoc sediment-capacity scheme.
4. **Shobe, Tucker & Barnhart (2017)**, *The SPACE 1.0 model: a Landlab component for 2-D calculation of sediment transport, bedrock erosion, and landscape evolution*. [Open article](https://gmd.copernicus.org/articles/10/4577/2017/), [Landlab examples](https://landlab.csdms.io/tutorials/landscape_evolution/space/SPACE_user_guide_and_examples.html). Bedrock/alluvium distinction and sediment conservation. Reference architecture, not a suggested runtime Python dependency.
5. **Roering et al. (1999)**, *Evidence for nonlinear, diffusive sediment transport on hillslopes and implications for landscape morphology*. [Paper link](https://geomorphology.sese.asu.edu/Papers/Roering_etal_NonlinearTransportHillslopes_1999.pdf). Slope-dependent sediment transport and hillslope form.
6. **Cordonnier et al. (2016)**, *Large Scale Terrain Generation from Tectonic Uplift and Fluvial Erosion*. [DOI 10.1111/cgf.12820](https://doi.org/10.1111/cgf.12820), [Eurographics archive](https://diglib.eg.org/items/13e52c36-0200-4652-aacf-17aa3098c5fd). Graphics-oriented uplift/erosion interaction and coherent landscape-scale drainage. Related: [Sculpting Mountains: Interactive Terrain Modeling Based on Subsurface Geology](https://pubmed.ncbi.nlm.nih.gov/28368822/).
7. **Schott, Galin, Guérin, Peytavie & Paris (2024)**, *Terrain Amplification using Multi-Scale Erosion*, ACM TOG/SIGGRAPH. [Author project page with paper, video and source-code link](https://h-schott.github.io/p/mserosion/), [DOI 10.1145/3658200](https://doi.org/10.1145/3658200). **Highest-priority regional reference:** amplification of an existing terrain with multiscale fluvial, thermal and depositional effects.
8. **Tzathas et al. (2024)**, *Physically-based analytical erosion for fast terrain generation*. [DOI 10.1111/cgf.15033](https://doi.org/10.1111/cgf.15033). Analytical stream-power solutions extended to heightmaps with accelerated iteration; aging as a parameter. Distinct from reference 7. Promising for fast regional reconstruction and maturity control.
9. **Perche et al. (2024)**, *Real-time Terrain Enhancement with Controlled Procedural Patterns*. [DOI 10.1111/cgf.14992](https://doi.org/10.1111/cgf.14992), [Eurographics archive](https://diglib.eg.org/items/43319e3d-ba25-4762-971b-ac838ec21fb8). Cheap directed ravine patterns; useful when geological speed prohibits numerical refinement.
10. **Barnes, Lehman & Mulla (2014)**, *Priority-flood: An optimal depression-filling and watershed-labeling algorithm for digital elevation models*. [DOI 10.1016/j.cageo.2013.04.024](https://doi.org/10.1016/j.cageo.2013.04.024). Existing Terra routing is closely related; reuse concepts, not a redundant implementation.

## 9. Final decision criteria

The desired result is not maximum model complexity. It is a planet whose *large-scale history is physically consequential* and whose *fine-scale landscapes look as if they have that history*. Let the simulation keep moving at Max; spend expensive detail work only when it can be appreciated. If a tiny analytical or procedural technique matches a much larger numerical method visually, choose it. If a better numerical approach replaces the existing erosion or river systems with less code and better results, choose that instead. Do not preserve old code or add architectural layers out of loyalty to this plan.

Open questions for the implementing agent: Is the existing global erosion sufficiently realistic? Does the existing ray marcher remain the right rendering backend after heightfield refinement? Can multi-scale erosion replace most procedural relief with fewer GPU evaluations? How large a drainage context is necessary for a convincing airplane view? Can cheap material-space morphology survive plate motion without storing expensive history? Answer through small experiments, not speculative infrastructure.
