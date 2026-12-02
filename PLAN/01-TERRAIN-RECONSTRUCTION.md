# Terrain reconstruction — plausible landscapes below simulation scale

Read `00-RENDERING-OVERVIEW.md`. This is a research proposal, not a mandated algorithm. The best solution may be considerably simpler.

## Problem

At the default icosphere frequency of 35, cells represent ~144 km square-equivalent footprints. The current 980-column physical atlas is still ~41 km per longitude sample at the equator. The existing `GlobeFields` interpolator and grain cannot specify individual valleys, mountain crests or small coastal features. A higher-resolution texture of the same fields would still look smooth and blurry.

We need realistic-looking **inferred** subcell structure whose broad form obeys the simulated world. Increasing simulation resolution by several orders of magnitude is unnecessary and counterproductive for billion-year evolution. Uniform isotropic fractal noise tends to make hills look like crumpled paper rather than landscapes organized by erosion and drainage.

## Research worth reading

- [Real-time Terrain Enhancement with Controlled Procedural Patterns (CGF, 2023/24)](https://doi.org/10.1111/cgf.14992) ([open repository](https://diglib.eg.org/items/43319e3d-ba25-4762-971b-ac838ec21fb8)). Particularly relevant: spatially varying ravine-like relief, directional control and cascaded patterns on a coarse input. Consider reproducing a minimal pattern rather than implementing the entire technique.
- [Terrain Amplification using Multi-Scale Erosion (2024)](https://h-schott.github.io/p/mserosion/). Strong alternative if a regional preprocessing pass is affordable: coarse input, hydrologically consistent detail and multiscale physics-inspired erosion. Consider its ideas for valleys and ridges rather than transplanting the whole pipeline.
- [Physically-based analytical erosion for fast terrain generation](https://doi.org/10.1111/cgf.15033). Analytical solutions of stream-power erosion provide a possible parameterized age/erosion control without simulating a long local history. Do not equate oceanic crust age directly with erosion duration.
- [Terrain Generation Using Procedural Models Based on Hydrology (2013)](https://doi.org/10.1145/2461912.2461996). River graphs, feature patches, and carving/blending produce structured landscapes. The main insight is to construct terrain and drainage together.
- [Terrain Modelling from Feature Primitives](https://doi.org/10.1111/cgf.12530). Hierarchical landform primitives are a useful alternative to increasingly complicated noise.

## Proposed model

Let `p` be a unit planet-space direction, `H0(p)` the reconstructed coarse signed elevation, and `H(p)` the visual height in metres.

```
H(p) = H0(p) + sum_i A_i(p) * D_i(p) + constrained valley/coast correction
```

`D_i` are deterministic spatial bands of relief, and `A_i` is a smooth amplitude field depending on environmental conditions. This is a conceptual decomposition, not a prescribed API. A feature model can replace the sum. Define the full field independent of camera; rendering may omit bands below its sampling resolution.

- Reconstruct the base from the existing continuous cell-center/shared-vertex interpolation or a better smooth kernel. Inspect interpolation artifacts; piecewise linear height can have derivative discontinuities and artificial ridges. Avoid smoothing that changes major geography or erases drainage anchors.
- Select meaningful wavelengths in metres: broad mountain forms ~20–100 km, subsidiary ridges and valleys ~2–20 km, fine gullies and local relief ~0.1–2 km. These are illustrative, overlap and depend on region. Texture-only details below useful geometric resolution need not alter height.
- Use directional, branching or erosion-shaped detail (warped ravine/ridge patterns, feature primitives, local drainage carving), mixed with modest band-limited noise for irregularity. Preserve low-frequency trend; remove DC bias and, if necessary, correct area-weighted regional means or preserve representative cell heights. Do not introduce large additional land masses or mountains in flat plains merely to make them interesting.
- Condition amplitudes, orientation and feature character on available topographic gradient, relief, tectonic context and water/climate. The existing `TectonicSnapshot` has plate ID, boundary, continental fraction and crust age; use additional stress/uplift history only if available or genuinely useful. Smooth directional fields; don't orient every ridge parallel to the nearest boundary or expose triangular cell patterns.
- Favor sharp, deeply dissected relief in actively uplifted ranges, smoother old uplands, broad lowland valleys, branching arid badlands and potentially U-shaped glaciated valleys where justified by ice history. These are tendencies rather than categorical terrain labels. A snow-covered mountain is not necessarily a glaciated one.
- Constrain valleys and shorelines jointly with `04-COASTS-RIVERS-AND-WATER.md`. In particular preserve known drainage outlets and lake levels. Attenuate unconstrained displacement near low-relief shores and water bodies until a better shoreline model exists.

## Candidate implementations

**A. Stateless procedural amplification** — evaluate coarse fields and terrain-conditioned erosion-style noise on demand, in CPU-generated patches or GPU shader. Minimal storage, excellent for fast-changing geography, immediate global coverage. Cannot guarantee drainage merely by orienting noise downhill. Start here if the visual result is good enough.

**B. Regional constrained heightfield refinement** — generate overlapping cached patches, anchor the coarse terrain and known hydrological connections, optionally apply a small number of erosion/drainage shaping passes. Better valley systems and physically plausible local slopes; more complex seam handling and invalidation. Avoid expensive iterative erosion at every snapshot.

**C. Hybrid** — analytic low- and medium-frequency landforms, inexpensive regional corrections for major valleys and coast, deterministic fine detail in shaders. Probably attractive long-term, but only introduce both systems if each adds clear value.

Use one agreed terrain definition for geometry, materials, water and picking. CPU/GPU equivalence matters if sampling is duplicated; an explicit patch height texture shared by geometry and shading can be simpler than duplicating complicated noise in Kotlin and shader DSL. A shader-only relief preview can be temporary without becoming the permanent terrain model.

## Space and time coherence

Use 3D planet-anchored noise or a common surface coordinate system so no equirectangular stretching occurs at the poles. Use absolute metric wavelength and stable seeds, never screen-space random noise. At local scale, handle precision with a common local origin (see 02). Filter unavailable detail rather than aliasing it; normals should reflect the same filtered geometry plus only higher-band shading detail. Transition weights must be continuous across LODs and patches.

Terra's land moves. World-fixed noise is stable during camera movement but eventually makes crust appear to slide underneath its own landscape. Initially use stable world-space detail with slowly varying environmental amplitude if necessary. Investigate advecting a continuous material coordinate with crust or retaining persistent plate-local phase only if the tectonic representation supports it. Plate IDs and boundaries alone are not stable material coordinates (splits, mergers and subduction). Do not hash changing plate ID/age into the seed per cell, which creates discontinuities and whole-range flicker. A simple approximation is preferable to pretending invented fine relief has a complete geological history.

Keep topography-driven geometry stable across weather snapshots. Terrain revision changes may require local rebuilding; while building use a coarse coherent fallback, not mismatched old geometry and new shorelines. In deep time, coalesce updates.

## Experiments and acceptance

- Compare ordinary fBm, directional erosion-like detail and (if affordable) local constrained reconstruction using fixed coarse inputs: mountain ridge, low plain, arid plateau, coastal range. Check both top-down hillshade and oblique silhouettes.
- At coarse LOD, compare simulated and visual land/ocean footprint, sampled elevation error and drainage outlets. Establish tolerances based on actual cell size; no false claim of local accuracy.
- At close LOD, evaluate natural landform shapes and plausible relative relief, not just sharpness. No triangular imprints, spikes, repeated stripe patterns, cliffs in flat plains or false high islands. Adjacent patches agree at shared boundaries; revisiting a seed reproduces terrain.
- Establish cost per patch and/or shader sample, visible working-set memory, refresh cost during tectonics. Test changes in geography and climate. Prefer the cheapest model that creates compelling aerial landscapes.
