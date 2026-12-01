# Terra — Deep-time tectonics

## Intent and authority

Build a planetary simulation that can evolve autonomously over millions to billions of years. At high time speeds, watching the globe should feel like watching a plausible geological history unfold: continents migrate and rotate, oceans open and close, mountain belts grow and decay, continental masses assemble and break apart, and the environment responds to the changing geography.

This document is a research handoff, **not an implementation specification**. The research suggests promising models and identifies architectural constraints, but the implementation agent is expected to inspect the current repository, challenge the proposals, choose a simpler or better formulation wherever appropriate, and implement accordingly. Do not preserve a proposed abstraction, formula, parameter, file structure or sequence of work merely because it appears here. Optimize the actual behavior of Terra rather than compliance with this document.

Priorities:

- Believable, beautiful, coherent planetary evolution, especially over hundreds of millions of years.
- Emergence from interacting processes rather than scripted continental configurations or recurring terrain generation.
- Long-term numerical stability, persistent geographical identity and meaningful geological history.
- Minimal, elegant implementation and low computational cost. Prefer a small approximation with excellent visible results to a scientifically elaborate subsystem with little additional value.
- Interactive geological playback (initial aspiration: 1–5 Myr/s, with faster speeds if practical), independent of the rendering loop's approximately 100 FPS aspiration.

Assume an established, Earth-like rocky planet with active tectonics. Simulating planetary accretion, magma-ocean evolution or the historical emergence of plate tectonics is outside the proposed scope. A billion-year run need not be a scientifically predictive reconstruction of Earth.

## 1. Repository findings

The preceding review inspected `jensbrunner/terra`, branch `main`, on 2026-11-30. The tree returned SHA `ee335a3a8c9a911dd7350f517f49eb7819eeee06`. Reinspect the current code; the repository is evolving rapidly. These are findings from that review, not assumptions about future revisions.

| Existing component | Relevant finding |
|---|---|
| `world/CubedSphereSurface.kt`, `SphericalSurface.kt` | Six connected spherical faces; spherical distances, cell areas, neighbor traversal, vector-to-cell lookup and arbitrary-axis rotation already exist. Use this geometry rather than the equirectangular display grid. |
| `world/PlanetScale.kt` | Earth radius (6,371 km); default face size 50, hence 15,000 physical cells. A separate legacy terrain coordinate scale also exists; do not confuse it with physical distance. |
| `world/TerrainGenerator.kt` | Generates coherent continent footprints, shelves, inherited relief and an initial erosion pass. Useful as a geological initial condition. |
| `world/World.kt`, `PhysicalGeography.kt`, `WorldSnapshot.kt` | Geography is immutable and created once. Land/ocean and elevation are derived from the initial heightmap. Snapshots can share immutable geography. |
| `climate/Atmosphere.kt`, `ClimateSimulation.kt` | Statistical climate with geography-dependent caches, annual normals and 60 weather intervals per year. Particularly suitable for equilibrium climate at geological time scales. |
| `hydrology/HydrologyTopology.kt`, `LandscapeWater.kt`, `SurfaceWater.kt` | Existing drainage graph, lake basins and water stores. Assume fixed geography; useful for large-scale erosion and sediment routing. |
| `simulation/WorldSimulation.kt`, JVM `SimulationWorker.kt` | One worker owns mutable simulation state; immutable presentation snapshots are published to the UI. Current quantum is capped at one year; snapshots are published around 5 Hz. |
| `simulation/WorldCheckpoint.kt`, JVM `WorldSaveFile.kt` | Seed/settings/time save format, reconstructed by replay. `Long` milliseconds overflow at ~292 Myr; replay is infeasible at deep time. |
| `render/LandscapePalette.kt` | Already detects replacement of the geography object and refreshes relief normals. Useful existing dynamic-terrain integration point. |
| `simulation/SimulationSpeed.kt`, `ui/AtlasScene.kt`, `SimulationDisplayText.kt` | Maximum speed 10 yr/s; calendar display and controls must support geological units. |

There was no live tectonic subsystem in the inspected revision. The hard part is not spherical geometry, but introducing evolving material and integrating mutable geography without creating unnecessary complexity or inconsistent caches.

## 2. Research and model selection

The following are starting points from the preceding research. Inspect the most relevant implementations/papers directly when resolving details; these are not dependencies that Terra needs to import.

- **[Procedural Tectonic Planets — Cortial, Peytavie, Galin & Guérin (2019)](https://doi.org/10.1111/cgf.13614)** ([PDF](https://perso.liris.cnrs.fr/eric.galin/Articles/2019-planets.pdf)). The closest academic reference: rotating spherical plate meshes carrying geological material, resolving convergence, divergence, subduction, rifting and erosion for interactive planetary terrain. Investigate its actual remeshing and collision algorithm before inventing one. Its approximations and degree of externally controlled motion should be critically assessed for autonomous billion-year evolution.
- **[Tectonics.js](https://github.com/davidson16807/tectonics.js)** ([demo](https://davidson16807.github.io/tectonics.js/)). Particularly interesting for autonomous movement and feedback from crust age, density, sinking lithosphere and plate segmentation. Investigate whether its motion model can be adapted without repeated destruction of stable plate identities.
- **[Edgy Erosion](https://github.com/dmrobe001/edgy-erosion)**. A relevant independent deep-time planetary/regional simulation. Look at its treatment of material persistence, plate movement, conservation, long-term continental coverage and geological history. Potentially useful for future regional terrain generation as well.
- **[PlaTec](https://github.com/Mindwerks/plate-tectonics)** and **[WorldEngine](https://github.com/Mindwerks/worldengine)**. Relatively simple raster-based tectonic terrain generation. Useful collision and subduction ideas, but distinguish producing an attractive terminal map from maintaining an evolving world indefinitely.
- **[Kartogen — tectonic simulation](https://mliu59.github.io/blog/kartogen/tectonic_sim_v0/)**. Useful discussion of material transfer, plate representation, fragmentation, overlap and numerical artifacts.
- **[Clustered Convection](https://nickmcd.me/2020/12/03/clustered-convection-for-simulating-plate-tectonics/)**. Alternative Lagrangian approach using moving clusters of material samples. Consider if a marker-based core can be simpler and more robust than moving meshes.
- **[Tectonic Explorer](https://github.com/concord-consortium/tectonic-explorer)**. Interactive educational model of plate interactions; useful as a reference for intelligible behavior and visualization.
- **[FastScape / Braun & Willett (2013)](https://doi.org/10.1016/j.geomorph.2012.10.008)** and **[goSPL](https://gospl.readthedocs.io/en/stable/tech_guide/)**. Efficient stream-power erosion and global landscape evolution; particularly relevant to Terra's existing drainage graph.
- **[Supercontinent cycle research](https://www.nature.com/articles/s43017-021-00160-0)**, **[1.8 Gyr plate reconstruction](https://doi.org/10.1016/j.gsf.2024.101922)**, **[plate-driving forces](https://pmc.ncbi.nlm.nih.gov/articles/PMC6821462/)**. References for desired large-scale behavior, timescales and plausible feedbacks rather than a mandate to reproduce Earth's specific history.
- **[GPlates](https://www.gplates.org/)** and **[ASPECT](https://aspect.geodynamics.org/)**. Scientific reconstruction and geodynamics references, respectively. GPlates demonstrates kinematics but does not itself supply an autonomous forward model; full mantle convection is likely a poor complexity/visible-benefit tradeoff for Terra.

The leading proposal is **kinematic spherical plates carrying persistent geological material, with phenomenological geodynamic feedback and erosion**. This is a hypothesis, not a final architecture decision. Full 3D mantle physics is probably unnecessary. Static Voronoi plates or procedural boundary uplift alone are unlikely to satisfy the long-term evolution goal.

## 3. Geological state and material transport

### Separate three concepts

- **Plate:** a coherent moving body, potentially containing continents, oceans and islands.
- **Crust:** persistent geological material, with composition, thickness, age and potentially sediment/weakness/history.
- **Land:** the emergent exposed portion of the surface above sea level, not a conserved material type.

A continent can be submerged; an oceanic volcano can rise above sea level. A plate boundary is not a coastline. Avoid designing around a binary land/ocean material mask derived from current elevation.

Start with the smallest useful state: plate identity, composition (continental and oceanic material quantities or an equivalent representation), crust thickness, formation age and persistent relief. Sediment, weakness and last orogeny age are useful extensions if they pay for themselves. Distinguish oceanic cooling age from the much older formation age of continental crust. Use primitive arrays or similarly compact storage where appropriate.

### Candidate representations

The previous review favored persistent plate-local crust projected onto the existing global sphere. This avoids repeatedly resampling the continental interior during rigid rotation. However, it introduces difficult footprint, contact and remeshing problems. The actual choice deserves the implementation agent's closest scrutiny.

| Candidate | Advantages | Risks |
|---|---|---|
| Plate-local spherical patches/meshes | Excellent rigid shape preservation; natural Euler rotations; direct material history | Conservative overlap/gap detection and editing moving boundaries are nontrivial |
| Lagrangian markers with area/volume weights | Persistent material, simple movement and transfers, potentially compact | Coverage, marker density, reconstructing coherent boundaries, conservative splitting/merging |
| Eulerian finite-volume crust transport on existing sphere | Shared grid, easy integration, conservative fluxes possible | Numerical diffusion and deformation of rigid continental interiors; categorical ownership and contact handling |

A useful hybrid may be persistent material geometry plus a rasterized global view for interaction, climate, hydrology and rendering. If using markers, give them material weights and reconstruct coverage coherently; merely splatting centers is not conservative surface remapping. If using an Eulerian model, test whether accumulated diffusion is acceptable over thousands of steps. Moving Voronoi seeds each tick is not material advection.

For a plate-local approach, conceptually rotate material footprints, detect meaningful overlaps and gaps, resolve boundary fluxes, modify only affected material, and derive a complete global geography. Numerical uncovered slivers must not automatically create ocean crust, nor should harmless sampling overlaps trigger subduction. Do not conflate categorical plate ownership with physical area coverage or conserved volume.

Whichever representation is chosen, settle how to transfer material, create new material, remove subducted material, and assign ownership of deformed crust before building elaborate geological rules. This is the highest-risk part of the design. A simple working movement/contact prototype is more valuable than a large architecture built on an unproven remapping algorithm.

## 4. Tectonic processes

### Spherical motion and boundaries

Rigid motion is naturally expressed by a plate angular velocity vector `omega` and spherical rotation. At surface position `r` (in meters), physical tangential velocity is `omega × r`. Store rotations with a robust representation, e.g. unit quaternions or rotation matrices; persistent local coordinates need not be rotated and resampled permanently every step.

Earth-like starting velocities of roughly 2–8 cm/yr correspond to 20–80 km/Myr. Initialize perhaps 8–16 unequal contiguous plates, with both oceanic and continental portions. Weighted Voronoi or biased region growth is reasonable for initialization, not necessarily subsequent evolution.

Classify contacts from the relative velocity projected along the local boundary normal: separating, converging or predominantly transform. Oblique boundaries have both components. Keep boundary geometry and subduction polarity coherent over connected segments; avoid independent per-cell decisions that produce alternating trenches and jagged mountain chains.

### Spreading, cooling and subduction

Divergence opens genuine gaps, normally filled by new oceanic material drawn from a conceptual mantle reservoir. Age oceanic lithosphere continuously and use cooling-dependent subsidence to produce ridges and abyssal plains. An illustrative elevation law in meters relative to a fixed datum is:

`zOcean = -2500 - 350 * sqrt(min(ageMyr, 100))`

This simple capped half-space approximation is not a calibrated thermal model; a smoother plate-cooling curve may be preferable. Age/buoyancy can influence subduction and motion. Oceanic crust itself does not thicken to continental dimensions simply by cooling: distinguish lithospheric thermal buoyancy from crust thickness.

At convergence, typically consume oceanic material beneath continental crust; for ocean-ocean convergence, use age, existing polarity and neighboring segment continuity. Create trenches, overriding-plate uplift and potentially volcanic arcs with physically reasonable offsets and widths. Recycle subducted material explicitly. Do not select a different subducting plate independently in every cell or instantly destroy an entire plate on contact.

### Continental collision and elevation

Continental collisions should shorten and thicken buoyant crust, redistribute material into a coherent deformation belt, slow further convergence and eventually permit suturing or changes in motion. Do not erase colliding continents or let them pass through each other. Do not allow endless accumulation of mountain mass at one boundary.

Use simplified isostasy as a basis for topography. As an illustrative dry-column approximation near typical continental thickness, `z = 300 + 0.16 * (thicknessMetres - 35000)`. For underwater columns, sediment, oceanic thermal buoyancy and mixed crust, use an appropriate consistent approximation. It is more important to obtain plausible shelves, lowlands, plateaus and mountains than to use this exact equation.

Avoid double-counting uplift by adding a permanent elevation increment on top of thickness-driven isostatic uplift. Broad deformation, finite collision resistance, gravitational spreading/relaxation and erosion provide negative feedback. Any numerical upper thickness safeguard should not silently delete material.

### Rifting, accretion and plate lifecycle

A long-running planet cannot have only fixed initial plates. It must support plates being consumed, continental fragments accreting, boundaries becoming inactive, and new plates forming through coherent rifts.

A possible pragmatic rifting algorithm:

1. Select a plausible extensional or weak region of a large plate/continental aggregate.
2. Define a coherent prospective fracture, e.g. a gently perturbed geodesic or path guided by geological weakness.
3. Develop extension and thinning; allow aborted rifts to leave basins or valleys.
4. Split into connected moving bodies and progressively open an ocean basin, retaining conjugate continental margins.

The exact split mechanics depend on the material representation. Do not simply convert a line of continental cells into oceanic cells and lose their mass. Preserve or redistribute stretched crust; give new plates compatible velocities that diverge along the rift.

Use connectedness, area and persistence when identifying fragments. Distinguish actual islands/microplates from raster speckles. Small fragments can be reassigned or accreted without destroying their material. Avoid imposing a fixed plate count by arbitrary global repartitioning.

### Autonomous driving forces

Begin with a minimal persistent motion model sufficient to exercise the geological interactions. Constant random Euler poles alone will probably not sustain a plausible planet indefinitely. A next step is a simple overdamped feedback model that adjusts plate angular velocities using some combination of:

- Slab pull based on persistent subduction and cold oceanic lithosphere.
- Ridge push away from elevated spreading regions.
- Continental collision resistance and boundary drag.
- A weak, slowly evolving coherent mantle forcing.

Aggregate boundary influences as torques or fit a target angular velocity to a tangential velocity field; include a meaningful dependence on plate area/geometry so tiny plates do not behave like large ones. Relax toward the target over a geological timescale, e.g. `alpha = 1 - exp(-dt/tau)` with an illustrative `tau` of 10–30 Myr. This is a phenomenological driving model, not a physical force calibration. Avoid Newtonian bouncing or independent random motion changes each tick.

A low-frequency mantle scalar/vector field on the same sphere could later supply coherent motion or rift susceptibility. It need not solve fluid mechanics. Investigate whether it is actually needed; slab pull, contact resistance and a small external driving field might suffice.

Long-lived large continental aggregates should become increasingly susceptible to rifting so that collisions do not lead to permanent stagnation. Use physical proxies and time-based stochastic hazards (`P = 1 - exp(-lambda*dt)`) where helpful. Do not script a supercontinent every fixed number of years. Inspect whether the resulting feedback actually alternates between assembly and breakup across seeds; neither outcome is guaranteed by the heuristic.

If independent plate motions introduce artificial common global rotation, consider removing the best-fit area-weighted common angular velocity. Be explicit about the reference frame, especially if mantle-fixed hotspots are added.

### Optional inexpensive geological detail

Hotspots are promising: persistent or slowly moving mantle sources produce volcanic material as plates pass overhead, leaving age-progressive islands and seamounts that erode/subside. Transform boundaries may generate weakness and modest deformation at bends. These are useful after the fundamental cycle works, not prerequisites for it.

## 5. Erosion, deposition and sea level

A tectonics-only map with infinitely persistent mountains will not look convincing. Terra already has the right ingredients for an efficient large-scale landscape evolution model.

Reuse the drainage topology and representative runoff to drive a simplified stream-power law `dz/dt = U - K Q^m S^n`. The existing generation-time incision pass is structurally similar to an implicit downstream-dependent update. For `n = 1`, fixed drainage and appropriate units, a FastScape-style downstream-to-upstream sweep can update elevation via `(zOld + dt*U + beta*zDownNew)/(1+beta)`, with `beta = dt*K*Q^m/distance`. Implicit stability is not a license to skip arbitrary geological intervals: routing and uplift still change.

Route eroded material downstream, depositing in low-gradient basins, lakes, coastal plains and shelves; use simple transport capacity or a coarse deposition proxy. Track sediment mass or equivalent solid volume, including continental-derived sediment. Make erosion/deposition consistent with the authoritative crust state and isostatic response. If erosion changes only the rendered heightmap, mountains may reappear when crust elevation is reconstructed. The actual elevation drop is not necessarily equal to the amount of bedrock removed when rebound occurs.

Climate-dependent annual runoff is preferable to replaying individual rainstorms. Humid mountains should erode faster than similar arid regions, while newly uplifted ranges compete with erosion and old belts gradually become worn highlands. Some lateral relief relaxation may help represent unresolved slopes. Avoid global smoothing of continental masks as an erosion surrogate.

Consider constant ocean-water volume rather than constant sea level. Solve `V = sum(A_i * max(0, seaLevel - z_i))` with a monotonic root search, accounting for ocean connectivity and isolated basins if feasible. This allows basin cooling, sedimentation and continental displacement to change sea level. The simple formula assumes all submerged basins connect to a common ocean; inland lakes need an explicit treatment or a clearly stated approximation. Start with fixed sea level if that considerably simplifies the tectonics prototype.

## 6. Long-term coherence and physical budgets

These are design properties, not requests for an extensive validation framework.

- Preserve continental material through motion, collision, rifting and erosion. A first model may hold continental-derived material approximately constant, including sediment and any explicitly tracked reservoirs. Later, limited genuine accretion/recycling can be introduced if useful. Exposed land area must be allowed to vary; it is not the conserved quantity.
- Maintain complete planetary surface coverage with coherent plate ownership. Oceanic material creation and consumption are physical fluxes, not a convenient way to fill numerical holes or remove unwanted material. Area, mass and volume are distinct budgets.
- Avoid unbounded crust thickening, fragmentation, unlimited relief, secular material loss, a planet made entirely of land/ocean because of numerical drift, and permanent tectonic stagnation.
- Keep fine geological noise tied to moving material rather than fixed latitude/longitude; weather and mantle fields can remain globe-fixed. Do not regenerate continents or mountain noise each geological step.
- Prefer broad coherent plate margins and mountain belts, while retaining legitimate islands, narrow rifts, ocean trenches and terrane complexity. Do not enforce smoothness by indiscriminately deleting small geological features.

Useful lightweight diagnostics: plate count, connected components, continental material budget, exposed land fraction, ocean-floor age distribution, spreading/subduction flux, maximum crust thickness, plate velocities and projection coverage error. Look at simple rotation, divergence, collision and rifting scenarios, then multi-Gyr histories. The primary qualitative test is whether the globe remains beautiful, legible and geologically interesting. Do not build an elaborate test or gating infrastructure unless it solves a concrete problem.

## 7. Integration and deep-time execution

### Geography as the authoritative shared surface

Retain the existing worker/snapshot design. Tectonics and erosion should author the geological surface; the other systems consume it. A straightforward proposal is replacing immutable `PhysicalGeography` in `World` when geology changes, with a `geographyRevision` separate from `biomeRevision` and world generation identity. Reuse existing rendering invalidation. Do not expose mutable backing arrays to published snapshots.

Initialize geology from `TerrainGenerator`'s coherent footprint/shelf information, not solely the above-sea-level mask. Map initial terrain into consistent material/thickness/relief fields, and initialize plausible oceanic ages. Optionally evolve the initialized planet for some geological time before presenting it; do not make a long pre-simulation mandatory if initialization can produce equivalent quality.

Rebuild geography-dependent climate, land masks, soil properties and drainage/lake topology when needed. Start with whole-cache rebuilding rather than elaborate incremental dependency graphs. At high speeds, approximate rapidly adjusting hydrology and vegetation using equilibrium or representative cycles. At low speeds preserve meaningful state where feasible. Submerged tiles must not retain terrestrial vegetation or active soil stores. World, weather and drainage snapshots must correspond to the same geographic revision, or explicitly represent a deliberate approximation rather than stale geometry.

A deep-time loop might be: determine plate motion → move and resolve material → derive elevation/sea level → calculate representative climate/runoff as needed → erode/deposit → publish consistent geography and environmental state. This is illustrative; avoid wasteful repeated recomputation and choose a coupling order appropriate to the chosen representation.

### Time and simulation fidelity

The current climate loop performs 60 steps per simulated year, which would require 60 billion weather intervals for 1 Gyr. Do not simply extend the speed slider and replay them. Use one authoritative world clock and process-specific time integration/approximations.

Replace `Long` elapsed milliseconds with something that can represent billions of years and still resolve ordinary calendar time, e.g. `Long years` plus `Long millisOfYear`, with correct carry/normalization. Avoid relying on absolute `Double` seconds for fine seasonal/calendar resolution at multi-Gyr ages. Use local time offsets or normalized season phase for weather.

At ordinary speeds, retain existing weather/water dynamics. At deep time, solve representative climate normals and runoff over the current geography, use equilibrium vegetation and advance geology directly. Recompute expensive environmental fields based on geography change and error/visible quality, not once per simulated year. Returning to slow speed should continue on the evolved planet without resetting the geology. Define the approximations at speed transitions; the world clock must never advance beyond the work actually committed.

Start with a geological integration step around 0.5 Myr, or an adaptive displacement constraint such as `dt <= 0.4 * minCellSpacing / maxPlateSpeed` (consider relative boundary speed and deformation stability as well). At default resolution mean equivalent cell width is ~184 km; 8 cm/yr is 40 km per 0.5 Myr. At face size 100 the width is ~92 km, and high resolution may require shorter steps. These are physical scale estimates, not benchmarks. UI speed should primarily change steps per wall second rather than inflate the integration step without bound.

1–5 Myr/s is a useful initial playback aspiration; 10–50+ Myr/s can be explored after profiling. At 5 Myr/s and 0.5 Myr steps, the default grid sees 150,000 cell-steps/s before projection, hydrology or other work. Keep the worker interruptible with bounded work batches and independent rendering; report achieved rate if limited. Publication frequency and simulation frequency are distinct. Avoid naive blending of successive global heightmaps, which dissolves rather than moves coastlines; higher snapshot rates or plate-aware interpolation may help if needed.

### Persistence

Save the actual geological state, time, material geometry/properties, plate identities/rotations/motion, ocean volume if used, and sufficient event/PRNG/integration state to continue. Preserve relevant environmental state if needed for ordinary speed continuation. Extend the existing versioned binary save format instead of introducing a database or mandatory replay log. Decide deliberately how to handle older saves. Loading a billion-year world should not replay its entire history.

## 8. Presentation and implementation direction

Make geology observable early using existing globe/inspector facilities: plate IDs with stable colors, active boundaries and motion, crust type/thickness, oceanic crust age, geological relief and possibly orogeny age. The normal globe should remain the primary beautiful view. Add kyr/Myr/Gyr time and speed labels. Detailed faults, individual earthquakes, rock chemistry, stratigraphy, replay timelines, adaptive meshes and GPU acceleration are not necessary for the first convincing planet.

Suggested progression (reorder, combine or replace as appropriate):

1. Resolve material representation and moving-plate interaction on the existing sphere. Establish dynamic geography and a visual plate/crust view. Prove rotation preserves coherent material before adding complex processes.
2. Implement spreading, cooling, subduction and continental collision with thickness-based geography. Iterate on visible plate contacts and mountain/ocean morphology.
3. Add plate lifecycle and the smallest effective autonomous motion/rifting feedback. Seek sustained tectonic activity, not just a good first 100 Myr.
4. Couple long-term erosion, sediment and climate/hydrology, introduce geological time execution and actual state persistence. Some of these integration changes can be made earlier as needed.
5. Refine long-run behavior and rendering through observation and profiling. Add sea-level variation, hotspots and geological history if they meaningfully improve the result.

The main open decisions are material representation/remeshing, coherent boundary evolution, continental collision resolution, autonomous driving/rift initiation and a minimal climate/erosion coupling. Concentrate design effort there. The parameter values and equations in this document are starting hypotheses; tune, simplify or replace them based on actual simulated behavior. Avoid creating a comprehensive geology framework before a small core can produce convincing evolution.

## Research limits

The prior review read the repository source and surveyed external papers/documentation; it did not run Terra or benchmark any proposed implementation. It did not execute or audit all referenced external simulators. The paper's text was accessible during the prior review, but its screenshot retrieval was unsuccessful. External references should therefore be treated as leads for algorithmic investigation, not verified implementation recipes. This plan deliberately leaves implementation choices to the coding agent.
