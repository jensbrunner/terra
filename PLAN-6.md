# Terra — stable, genuinely Earth-like aerial terrain

**Follow-up to the erosion implementation (`7965697`). Research, diagnosis and proposals for the implementing agent.**

## 0. Brief and freedom to redesign

The user reports that, even at real-time simulation speed and roughly 10 km above the ground, the landscape is not particularly beautiful. While moving, the terrain appears to switch between differently eroded versions; a better-looking version briefly appears and then disappears. The desired experience remains a continuous descent from a living planet in space into convincing, natural aerial scenery, like looking out of an airplane over Earth.

This document is not an implementation contract. You are expected to reason independently, reproduce the symptoms, challenge the recommendations, study the cited research and choose the simplest architecture that actually works. You may replace or delete any existing rendering, erosion, terrain reconstruction, hydrology, caching, or simulation code. Do not preserve a system merely because it was implemented recently. Conversely, do not introduce a framework or rewrite an engine simply because it sounds more sophisticated. Prefer a small, proven, visually excellent solution.

**Hard goals:**

- Stable geographic identity: panning, tilting, changing viewport resolution, returning to an area and zooming must not arbitrarily reshape mountains, drainages or shorelines. A camera is an observer, not a terrain-generation input.
- Beautiful natural landscapes at aircraft altitude, not simply high-frequency noise, exaggerated hillshade, or an attractive orbital globe. The terrain should have recognizable hierarchy and morphology: mountain masses, branching ridges and valleys, coherent drainage, differentiated materials, natural lowlands and coasts.
- Preserve the user's reported baseline of about **3–4 Myr/s at Max** (millions of simulated years per wall-clock second). Do not increase authoritative simulation resolution just for rendering. High-resolution reconstruction is optional work and must yield to fast geological evolution.
- The detailed terrain is a deterministic conditional realization of authoritative geography, climate and geology. It does not feed back into the global solver based on what the player happens to visit.
- Avoid excessive complexity. Do the most valuable work first. Use real rendered comparisons to choose between competing methods.

A fix that makes the old terrain consistently mediocre is not sufficient. A solver that produces spectacular static screenshots but morphs whenever one moves is also not sufficient. Treat quality and coherence as separate acceptance gates.

## 1. Evidence from the current code

Source baseline: [commit 7965697778917b7530b0e7c3212a997f1c4f2213](https://github.com/jensbrunner/terra/tree/7965697778917b7530b0e7c3212a997f1c4f2213), dated 2 December 2026. Compared with the prior renderer at [8583401](https://github.com/jensbrunner/terra/tree/858340128d3a92b242db319018bf86bc5e23c610). Recheck HEAD and any local changes before editing. Paths below are relative to `src/commonMain/kotlin/terra/` unless otherwise specified. The diagnosis is based on source inspection, not execution; measure actual contribution of each suspected artifact. The user's observation is the only runtime evidence available to the author of this plan.

| Location | Current behavior and significance |
|---|---|
| `render/GlobeMapView.kt:314–392` | One `regionalResult`, one `regionalRequest`, one `regionalOpacity`. Region center rounded from camera central ground hit in world XYZ at a scale of 65. Region jobs gated by camera interaction and geology lifetime. On new completion, replace result and reset opacity to zero. |
| `render/RegionalLandscape.kt:11–40` | One 481 × 481 gnomonic raster, half-width 180 km, full weight inside 72% of half-width. Patch texture shares the global terrain texture. |
| `render/RegionalLandscape.kt:43–125` | Generate noise-based terrain from first three relief bands plus material-frame noise; solve a 241² parent and 481² child; apply parent residual to child; solve once at child scale; export only height and alluvium. |
| `render/RegionalLandscape.kt:131–267` | Priority-flood, single receiver graph, one incision pass, heuristic sediment transport and shelf fans. All rectangular boundary samples and ocean samples treated as outlets. |
| `render/PlanetTerrain.kt`, `PlanetFragment.kt:182–254` | Terrain is an opacity blend between the procedural fallback and the regional result plus new ridge/grain noise. Coarse `PlanetChannels` subsequently modifies both. Geometry changes with distance. CPU and GLSL implement related but separate code. |
| `render/PlanetCamera.kt:22,28–34` | Eye altitude derived from height of current reconstructed surface below camera. Blending terrain can therefore shift the eye as well as surface. |
| `render/PlanetSurfaceView.kt:57–78` | Interaction switches pixel budget. At low altitude, about 345k vs 665k pixels, if capped; shader footprint changes too. |
| `render/PlanetFragment.kt:274–310,357–373,431+` | Heuristic 72-step intersection, finite-difference normals, approximate terrain shadows. No guaranteed conservative stepping through steep terrain. |
| `render/PlanetChannels.kt` | Major reaches reconstructed from global drainage, separate from regional erosion. Thresholds 100 m³/s and 72,000 km²; valley radius modified by refinement. |
| `render/GlobeFields.kt` | Coarse physical texture reconstructed from icosphere, cached by geography identity; appearance separately prepared. Regional jobs receive these fields and a snapshot. |
| `world/Tectonics.kt:688–763`, `simulation/WorldSimulation.kt` | Existing persistent coarse erosion and deposition. No modifications to these files in erosion commit. Do not add a duplicate physical erosion process. |
| `src/jvmTest/kotlin/terra/render/RegionalLandscapeTest.kt` | Five tests: wet/dry incision, depression, shelf deposition, repeated same-patch determinism/date line, CPU reference intersection. No replacement/overlap/streaming/GPU regression tests. |

### 1.1 Confirmed continuity defect: refinement resets on replacement

When a regional worker completes, the code assigns `regionalResult = request to landscape` and `regionalOpacity = 0.0`. `advanceRegion` later increases opacity at 3.6/s. Thus a refined landscape can vanish immediately on replacement and be reconstructed visually over ~278 ms. `matchingRegion` returns null at zero opacity. This does not depend on a GPU bug; it is the specified behavior. A new patch is checked about every 150 ms of eligible stationary time, and in-flight work can be cancelled on request change. During movement, the existing patch can remain visible but its spatial weight decays near its edges; generation of neighbors is deferred until interaction/zoom settling. A region can finish while movement resumes, so even a seemingly continuous movement can encounter the replacement reset.

The quantized XYZ center spacing is on the order of R/65 ≈ 98 km, not a uniform geographic grid. The patch is 360 km across and its full-weight core ~259 km across. Consecutive patches overlap substantially. Near a quantization boundary even a tiny motion can request a different patch. They solve different drainage graphs and use potentially different anchor rotations, so two results need not agree at the same world point. Blending A→B instead of A→fallback→B removes the worst flash, but not the geographic inconsistency. A fading mesh is still changing geometry.

Other invalidation issues: the region key consists of generation, geography object identity and center; build inputs include runoff/ice from a weather snapshot and an anchor rotation. Therefore a cache key does not fully describe all inputs. Same key after eviction/rebuild at another season can yield a different result. Conversely, ordinary real-time weather should not continuously invalidate a geological landscape. Resolve this via explicit stable long-term conditioning inputs, not by including every weather tick in a cache key. Geography revisions can invalidate region sampling before new detail is ready; design revision transitions deliberately.

### 1.2 Confirmed resolution mismatch

The default sphere has 24,500 cells, area ~20,820 km² per cell (square-root spacing ~144 km). The global atlas at default frequency is about 982 × 491 including longitude guards: nominal equatorial ~41 km sampling, not new information. The erosion raster has spacing 360/(481−1) = **0.75 km**. The parent is 1.5 km. Camera focal length is 1.08 × the smaller viewport dimension; for a typical wide viewport, vertical FOV ≈49.7°. A nadir view at 10 km over flat terrain covers ~9.26 km vertically, i.e. ~12.35 intervals of the final erosion grid. At 800 render pixels this is only ~65 pixels per erosion interval. Oblique views contain more territory but the immediate foreground is still under-resolved.

Increasing only `REGIONAL_SIZE` to 2049 costs ~18× the samples, and 4097 ~72.5×, with a full-width bitmap, heap and scratch arrays. This does not address boundary coherence or the solver. At low simulation frequency the atlas may be only 514 pixels wide; a higher regional texture dimension also breaks the assumption that the appended patch fits within `global.width` in `buildRegionalLandscape`. Check maximum texture sizes, texture packing and integer height range. Do not increase a constant blindly.

### 1.3 The current algorithm is a proof of concept

The parent and child each route once, incise once, and deposit once. Terrain does not repeatedly reshape the drainage network within a scale. Parameters are heuristic: `alpha`, `valley`, incision capped at 0.45 km × erodibility per pass. There is no meaningful time parameter, explicit uplift, lithology, sustained hillslope transport or sediment cover feedback. Wetness is a saturating transformation of annual runoff. `flow` is a proxy in normalized runoff × km², not physical m³/s. `alluvium` is mainly a function of flux and slope, not an actual sediment thickness. These are legitimate stylizations but do not warrant the claim that detailed terrain has undergone a realistic geological history.

Depressions: the flood is seeded with every boundary and ocean point; exterior inflow is zero, outlet base levels arbitrary. Graph routing changes with region boundaries. Virtual uphill links avoid incision but the transport pass discards export where an uphill receiver is encountered; it does not explicitly retain all export in closed basins. The shelf fan is a bounded heuristic and does not conserve all local sediment. For render-only detail this is not a violation of authoritative world mass, but it limits morphological quality. If a new solver claims sediment conservation, test it rather than reusing these assumptions.

The parent restriction is point decimation, not area filtering, and parent height residual is averaged only from a few adjacent parent samples. It does not transfer upstream discharge, channel identity, basin connectivity, sediment or stable border conditions. It is two resolutions, not a complete multiscale terrain hierarchy.

### 1.4 Conflicting height and water representations

The erosion graph (`receiver`, `flow`, `length`, `filled`) is discarded. The shader independently calls `channelSurface` and changes valley width from the fallback value towards `REGIONAL_CHANNEL_VALLEY_KM` as regional weight rises. A pre-existing major river may not coincide with the incised regional valley. Regional terrain is also modified by ~220 m nominal ridge noise at characteristic scale 1/0.82 ≈1.22 km and ~36 m grain at 357 m. The 1.22 km component is close to the scale of the erosion grid and can overwrite its relief. Test without either post-erosion geometry noise or the coarse valley recarving; do not assume the eroded raster is the problem before seeing it by itself.

The coarse/region transition also changes finite-difference normal sampling: one-sided vs blended centered differences and a minimum regional normal stride of 0.45 km. Material blending uses slope, reconstructed height, alluvium and shadow. Thus opacity changes more than just elevation. Some apparent “better versions” may be lighting/normal changes rather than terrain. A land/sea branch and lake threshold can switch shading abruptly, especially near new deltas. Terrain geometry, water and shading need to use a consistent surface definition.

### 1.5 Other possible artifacts (verify, do not mislabel as reproduced)

- CPU picking returns null at some exhausted/stop paths where GLSL falls back to sea intersection. Both may return non-verified hits; neither uses proven slope bounds. Refined and fallback heights depend on distance, so the heightfield is not strictly invariant along a ray as distance changes. Compare with a dense or exact reference.
- GPU uses filtered 8-bit noise in some paths while CPU interpolates explicit bytes; texture coordinate/quantization and 32-bit precision near steep terrain can differ. Test packed texture decoding and region seams. CPU tests alone are not GPU parity tests.
- The fallback's large relief bands are distance-faded. They can alter mountain mass substantially over zoom even without erosion. Removing distance fade on shoreline noise was an improvement to shape identity, but may introduce aliasing at distance unless properly filtered.
- When lighting is not tied to the physical sun, light direction is a function of camera position, tilt and magnification (`PlanetSurfaceView.present`). Moving can change hillshade and snow/material appearance. Provide a locked-sun diagnostic before tuning shaders.
- In the terrain-atlas shader, normal footprint includes internal rendering resolution. Interaction changes this resolution, and thus surface normals, specular, material variation and shadows. Distinguish intentional filtering from unwanted view-dependent geometry.

## 2. Phase zero: reproduce and isolate the failure

Before redesigning, build an inexpensive repeatable test harness. Use the actual default seed, resolution and aircraft preset, not only tiny test worlds. Record exact camera position, heading, range, tilt, FOV, simulation time, seed, sunlight, cloud settings and region state. Use a paused world for repeatability, then repeat at real time. At least one route must cross an existing region-center quantization boundary, one must traverse the spatial core boundary, and one must move continuously then stop. Capture fixed-pose frames before and after a region finishes. Also repeat using a fixed camera and progressing weather/tectonics.

Temporary debug flags (remove or consolidate once done):

- Region ID, pending ID, region age, coverage/core margins, weight, job state, build duration, CPU/GPU memory. Draw region boundaries as a debug overlay, never in the default view.
- Freeze regional publication while moving; force procedural only; force the existing eroded patch at weight 1; turn off post-erosion noise; turn off legacy channel carving; lock lighting and render resolution independently. Compare one factor at a time.
- Display raw terrain (before erosion), after parent, after fine solve, final bed, water level, drainage accumulation, receiver direction, alluvium, slope/curvature, shadow, unlit albedo and full shaded scene. Export lossless rasters and screenshots with identical scales/color ramps. A grayscale hillshade with fixed illumination is critical.
- Debug ray marcher: output iteration count, exhausted/fallback mask, gap at reported hit, difference against reference, and whether the ray missed land. Use pixel history or a short video to correlate changes with region publication.
- Gather timing: simulation throughput, render CPU/GPU frame time, texture upload, region queue latency, job cancellation rate, heap allocation/GC. Record p50/p95/p99, warm up the JVM, separate generation from upload and render.

**Early decision:** determine whether the prettier scene is the raw fallback, the refined terrain, an intermediate opacity, or simply the settled full-resolution renderer. Do not assume more erosion is always prettier. The answer decides which initial terrain and which render techniques to retain.

## 3. Immediate continuity fix (small, shippable, not the final solution)

This should be the first visible improvement, before spending days implementing a more complex solver.

1. Separate *requested*, *building*, *ready*, *resident* and *displayed*. The displayed result is immutable and cannot be removed merely because a worker has started or finished another result. A cancelled job cannot clear a valid resident region.
2. Use spatial coverage, not exact center-key equality, to decide whether another region is needed. Estimate the camera's visible terrain footprint (sample rays on a grid, include a margin; ignore sky). Keep a region while the important foreground footprint stays inside its valid core; add hysteresis. Prefetch before approaching the boundary, not just after drag/zoom ends. A camera move must not invalidate data.
3. Cache a small bounded number of immutable results, with pinned displayed/transition resources; deduplicate in-flight work. If necessary keep only the old and new region initially. A→B should never go via zero refinement for points covered by both. Introduce new detail only in uncovered locations. If the shader's texture-slot constraint prevents both regions being sampled, consider a packed atlas or short-term retention until moving entirely outside; do not claim the latter solves overlap consistency.
4. Publish CPU/GPU state atomically on the render thread, after upload readiness. Use identical region identifiers and height/weight functions for rendering, shadows, picking and camera calculations. Do not present a new terrain while the CPU still samples the old one. Never mix world generations.
5. Keep the camera eye in a stable absolute/world position during terrain publication. For terrain-relative altitude use a stable parent/reference height, or slowly adjust only as needed for clearance. No vertical jump on refinement; separate explicit user descent from reconstruction events. At 10 km AGL there is ample clearance for most small detail changes; still enforce a safety floor.
6. Keep geometry LOD and shading decisions stable across interaction. Temporarily lock full resolution for the diagnostic. If lower preview resolution is necessary for performance, change only image quality, not the actual terrain; adapt with hysteresis over measured GPU frame time. Preserve sun direction. Optional temporal antialiasing/reprojection must not be used to conceal morphing.

Illustrative coordinator logic (adapt or discard):

```text
update(camera, committedSnapshot, pace):
    visible = selectResidentHierarchy(camera, committedSnapshot)
    publishCoherentFrame(visible)  // never waits for a job
    if !worthwhile(pace, snapshot, footprint):
        cancelOptionalJobs(); keepOrRetireResidentAtCoherentBoundary(); return
    wanted = selectMissingSpatialKeys(camera, prefetchMargin, hysteresis)
    scheduleBudgeted(wanted - ready - building)

onReady(key, data):
    if key belongs to valid generation and input revision:
        upload + validate; mark resident; refine where compatible
    // No global opacity reset. Unrelated ready data does not change visible geometry.
```

Regression: hold a camera fixed with an existing high-quality region, complete a second overlapping region, assert that already-covered pixels/geographic sample heights do not drop to fallback. Repeat with completion/cancellation reordered, and pan back across boundaries. A crossfade may temporarily be acceptable for independently solved overlapping patches if the discontinuity is small, but this must be explicitly identified as a stopgap. The proper fix is coherent spatial data.

## 4. A canonical spatial terrain hierarchy

### 4.1 Define the representation before adding complexity

For a fixed geological revision G, define a conceptual camera-independent height surface H_G(p) on the sphere. It may be evaluated lazily; no requirement to store the whole planet at high resolution. Its coarse representation H0 must be consistent with the authoritative physical world. Each finer level adds **spatially anchored residuals**, not an alternate world:

```
H_l(p) = prolongate(H_{l-1})(p) + delta_l(p)
```

Preserve recognizable large-scale landforms, outlet levels, coast signs outside explicitly permitted coastal uncertainty, and parent channel topology. Make residuals bounded in low-frequency content (e.g. filtered residual mean near zero over parent footprints, a tolerance on parent downsampling), not strictly pointwise zero at every coarse grid node; forcing all sample points can cause checkerboard artifacts. Hydrological constraints override naïve filtering/zero-mean corrections where needed. Recompute drainage after any correction. Separate *canonical geometry* from its filtered render approximation and purely material microdetail. Level of detail is chosen by projected error, not hardcoded camera range; switching levels should reveal progressively smaller structure.

Suggested scale bands for experimentation, not hard requirements:

| Level | Extent/spacing | Purpose |
|---|---|---|
| Authoritative world | 100–150 km characteristic cell spacing | Continents, sea level, tectonic/physical erosion, climate |
| Macro landscape | 300–1000 km domains, 1–4 km spacing | Major watershed geometry, mountain groups, coherent regional outlets |
| Regional | 50–250 km domains, 100–500 m spacing | Valley hierarchy, individual mountains, tributaries |
| Aerial | 10–50 km domains, 25–100 m spacing | Gully and ridge detail, alluvial corridors, slopes at 10 km clearance |
| Material/normal | ~1–50 m effective detail, filtered | Surface roughness, forest canopy clusters, rock/sediment texture, small unresolved water |

The previous 481² patch has ~231k samples. A 25.6 km tile at 100 m with 257² nodes has ~66k; at 50 m with 513² ~263k. Thus aerial-scale resolution for a limited area need not be more costly than the current large patch. A 400 km domain at 2 km has ~40k nodes, cheap enough to set up basin context. The difficult part is cross-scale consistency, not simply total grid count. For an oblique camera, allocate fine data near the eye and coarser data to distant horizons.

### 4.2 Choose spatial addressing carefully

Possible options:

- **Cube-sphere quadtree:** six cube faces projected onto sphere, fixed dyadic tiles, canonical edge/corner sample mapping and neighbor relations. Straightforward texture atlas, stable key, hierarchy, regular raster solver; metric distances/area vary with projection, require conversion. Handle face rotations and seams explicitly. Strong default if choosing a new general system.
- **Icosahedral hierarchy:** aligns with Terra's authoritative triangular mesh and potential crust material regions. Efficient global topology, but regional D8 raster solver and texture sampling become awkward. A hybrid tangent raster per stable parent can work.
- **Fixed larger landscape domains plus local nested grids:** easiest first prototype. Each domain has a stable key/coordinate system; fine grids align to parent samples. Compute a larger halo and crop stable interiors; explicitly share borders and outlet constraints. Solve only visible parent/child domains. Beware domain seams and pole/date-line transitions; a camera-centered moving raster is not equivalent.
- **Clipmap:** excellent *resident representation* near a camera, not a terrain generator or cache key. Refill from fixed spatial tiles or a globally consistent function. Sliding the cache must not rerun a different erosion problem for the same point.

Do not introduce all four. Pick one that works with KorGE and a prototype solver. Start with one fixed geographic domain at multiple aligned levels and prove panning within it, then expand to neighboring domains. Geographic identity is more important than the choice of topology.

### 4.3 Boundaries, halos and drainage are central

Independent tile solves with identical random seeds still disagree because hydrology is nonlocal. Solve drainage on the broad parent first. Treat parent rivers as a directed graph of persistent corridors (with outlet heights, contributing flow, headwater/divide constraints). Derive child boundary conditions from parent geometry/hydrology and canonical shared boundary nodes. Build an overlap/halo, solve beyond visible tile borders, and commit only the owned interior. A halo reduces local differential artifacts but cannot by itself account for far-away catchments.

On an interior boundary, prescribe compatible base elevations, outgoing receiver connections and incoming discharge. Use parent drainage outlets, real ocean/lake levels and closed-basin labels rather than declaring all rectangular edges drains. Incoming flux should represent upstream catchment *outside* the child; do not double count precipitation inside the child. Route it to the matching fine channel crossing, preserve conservation of discharge, and avoid arbitrary injection on every edge. One practical alternative is solve complete sub-basins when their area is tractable, and tile the results only for storage/rendering; for large basins use parent-constrained subregions.

If adjacent tiles need a seam correction, make it deterministic and part of the canonical generation, not dependent on which camera arrived first. Prefer shared border contracts or shared parent solves to averaging independently eroded valleys. Stitch elevation, normals, water and discharge; a smooth visible elevation seam alone is insufficient. At multi-LOD boundaries use a common coarser border with geomorph/residual taper on *new* high-frequency detail and enforce river crossings. Validate overlaps by sampling identical world positions from both sides.

### 4.4 Stable conditioning and cache identity

An example key: `(worldSeed, generation, geographyRevision, longTermConditioningRevision, generatorVersion, spatialTileId, lod)`. Include parent-result version or immutable hash if the algorithm depends on parent. Within a revision all generation inputs must be stable. Do not use camera, viewport size, time of request, traversal order, transient seasonal weather or worker completion time as inputs. Cache eviction/reload must reconstruct the same terrain (within documented numerical determinism tolerance). A region's geology may depend on plate material coordinates, but choose plate IDs/rotations per point or smooth geological domains rather than a single anchor tile rotation across a plate boundary. Randomness seeded by canonical sample/tile identities and material frame should not jump at seams. On plate splits/merges maintain inherited material identity if possible; otherwise deliberately fade only obsolete fine detail during real geological transitions.

Separate geological geometry from weather textures. Long-term mean runoff, lithology, ice history and uplift are geometry inputs; instantaneous snow, humidity, water colour and clouds are appearance inputs. Seasonal wetness and active flood state can change the visible water/snow without re-eroding bedrock. Avoid artificial update cycles that recalculate regional relief every weather snapshot. If condition changes warrant an update, assign a deliberate revision, retain old resident data until compatible replacement, and prioritize coherent visible coverage. For Max speed disable expensive refinement and retire stale detail; never show mountains from an unrelated geographic epoch. A global geography revision can be abrupt because the physical simulation itself advances in coarse steps; do not conflate this with panning in a fixed epoch.

## 5. Research: competing terrain-generation methods worth implementing or testing

The strongest recommendation is to reproduce a real research algorithm on isolated heightmaps rather than add more heuristic noise to `erodeLandscape`. The papers do not solve Terra's spherical streaming architecture for us; treat their algorithms as candidate local solvers. Consult source code and figures, validate licensing before incorporating code, use independent reimplementation if required. Publication benchmarks are not JVM/KorGE benchmarks. Links below are verified public project pages or bibliographic records; no claim is made that their implementations were run in this review.

### 5.1 Schott et al. (SIGGRAPH 2024): Terrain Amplification using Multi-Scale Erosion — primary candidate

- [Author project page with paper, video, source](https://h-schott.github.io/p/mserosion/)
- [DOI 10.1145/3658200](https://doi.org/10.1145/3658200)
- [Research code](https://github.com/H-Schott/MultiScaleErosion)

The work directly addresses amplification of coarse terrain into high-resolution terrain with consistent hydrological structure. It uses fast approximations to thermal, fluvial and depositional erosion at multiple scales. Study how it manages detail introduction, the drainage/elevation relationship, smoothing and parameters at each level. This is closer to the Terra problem than erosion of an arbitrary high-resolution random terrain from scratch.

Proposed experiment: use the *same* low-resolution DEM input for the current Terra method and an implementation inspired by this paper. Export 1–2 km, 250 m and 50–100 m stages, view under identical shading, compare ridges, valleys and parent shape. Evaluate an actively rising range, old rounded upland, humid floodplain, arid badlands and glaciated mountains. Study the reference code's data structures and stages, not merely the final images. If the reference software can run on a development machine, reproduce one supplied example before porting; otherwise implement the smallest necessary subset in Kotlin and compare against published examples. Do not blindly port a large editor, GUI, or GPU-specific dependency into Terra.

### 5.2 Tzathas, Gailleton, Steer & Cordonnier (Eurographics 2024): Physically-based analytical erosion for fast terrain generation

- [Inria project/publication page](https://www-sop.inria.fr/reves/Basilic/2024/TGSC24/)
- [DOI 10.1111/cgf.15033](https://doi.org/10.1111/cgf.15033)

Analytical solutions to stream-power incision along river paths make erosion age an input rather than requiring a geological-time loop. Extending to a 2D landscape requires consistency between the drainage network and elevations; their multigrid-accelerated iteration and hillslope/landslide treatments are particularly relevant. It is not a simple one-pass height formula, and its assumptions should be respected. Useful for generating mature-looking relief at multiple effective ages without running every historical timestep. Try this if the Schott-style pipeline needs a stronger large-scale morphology/age component, or compare both directly. Do not mix incompatible assumptions from multiple papers without identifying their roles.

### 5.3 Cordonnier et al. (2016): Large Scale Terrain Generation from Tectonic Uplift and Fluvial Erosion

- [DOI 10.1111/cgf.12820](https://doi.org/10.1111/cgf.12820)
- [Publication page](https://www.cs.purdue.edu/cgvlab/www/publications/cordonnier2016large/)

A valuable route for the macro landscape level: prescribe broad uplift and evolve relief and drainage together. Terra already possesses meaningful tectonic context, so the uplift field need not be manually authored. The difficulty is that crust age is not mountain age and instantaneous plate velocity is not vertical uplift. Consider exposing the existing uplift/deformation proxy or an inexpensive persistent integrated uplift/erosion history in the snapshot (not required for the first prototype). Use regional effective uplift as a spatial conditioning field; avoid simply running global tectonics a second time locally. This paper can also inform a high-quality procedural initialization of the macro landscape.

### 5.4 Braun & Willett (2013): efficient implicit stream-power solver

- [Paper](https://www.sciencedirect.com/science/article/pii/S0169555X12004618)

For a directed receiver graph, fluvial incision can be written `dz/dt = U − K A^m S^n`. With n=1, fixed drainage during a step, receiver j solved first and physical link length L_i, an implicit step is

```
a_i = dt * K_i * A_i^m / L_i
z_i(new) = (z_i(old) + dt*U_i + a_i*z_j(new)) / (1+a_i)
```

Use appropriate water/sea/closed-basin boundary conditions; suppress incision on virtual uphill links; avoid routing ocean bedrock as exposed land. If using Q instead of A, calibrate K for the units of Q. For A in m² and dimensionless slope, K has units m^(1−2m)/time. A common starting experiment is m around 0.4–0.6 and n=1, not a law of nature. For n≠1 solve the monotonic scalar equation or choose a tested explicit alternative. The downstream-first incision solve is O(N) given the graph; drainage extraction/priority flood, graph rebuilding, diffusion and sediment transport are additional costs. Implicit stability does not guarantee accurate drainage over arbitrarily large timesteps. Recompute the receiver graph between iterations when shape changes, and distinguish steady-state from transient behavior.

At equilibrium `S = (U/(K A^m))^(1/n)` if U>0 and other transport terms are absent. This is a useful starting profile or analytical constraint, not a general solution for deltas, glacial valleys, flat lakes, zero uplift or finite catchments. Limit equilibrium bias to environments that justify it.

### 5.5 Structured procedural erosion — fast fallback and sub-grid detail

- [Real-time Terrain Enhancement with Controlled Procedural Patterns (2023/24), DOI 10.1111/cgf.14992](https://doi.org/10.1111/cgf.14992)

Study controlled oriented ravine-like patterns driven by coarse gradient, amplitude and local direction. This is more promising than generic isotropic ridged noise. It could support attractive always-available terrain at Max, or details below the finest simulated spacing when an erosion pass would be excessive. Use it as a consistent residual compatible with slope/valley orientation and drainage constraints. If it alone achieves the required visual quality in some landscapes, numerical erosion can be narrower in scope. Do not treat it as a physical sediment-transport simulation.

### 5.6 Optional frontier: stochastic geomorphological transport (2026)

- [McDonald & Cordonnier, DOI 10.1145/3811336](https://doi.org/10.1145/3811336)
- [Project](https://erosiv.studio/publications/stochastic-geomorphological-transport) · [Official code](https://github.com/erosiv/geotransport)

Investigate as an alternative for especially convincing deposition, braided rivers, meanders and deltas if simpler stream-power/thermal approaches cannot produce them. A stochastic particle-based parallel transport method targets geomorphological time scales and multiple transported quantities. It is more complex; benchmark and verify deterministic scheduling/randomness, memory, integration and license before adopting. Not a prerequisite for phase one.

## 6. A minimal defensible regional solver prototype

The following is a proposed independent baseline against which to compare the research methods. It is not a claim to reproduce their exact algorithms. A high-quality adaptation of a reference algorithm may make this baseline unnecessary. Choose one primary solver rather than implementing every option.

### 6.1 Inputs and initialization

Use a fixed aligned domain with halo, metric coordinates, immutable parent heights, parent drainage/outlet/inflow constraints, climate normals and geology proxies. Keep units explicit throughout (prefer SI or explicit km/m and time conversions). Geometry inputs:

- Broad elevation, relief amplitude, coast and lake level; mean parent elevation and plausible local maximum relief constraints. At present `GlobeFields` interpolates triangular cell centers/vertex averages, so the coarse reconstruction may show triangular facets. Explore a slope-continuous interpolation or low-pass base preserving broad relief. Avoid shifting continents/coast substantially.
- Initial mountain orientation from smoothed topographic gradients/curvature or, where credible, plate collision/uplift direction. Tectonic boundaries alone do not tell actual ridge orientation. Seed anisotropic uplift/bedrock patterns in stable geographic or material coordinates, respecting smooth transitions.
- Long-term representative runoff (convert mm/year to m/year or m/s), not instantaneous rain. Use cell area in m² to initialize Q in m³/s if needed. Climate fields may need stable averaging; in a first implementation freeze them at a geological revision. Use prescribed upstream flux from parent.
- Erodibility from defensible proxies (e.g. bedrock age/rock class if actually available, ice, substrate and runoff). Do not map continental crust age directly to landscape maturity. Provide a default if geology does not support a parameter; don't fabricate a detailed geological history.
- Ice-covered terrain: avoid assuming ice prevents all erosion; actual glacial erosion differs from fluvial. For now protect major ice surfaces and optionally use glacial morphology presets; later add ice-directed valley widening and cirques if worthwhile.

Initialize the fine terrain with structured residuals **before** erosion. Preserve the parent low-frequency shape and control how much fine-scale uplift, relief and incision may change it. Add different detail bands at successive scales, using deterministic sampling. Do not place all relief in a noise field and then merely carve tiny scratches. Consider initializing the macro level directly using a river/uplift-constrained landscape, then amplify.

### 6.2 Routing and erosion loop

Suggested skeleton:

```text
for level from macro to aerial:
    z = prolongate(parent.bed) + stableStructuredResidual(level)
    installParentConstraints(z, parent.rivers, sharedBoundary, baseLevels)
    repeat until convergence or chosen iteration budget:
        graph = routeDrainage(z, trueOutlets, depressionPolicy, parentConstraints)
        Q = accumulate(graph, localRunoff * cellArea, exteriorInflow)
        z1 = implicitIncision(z, graph, Q, effectiveUplift, K, dt)
        z2, sediment = hillslopeAndDeposition(z1, Q, sediment, dt)
        z = constrainParentAndShore(z2, parent, sharedBoundary)
        checkConvergence(z, graph, Q)
    graph = routeDrainage(z, ...)  // final bed, not stale graph
    Q = accumulate(graph, ...)
    extractWaterAndMaterials(z, graph, Q, sediment)
    publishValidatedImmutableInterior()
```

Use Priority-Flood ([Barnes, Lehman, Mulla 2014](https://doi.org/10.1016/j.cageo.2013.04.024), [reference implementation](https://github.com/r-barnes/Barnes2013-Depressions)) or adapt Terra's existing `DrainageFlood` where appropriate. Filled height is a routing aid, not automatically the displayed bed. Choose a policy distinguishing real lakes, genuine closed basins and small numerical pits. Keep flow acyclic, with explicit tie-breaking and outlet labels. D8 is a simple baseline but can show cardinal/diagonal grid artifacts. [Tarboton D-infinity](https://doi.org/10.1029/96WR03137) apportions flow between two facets/directions; it reduces some forms of discretization but does not eliminate bias (see [2025 comparative evaluation](https://esurf.copernicus.org/articles/13/239/2025/)). Compare D8, a multi-flow method or an irregular graph only if the visual or metric evidence warrants the added complexity. Multi-receiver implicit incision needs a consistent definition of effective slope and graph order; do not apply the single-receiver formula unchanged.

For convergence, use normalized height residual, fraction of changed receiver connections, preserved parent crossings and visually meaningful evolution, not an arbitrary number of passes. Try 4, 8, 16, 32 graph rebuilds on identical inputs; report cost and improvements. Multigrid coarse-to-fine can reduce iterations. Reuse arrays, primitive indices, heap storage and metric edge lengths; avoid object-per-cell allocation. A priority-flood graph can be reused for several small safe height changes, but must be rebuilt when routing changes materially. Determinism must be independent of thread scheduling. Add cancellation checks at bounded intervals; do not publish partially solved data as final.

### 6.3 Hillslopes and sediment

A pure channel incision model makes needles, triangular slopes or deep narrow scars. Add a simple physically interpretable hillslope component. Linear diffusive flux `q_s = −D∇z`; in a closed domain `∂z/∂t = D∇²z` conserves material with no boundary flux. On steep slopes use a nonlinear critical-slope transport or mass-wasting redistribution, capped or solved stably. For explicit 2D uniform diffusion with 4-neighbor Laplacian, timestep bound is approximately `D dt / dx² ≤ 1/4`; metric variation and nonlinear slopes demand stricter care or implicit/semi-implicit treatment. Do not use a resolution-dependent blur as a substitute for a controlled process. Rock and sediment have different transport/erosion behavior; keep nonnegative sediment thickness. If modeling a deposition capacity, define units and a per-cell mass balance (input + erosion − deposition − outgoing), transport downstream and retain sediment in legitimate depressions or export through named boundaries. Couple deposition to reduced gradient/transport capacity rather than paint a color from flow alone.

For render-only terrain, an approximate depositional model is acceptable if visually credible, bounded and hydrologically coherent. It need not conserve global authoritative mass; do not claim it does. Enforce within-domain balance if a model advertises it. Avoid raising a channel floor above its upstream water surface when adding sediment, unless intentionally forming a dam/lake and rerouting. Evaluate sedimentary lowlands independently; steep mountains are not the only landscape class.

### 6.4 Geological age and conditioning

The effective local evolution duration can be an explicit generation parameter (years or dimensionless aging parameter) conditioned by recent uplift and erosion history. New ranges: high uplift/relief, steep drainage. Old uplands: low effective uplift, rounded interfluves and gentler valleys. Arid ranges: episodic incision, exposed rock, sparse cover. Wet ranges: dense drainage, strong slope-driven vegetation differences. Distinguish these through parameters and morphology, not color names. A fast initial version may use topographic roughness and long-term runoff; avoid expanding persistent geological state until a visual prototype demonstrates value. If history is introduced, keep fields small and material-attached, evolve them at coarse geological cadence, include in checkpoint/version migration, and benchmark Max throughput.

### 6.5 Preserve fine details without undoing erosion

Disable post-erosion 220 m ridge geometry initially. If fine residuals are needed after solve, restrict amplitudes to unresolved wavelengths and make them directionally consistent with solved slope/curvature and drainage. Suppress displacement near channel floors, floodplains, shorelines and water boundaries; prefer normal/material detail for very small features. Derive a confidence/allowed amplitude field from distance to drainage and parent scale. Verify that the final bed still drains correctly, not just the pre-noise bed. Anti-alias microdetail by projected surface footprint, including oblique foreshortening, and keep macro geometry invariant.

## 7. One landscape, one drainage network, one material system

The terrain solver's output must be rich enough to render the landscape it actually generated. Avoid exporting only an elevation bitmap and then invoking independent coarse river geometry and uniform materials. Keep the smallest set of fields sufficient to reconstruct the following consistently (not necessarily one GPU texture per field):

| Field | Use |
|---|---|
| Canonical solid/bed height and min/max hierarchy | Geometry, picking, occlusion, normal generation, shoreline |
| Flow direction/receiver, basin label, contributing area or discharge | Coarse-to-fine constraints, channel extraction, valleys |
| Channel centerline/width/depth, water surface and wet coverage | Visible stream and river geometry, continuity and bank material |
| Lake level and connected wet footprint | Flat or physically plausible water surface, true shoreline |
| Sediment thickness or honest depositional proxy | Floodplains, fans, deltas, gravel/soil substrate |
| Slope, curvature, local relief, height above drainage | Rock, vegetation, snow, floodplain and subgrid morphology |
| Stable climate/geological conditioning | Local materials, generation reproducibility, aging |

Derived fields can be computed on demand or discarded after extracting compact channel data. Do not retain a full double-array solver state in the resident GPU cache. A CPU reference height sampler and ray intersection should see the same committed data as the GPU. If storing water surface and bed separately, pick and render the first visible intersection; the bed under an ocean is not the visible terrain.

### 7.1 Rivers: draw the solver's network

Extract channels from the **final** receiver graph after constraints and fine details. Use a drainage-area/discharge threshold appropriate to each physical scale; a 72,000 km² minimum is unsuitable for aircraft altitude. Realistic widths must depend on discharge, slope and environment, with reasonable lower and upper bounds. Start with a calibrated power-law proxy `width = a Q^b`; b roughly 0.4–0.6 is a candidate to tune, not a universal parameter. For unresolved streams, coverage is based on projected width and footprint rather than drawing every small channel as a huge blue stripe. Confluence continuity and downstream monotonic water surface matter more than picturesque arbitrary meanders.

Use the existing coarse `PlanetChannels` network as parent constraints if useful, not as an independent valley-carving pass imposed on finished eroded terrain. The regional network should inherit major crossings and accumulated flow. A parent reach connecting two ~144 km cells is not a precise river centerline; use corridors with enough freedom for fine relief to select a plausible path while preserving outlets and connectivity. Fit curves in local terrain coordinates, verify slope and banks after smoothing, use gradual valley shaping, and never draw water uphill over a ridge. Prefer meandering on broad low-gradient alluvial plains, straight constrained mountain channels, and braided sediment-rich corridors where the morphology supports them. If this requires replacing `PlanetChannels`, do so. Global fallback and detailed river geometries should describe the same large network; do not show both competing rivers.

### 7.2 Lakes, deltas and coasts

Current coarse lake height is coverage-weighted then blended into the bed, which does not establish a coherent fine wet mask. Use a connected depression at a parent-constrained level; keep a flat water surface within the connected basin (constant radial height for planetary lake if using sphere). Endorheic basins and spill links must remain valid. Generate signed distance or comparable shoreline coverage from the actual bed and water level. Water should not appear as isolated uphill streaks. Coarse lake storage is authoritative; local detailed extent is inferred within tolerance, not fed back into global water balance by a rendering job.

Coasts should have coherent shelf relief and small-scale irregularity that fits the parent coastline. Distinguish cliff, beach and delta using slope, sediment and exposure. The current shelf fan can be replaced by consistent down-gradient deposition. If allowing small islands or delta growth inside an ocean cell, bound low-pass area/volume discrepancy and do not invent a new continent. Keep the same shoreline across LOD; classify water by a stable height surface and use pixel coverage for the boundary, not camera distance to decide if land exists. Reflections, depth-dependent absorption, shallow turquoise tones, wind-driven wave normals and sun glint already have a useful baseline. Do not spend weeks on ocean shaders while the land remains incoherent.

### 7.3 Materials should follow actual landform structure

The current material system is continuous, which is worth preserving conceptually. Its input is mostly a coarse material palette plus slope and noise, with little fine-scale placement. Reconstruct *distributions* of vegetation and bare ground, rather than uniformly tinting a whole cell. Use parent cover fraction as a broad constraint, not an exact material at every point. Suggested initial fields:

- Trees: long-term warmth and moisture, local relative elevation, slope and soil, water availability, snow/ice, exposure. Concentrate humid forests in suitable valleys and sheltered slopes, expose steep cliffs, create irregular clusters and natural forest edges. Do not produce agricultural fields or roads absent a civilization model. Aerial canopy texture can be a procedural material/normal layer, not geometry for individual trees.
- Snow/ice: local altitude-adjusted temperature, seasonal snow supply, slope retention, aspect and persistent ice. Retain the good existing lapse-rate concept (~6.2 °C/km as heuristic), but derive the snowline consistently from the same terrain. Avoid steep-slope threshold flicker when LOD changes. Glaciers can show directional flow texture and glacial valley morphology; actual ice thickness remains globally authoritative unless redesigned.
- Rock/soil: use slope/curvature and substrate proxies to expose striated rock, scree below steep faces, soil-covered lowlands. Oriented bands can follow structural geology where available; don't make every rock globally parallel. Add material variations at multiple physically meaningful scales, not just a slight multiplicative noise tint.
- Floodplains and deltas: local height above nearest drainage (HAND-like proxy), slope, deposition and channel width. Low-gradient sediment-rich reaches should read as a connected corridor with gravel bars and wet vegetation. Don't paint blue or brown along a path that doesn't match the bed.
- Deserts: distinguish smooth dunes, exposed desert mountains, sedimentary badlands and flat basins. Dunes should depend on sand supply and prevailing winds rather than generic mountain roughness. A simple well-conditioned approximation can be enough initially.

Make normals and materials independent of interaction mode. Derive stable gradients from canonical terrain at appropriate scale (central differences, precomputed gradients or mesh normals); avoid multiplying height gradients by an arbitrary gain to conceal weak morphology. At lower render resolution, filter material coverage, specular response and normals instead of switching the underlying surface. Test raw unlit terrain, fixed-sun hillshade and full beauty render. Good materials cannot compensate for unnatural topography, but natural topography alone does not look photographic.

## 8. Rendering: keep ray marching only if it earns its place

The current ray marcher has been a good compact way to get a perspective planet without mesh LOD. But the most expensive part of the new system produces explicit heightmaps, and this changes the trade-off. Do not automatically build a second renderer or rewrite KorGE. First benchmark three paths on exactly the same terrain, camera and lighting, including grazing angles. Prefer the least code that meets quality and speed. Consider a simple offline mesh renderer for the terrain prototype so solver quality is not confounded by shader artifacts.

### Option A — improve the existing ray-heightfield intersection

- Separate ray intersection of canonical solid/water terrain from filtering of high-frequency shading details. Do not evaluate an arbitrarily different terrain height at each marching distance. If using a filtered geometry hierarchy, select conservative bounds from full unresolved terrain; a coarse display cannot hide geometry the ray should hit.
- Use [Tevs, Ihrke & Seidel (2008), Maximum mipmaps for fast, accurate, and scalable dynamic height field rendering](https://doi.org/10.1145/1342250.1342279) as a starting point. Build min/max bounds for each tile/level, and descend only where a ray intersects the terrain's conservative bounding volume. Account for curvature, tile projection and any additional procedural displacement/water. Maximum/interval mipmaps are not ordinary averaged texture mipmaps. Parent bounds must include children and all filter residuals. An exact bilinear-heightfield cell intersection or robust bracket refinement can be a leaf method; test steep and grazing rays against a reference. A planar algorithm must be adapted for the spherical domain.
- Separate no-hit, ocean-hit and budget-exhausted outcomes. Never silently present a sea surface through real land because a ray reached 72 steps. Keep an explicit diagnostic failure counter and a conservative fallback; if necessary use a coarser *valid* surface intersection with known error, or change the renderer. Ensure CPU and GPU algorithms agree within quantified tolerance.
- Precompute terrain slope/normal and shadow-related fields if this reduces per-pixel work. A static regional tile is a good opportunity to avoid repeated expensive noise, river lookup and terrain evaluations. Terrain shadow rays need the same conservative geometry as primary rays; skip or approximate distant fine shadows intentionally, not by changing the terrain's actual height. Cache precomputed lighting only if sun direction or other inputs allow it.

### Option B — rasterized terrain patches

Consider a conventional displaced heightfield mesh near the camera (vertex shader samples a height texture, or CPU-generated vertices with a shared index buffer), with view-frustum culling, screen-space LOD and shared borders. [Losasso & Hoppe (2004), Geometry Clipmaps](https://hhoppe.com/proj/geomclipmap/) and the [GPU-based implementation chapter](https://developer.nvidia.com/gpugems/gpugems2/part-i-geometric-complexity/chapter-2-terrain-rendering-using-gpu-based-geometry) illustrate efficient nested regular grids. Use them as references for rendering residency/geometry, not as a substitute for erosion hierarchy. A stable cube-sphere patch mesh/quadtree is another route. Continuous morphing should only interpolate between consistent LODs and maintain shared edges; skirts can hide cracks but should not hide incorrect drainage or silhouettes.

Use camera-relative local positions or high/low precision coordinates to avoid loss of precision at Earth radius. Near/far plane precision, depth ordering, atmosphere integration, cloud occlusion and sea surface require deliberate design. Investigate actual KorGE AG capabilities, vertex textures/mesh API, depth buffers and target GPUs; the existing renderer packs three texture slots due to batcher limitations, not necessarily a fundamental GPU limit. Verify support and GLSL compilation with an isolated minimal prototype. Do not assume a newer OpenGL compute feature or arbitrary sampler budget is available on the user's machines. If a custom render pass eliminates texture-slot hacks cleanly, consider it; avoid porting the entire engine. A rasterized terrain patch can yield both robust silhouettes and lower fragment work, but only a benchmark can settle this.

### Option C — hybrid or unified replacement

A hybrid can keep the orbital ray-renderer and draw rasterized local terrain into a consistent depth/atmosphere pipeline. Both must share canonical height, water and material fields, and transition without independent worlds. One approach is to use a common globe/terrain mesh at all altitudes with view-dependent patch resolution; another is to composite local patches with a ray-rendered far field using true depth and common atmosphere. Do not blend two incompatible rendered images just to disguise a mode switch. The boundary between far and near representations must not cut mountains or duplicate water. Prototype the actual transition before committing. If Option A works well, skip the hybrid complexity.

### Rendering acceptance experiment

Use a synthetic ridge that the current marcher might skip, the same eroded Alpine-type patch, a low sun and a tilted aircraft camera (including horizon), plus a view over the ocean. Capture image comparisons with fixed lighting. Measure GPU and CPU frame times, missed intersections, actual framebuffer/render resolution, memory and upload times. Compare ray tracing against dense step/bracket or exact heightfield-cell intersections for CPU and sampled GPU rays. For a rasterized prototype check depth and silhouettes against the reference. If the solver looks beautiful under a conventional mesh but poor in Terra, the integration is the problem. If all renderers show ugly terrain, improve the solver first.

## 9. Scheduling and performance: don't pay for what cannot be seen

Terra's physical mesh frequency 35 gives a geological step of about 390,625 years (`25,000,000 / round(sqrt(24500/6))`, integer division). At a reported 3–4 Myr/s this is ~7.7–10.2 geology steps/s. Detailed erosion work cannot usefully keep up with revisions at Max. The global erosion is already periodically integrated (~2 Myr cadence) by `Tectonics.erode`; keep this baseline until there is a specific reason to change it. Avoid additional full global reconstruction, texture allocation or repeated `HydrologyTopology` construction at every geological step merely to support rendering.

**Scheduling policy should depend on actual useful lifetime, visible footprint and measured cost, not a single hardcoded speed threshold.**

- Max / rapidly changing geology: no new high-resolution solver jobs, no expensive global terrain synthesis beyond fast fallback, no compute queues accumulating stale work. Cancel active optional jobs promptly and release their CPU/GPU scratch. Maintain the last coherent appropriate representation until a geological revision invalidates it; never retain obsolete local geography on a continent that moved. Render fallback using stable cheap procedural/structured terrain. Do not change the physical solver's timestep as a result of rendering load.
- Intermediate speeds: allow low-cost macro reconstruction only if the committed geography is expected to remain relevant for enough wall-clock time to build and display it. Use predicted lifetime plus observed achieved simulation speed, not requested speed alone. A paused world is eligible regardless of previous speed setting. The current `geographyLifetime >= max(1.8,4*buildSeconds)` concept is reasonable as a starting point, but schedule per level/quality and use hysteresis, separate measured latency by tile size/solver, and prefetch only within budget.
- Real time/paused: prioritize missing visible foreground detail and keep work running during panning subject to frame budget. Pin currently used data; prefetch based on direction and footprint. Do not continually cancel a job merely because a pointer moves a few pixels. A completed tile is reusable even if no longer visible, provided revision matches and cache budget allows. Avoid scheduling high-resolution horizon tiles that have subpixel error. Publish progressively only when a new level adds compatible detail, not each unstable erosion iteration.
- Separate worker ownership from UI; region build reads immutable snapshot/parent inputs, writes private buffers, checks cancellation at bounded intervals, and never mutates global state. Use a bounded worker count (one low-priority/limited worker initially), bounded memory pool and priority queue. GPU compute is optional: it can compete with rendering and may not be supported. Consider CPU first, optimize proven hotspots later. Prewarm caches only when beneficial. Use a latest-valid revision plus stable inputs; discard late completion from old worlds or incompatible parents. Test cancellation at each stage, shutdown, load and regeneration.

Set explicit resource ceilings and measure them. A 513² tile of 16-bit elevations costs ~0.53 MB before gutters, materials, water, pyramids, CPU metadata and alignment. At 4× float arrays the same tile costs ~4.2 MB; ten double scratch arrays cost ~21 MB during solving. A 4097² grid with eight double arrays exceeds 1 GB scratch alone. Illustrative first budgets: 64–128 MB resident terrain data, a separate 64–128 MB bounded CPU scratch/cache budget, one worker, modest upload quota per frame. These are tuning proposals, not requirements; report actual overhead of texture packing, copied global atlas, GPU caches and JVM GC. Prefer compact `FloatArray` or packed storage for published fields, double precision where numerical error matters, avoid copying the global texture into every regional object, and manage GPU resource release explicitly. If using a shared atlas, allocate slots and upload subregions rather than reconstruct an entire large atlas every tile if supported. Avoid silent 16-bit saturation: the current 0.5 m signed encoding covers only approximately −16.384 to +16.3835 km while the ray outer bound is 22 km. Define/document physical bounds and representation consistently, verify sample precision and GPU formats.

### Benchmark gates

1. Before changing code, record baseline Max throughput over a fixed simulated interval (e.g. 50–100 Myr after warmup) using identical seed/frequency/initial save. Test headless if possible and interactive with same viewport, orbit and aircraft view. Report both, because GPU and texture upload contention may alter simulation worker performance. The user's 3–4 Myr/s is the experiential target, not a hardware-independent benchmark result.
2. Repeat with new optional work disabled/at Max. Aim for no material throughput regression, initially within ~5% of measured baseline under comparable conditions; treat persistent >10% regression as a blocker unless explicitly agreed. Use multiple runs and variance, not a single maximum counter.
3. At real time/paused, choose target frame budget based on actual development hardware. Initial target is 30–60 FPS usable camera movement (p95 ~33 ms or less if targeting 30 FPS), no visible long blocking upload, coarse first image immediately, first useful regional detail in ~0.5–2 s and further refinement over a few seconds where warranted. These are experimental UX targets; do not sacrifice coherence to hit arbitrary latencies. Measure resolution, render cost, worker queue and memory simultaneously.
4. Switch repeatedly between Max and real time while moving. No stale tile job may publish for the wrong geography. Measure time to cancellation and resource recovery. Warm cache returns should be fast and deterministic. Cache size and long traversal should not leak memory.

## 10. Global physical erosion: useful, but not the primary fix

The previous plan (`PLAN-5.md`) discusses improving physical erosion and sediment deposition. The erosion commit leaves this unchanged. Do not assume local reconstruction should replace `Tectonics.erode` or vice versa. The user needs a beautiful stable local renderer now; global erosion can be improved independently when there is evidence of bad mountain evolution, sediment behavior or performance. Avoid scope creep during the first visual iteration.

If it becomes worthwhile, inspect `Tectonics.erode` carefully: it routes prior runoff over newly projected geography, uses normalized cell areas, removes from material columns and deposits via fan searches. It is already a rudimentary stream-power-like process. The physical elevation response is not equal to thickness removed: crust buoyancy, root relaxation and sediment compensation change surface height. An implicit height equation cannot be translated directly into removal of crust thickness without accounting for this response. Preserve solid material accounting, area weighting, sea-level/water conservation, plate rotations and save/load continuity. A global solver can reuse drainage ordering, avoid unnecessary full lake subdivision for erosion, use simpler deposition and benchmark expensive fan BFS. If adding history fields, keep them material-local and advect/merge/split with crust. Do not make global evolution depend on what the camera sees or on completion of regional jobs. Revisit the earlier plan if this becomes a separate workstream.

## 11. Validation: make beautiful landscapes an explicit requirement

### 11.1 Numerical and integration regression tests

Add tests that fail with the current single-region replacement architecture before fixing it. Unit tests of an isolated solver are necessary but not sufficient; coordinator-level state-machine tests and GPU integration tests matter. Use deterministic fake builders/dispatchers so asynchronous completion order is controllable; test with real worker in integration. Suggested tests:

| Test | Observable success criterion |
|---|---|
| Overlapping region completion | Resident refined points do not drop to zero detail merely because new result arrives; no global opacity reset |
| Fixed geographic identity | Same fixed world point sampled in both overlapping tiles, before/after pan, eviction/revisit, and after different request orders; height/water/normal agreement within chosen LOD tolerance |
| Revision/season identity | At paused or real time, geometry for same key remains invariant after ordinary weather changes; all generation inputs covered by key; new geological revision does not display stale region |
| Boundary and LOD seams | Shared border samples and parent crossings consistent; no cracks, mismatched river endpoints, direction discontinuity or low-frequency shape jump; test cube seams/poles/date line |
| Camera/refinement | Stationary absolute camera pose unaffected by async publication; picking and cursor anchors agree with rendered depth; geometric scale stable during resolution changes |
| Drainage | Acyclic routing; valid outlet or closed basin; discharge balance incl. boundary inflow; no uphill incision on spill links; final visible water follows solved bed |
| Sediment | Nonnegative thickness; mass balance with named export if conservation claimed; no unintended dams or discontinuous flat lake levels |
| Resolution convergence | Downsample fine result: broad elevation, parent valley/outlet identity remain within tolerance; compare multiple grid spacings to expose unit/resolution-dependent incision |
| Solver reproducibility | Fixed inputs produce stable output independent of worker order, cache and traversal; finite bounded heights; no seam-generated patterns |
| Ray robustness | Reference vs CPU/GPU for steep peaks, grazing rays, shore, water, terrain ceiling, region boundary and high latitude; distinguish no-hit from budget exhaustion |
| Job lifecycle | Cancellation, stale completion, world load/regenerate, speed transitions and shutdown cannot mutate authoritative state or publish wrong generation; bounded resources |
| Physical independence | Identical world evolution/checkpoint with refinement enabled/disabled and different camera paths; existing DeepTime/WorldArchitecture/WorldTerrainUpdate tests still pass |

For continuity quantify error in world units and projected pixels. At identical LOD/revision shared canonical border samples should match to encoding/float tolerance (e.g. ≤1–2 m if using 0.5 m quantization), not hundreds of metres. Fine interior detail may differ from a parent approximation by design; constrain low-pass error, silhouette shifts and feature identity. Select tolerances based on spacing and screen-space error, not a global 1 m rule for all LOD. At fixed pose, once settled, identical images within reproducible shader/AA tolerance; on a pan path compare reprojected world-coordinate features rather than raw frames at different poses. Record error distribution and worst case, don't hide bad seams in averages.

### 11.2 Visual benchmark suite

Use real reference landscapes to develop a sense of shape and scale. For quantitative comparisons, [Copernicus DEM GLO-30](https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM) is an accessible candidate (a surface model, not everywhere bare-earth elevation; observe attribution/usage terms). Other public elevation datasets or geological reference images are fine. Do not use real Earth data as the generated planet unless explicitly desired; use it as an offline reference. Compare real DEM downsampled to a Terra-like coarse level, then reconstructed by competing algorithms. This separates the inherent information loss from the generator's deficiencies. Avoid trying to reconstruct exact real-world mountains from coarse data; compare plausibility and statistics.

For each scene use identical camera, sun, FOV, color mapping and height scale in A/B comparisons. Select multiple seeds (not just the most flattering mountain preset). At minimum capture:

- Young Alpine/Himalayan-style mountains: connected peaks and ridges, branching valleys, snowline and rock exposure; close foreground at 10 km, inclined aerial view, 100–500 km overview.
- Old humid upland: rounded interfluves, drainage branching, varied forest/grass instead of identical sharp peaks.
- Arid mountains/badlands: intricate ravines and layered exposed rock, sparse vegetation, physically plausible valleys.
- Broad humid lowland: wide alluvial valley, connected river/tributaries, vegetation and floodplain; no artificial mountain noise in flat terrain.
- Coast/estuary: shelf, cliffs/beaches, river reaching ocean, islands only where compatible; delta if conditions justify it.
- Glaciated mountains/high latitude: ice and snow consistent with topography, broad glacial valley where appropriate; polar/date-line and cross-domain seam tests.

Save contact sheets of fixed-view stages (coarse, old procedural, current erosion, candidate erosion only, final shaded). Save short camera paths panning, stopping, revisiting, zooming between 200/50/10 km and tilting to horizon. Also capture real-time and geological speed transitions. If possible create an automated screenshot test harness with seed and camera inputs, but avoid shipping a giant debug UI. Metrics: slope distribution, local relief at several window sizes, drainage density/branching, directional anisotropy/grid artifacts, longitudinal river profiles, hypsometry, low-pass error, local curvature, roughness/spectral energy by wavelength and visual appraisal. These metrics should inform aesthetic decisions, not replace looking at terrain. An aesthetically pleasing result should read as a connected landscape, not foam, generic fractal mountains, repeated noise cells, rectangular patch boundaries, flat plastic grass or over-sharpened ridges.

### 11.3 Success gates rather than a feature checklist

- **Continuity gate:** no brief regression to fallback in already covered geography; fixed-pose publication and repeated camera traversals pass regression. User can move around a region without the landscape morphing.
- **Terrain-quality gate:** bare eroded heightfield visibly superior to prior fallback at 10 km, across multiple landscape classes and seeds. Detailed valleys/ridges have coherent spatial organization. If it does not look superior, discard or improve the solver rather than burying the result in shaders.
- **Integration gate:** rendered rivers/shorelines coincide with landforms; scene materials and lighting remain consistent across movement and LOD. Rendered image is demonstrably better, not just solver output.
- **Performance gate:** Max throughput remains essentially at baseline, stable memory, acceptable p95 camera frame times and bounded refinement latency.

## 12. Suggested delivery sequence and decisions for the implementing agent

This is deliberately staged to avoid another broad overhaul whose individual effects cannot be evaluated. The sequence is a suggestion; parallel independent experiments are welcome, but integrate only after they show value.

**Milestone 0 — baseline and diagnosis.** Reproduce the user's movement path, document the actual prettier representation, capture benchmark and debug renders. Reuse existing code temporarily. Add the smallest regression test for region publication and a fixed-pose visual harness. Do not tune erosion or change materials before separating the causes.

**Milestone 1 — terrain identity and presentation.** Fix `regionalOpacity` reset, resident lifetime, camera altitude and interaction quality switch. Retain/prefetch valid regions, add bounded cache/hysteresis, make publication atomic. If this is quicker than a new hierarchy, ship as a small intermediate commit. Record remaining overlap disagreements. A full rewrite can subsume this milestone, but the test must pass independently of solver quality.

**Milestone 2 — isolated solver research/prototype.** Study Schott's reference code and Tzathas's method. Compare old two-pass heuristic against one research-based amplification and, if necessary, an implicit rerouting/diffusion baseline. Use a real downsampled DEM and procedural Terra macro terrain, with fixed parent drainage/outlets. Test 100–250 m regional and 25–100 m foreground resolution, several iteration budgets. Inspect plain heightfields/hillshade before adding material noise. Decide which algorithm is actually worth keeping. Prefer deleting `erodeLandscape` over accumulating more heuristic branches if the alternative wins.

**Milestone 3 — canonical hierarchy and hydrology.** Implement one fixed spatial address scheme, shared parent boundary contracts, region halos and nested stable data. Export final drainage/bed/water/material fields. Start with one parent + child, then adjacent domains, then seams and mixed LOD. Make jobs deterministic and independent of view. Integrate the chosen solver. Delete redundant anchor-based region replacement and legacy recarving where they conflict. Handle speed-aware cache and versioning. Test overlap, revisit, boundary inflow and high-speed cancellation.

**Milestone 4 — renderer feasibility and integration.** Use the same solved heightfields in the current shader and an alternative reference/mesh prototype. Select improved conservative heightfield tracing or rasterized patches on measured merit. Integrate one coherent representation for camera, picking, visible water, normals and shadows. Remove duplicated or incompatible geometry paths wherever possible. Improve material distribution and shading only on a stable baseline; use the terrain-derived channels, snow/vegetation and sediment. Keep atmospheric work largely separate, unless a diagnosed haze/lighting defect is masking quality.

**Milestone 5 — polish and performance.** Capture full scene suite, motion video and comparative metrics. Validate Max throughput and memory after warmup. Reduce redundant code, arrays, legacy passes and shader branches. Use actual hardware capability and performance data to choose resolution/quality settings. Expose at most meaningful user-facing settings; the default should look good without expert tuning. Expand glacial/coastal/desert processes only where the references show a genuine need.

**Possible deletion candidates (conditional, not orders):** `RegionalLandscape.kt`'s existing two-pass heuristic and camera-centered ownership; single-region `regionalOpacity` state; post-erosion ridge noise; legacy fine-region `PlanetChannels` carving; duplicated CPU/GLSL sampling branches; separate ad-hoc terrain normal mode; unnecessarily duplicated full global texture per tile. The existing global climate and geology are not untouchable, but changing them without a clear benefit to this task is unnecessary. Preserve any code that proves itself in the comparison.

**Questions the implementing agent should decide explicitly:**

1. Is the visually preferable existing terrain the fallback, the eroded patch, an intermediate blend, or full-resolution shading? What evidence demonstrates this?
2. Does a better erosion model yield desirable relief at 100–50 m without unrealistic loss of parent mountain identity? Which algorithm, what runtimes, what parameter sensitivity?
3. What fixed spatial hierarchy and parent drainage constraints are simplest to implement with Terra's sphere? How do independently requested neighbors agree without depending on request order?
4. Is ray marching still the cheapest reliable representation for explicit terrain, or should local geometry be rasterized? What comparison supports the choice?
5. Which fields should be persisted per region versus derived on demand? What cache memory, job concurrency, and revision policy are sufficient?
6. What measurable Max throughput and frame time did the changes actually achieve? What was sacrificed or deferred?

Provide a concise implementation report with commit IDs, changed architecture, reasoned deviations from this plan, test results and benchmark methodology. Include same-camera before/after views and note any remaining discontinuities or ugly landscape classes. A passing Kotlin build is not proof of visual success. If time is limited, deliver the continuity fix and a convincing isolated erosion prototype rather than a premature full integration. Do not claim the landscape is realistic until it has been inspected at the user's actual viewing scales.

---

## Research index

Primary reading order: Schott et al. 2024 (amplification + reference implementation); Tzathas et al. 2024 (analytical erosion + multigrid); Braun & Willett 2013 (implicit incision); Barnes et al. 2014 (routing); Cordonnier et al. 2016 (uplift-conditioned terrain); controlled procedural patterns for fast fallback; Tevs et al. 2008 and Losasso/Hoppe 2004 for rendering feasibility. The 2026 stochastic transport work is optional exploration. All public references above were checked at the level of bibliographic records/project descriptions and linked code availability on 2 December 2026; full paper reproduction, GPU feasibility, benchmark numbers and code license compatibility remain tasks for the implementing agent. No repository edits or runtime tests were performed by the author of this plan.
