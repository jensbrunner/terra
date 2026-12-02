# Terra — a living planet, from orbit to aerial view

## Intent

Research and proposals for a subsequent implementation agent. They are not a specification to execute blindly. Inspect the current repository and `AGENTS.md`; challenge these proposals, simplify aggressively, and choose a better solution wherever justified. Optimize for visual quality per unit of complexity, not the number of features implemented. Do not retain obsolete rendering machinery merely because it exists.

Terra should feel like a living, evolving planet rather than a map: beautiful from orbit, increasingly geographically detailed as the camera approaches, and convincing at roughly airplane altitude (5–15 km above local terrain). Prefer natural satellite and aerial photography to a strategy-game aesthetic. Ground-level objects, cities, buildings, and individual tree meshes are not goals. A coherent landscape seen from above is.

Visual references: SpaceEngine for planetary transitions; Google Earth and natural-color satellite/aerial imagery for scale, terrain, material variation and atmospheric depth. These are quality references, not requests to copy assets or architecture.

## Repository evidence (inspected 2026-12-02)

Repository: https://github.com/jensbrunner/terra. Paths below are relative to `src/commonMain/kotlin/terra/`.

- `world/IcosphereSurface.kt`: triangular spherical cells, frequency 35 by default (24,500 cells). Shared edge vertices and continuous interpolation through cell centers and vertices. `PlanetScale.RADIUS_METRES` is 6,371,000 m. Average cell area is ~20,820 km², equivalent to a square ~144 km across; not a local terrain grid.
- `render/GlobeFields.kt`: camera-independent equirectangular atlas, `columns = (frequency * 28).coerceIn(512,1536)`, `rows = columns/2+1`. Default 980×491 logical samples per band, ~41 km per longitude sample at the equator. The physical bitmap has three vertically packed bands: land color/river information; encoded elevation/lake coverage; weather/river/sea ice/grain. Shared-corner reconstruction, slope/relief shading and river preparation are already present. This is a useful low-frequency field source, not an aerial texture.
- `render/GlobeSurfaceView.kt`: KorGE `ShadedView` analytically intersects a smooth orthographic sphere in a fragment shader, samples atlas bands, applies water, simple lighting, limb haze and cloud coloration. Elevation changes appearance, not the sphere's geometry.
- `render/GlobeMapView.kt`, `GlobeProjection.kt`, `GlobeViewport.kt`: zoom scales the projected radius (0.45–8×), cursor anchoring, asynchronous field preparation, coherent snapshot publication. At default maximum zoom the view is still regional/continental; merely lifting the zoom cap will reveal interpolated coarse terrain.
- `render/LandscapePalette.kt`: continuous cover/moisture/snow/ice-based material blend with baked hillshade. `GlobeRaster.kt`: exact categorical/cell-grid rendering. `AtlasScene.kt`: controls and viewing mode, cloud and solar lighting toggles.
- `simulation/WorldSimulation.kt`: `WorldPresentationSnapshot` aggregates progress, world, weather, drainage and optional tectonics. `world/PhysicalGeography.kt`: signed heights in metres. `world/TectonicCrust.kt`, `hydrology/SurfaceWater.kt`, `climate/EnvironmentSnapshot.kt` expose relevant environmental fields. Inspect exact current accessors before using them.

## Central architectural idea

Distinguish **authoritative coarse simulation** from **plausible visual reconstruction**. Keep the climate, tectonics, hydrology and vegetation on the existing simulation mesh unless independent scientific reasons justify changing it. The renderer interprets those fields as constraints on one continuous, deterministic planet. A locally reconstructed valley is plausible detail, not a newly simulated geographic fact.

```text
Committed world/environment snapshot
             |
  Continuous low-frequency fields + drainage constraints
             |
  Deterministic multiscale terrain H(p)
             |---------------------------|
  LOD geometry / normals         Material and water fields
             |---------------------------|
              Surface lighting and atmosphere
                           |
                 Perspective camera / display
```

Avoid two independent terrain generators for orbit and local views. All scales should represent compatible approximations of the same underlying height and surface fields. There may be two render paths if justified (far analytic sphere and near mesh), but they must agree spatially and visually over the transition. Analytical map modes remain scientifically faithful to the underlying simulation rather than invented detail. If keeping exact-cell views separately simplifies the physical renderer, do so.

### Shared invariants

- Geographic positions and scales in real metres; deterministic seeded detail independent of camera, frame number and patch creation order. Use planet-space coordinates or a well-defined surface parameterization; handle poles and seams.
- Land/ocean, major drainage connectivity, lake levels, climate and geological structure are constrained by the source simulation. Make visual-only assumptions explicit; no feedback into simulation, no authoritative mass budget changes, no save-file inflation.
- Geometry, normal/lighting, materials, shoreline, water and picking query compatible height fields and the same revision. Don't paint rivers across ridges or allow visible snow and cliffs to disagree with the terrain.
- Use immutable published snapshots, cached terrain fields, bounded regional detail, and separate stable geography from dynamic weather. Camera movement must not trigger simulation work or regeneration of the entire planet. Avoid cache keys that change on every tick for stable data.
- At deep-time speeds, prioritize simulation throughput and readable evolution. Visual updates may coalesce to the newest committed revision; never make the simulation wait for fine rendering. No frame-by-frame random regeneration or interpolation across topology changes that produces impossible blended worlds.
- Existing analytical layers, cell selection and scale displays should continue to be useful. If detail is inferred, picking still maps back to the simulation cell; distinguish visual height from simulated height if exposed.

## Companion notes

| File | Focus | Primary dependency |
|---|---|---|
| `01-TERRAIN-RECONSTRUCTION.md` | Coarse-to-fine believable landforms | Continuous fields |
| `02-CAMERA-AND-GEOMETRY.md` | Perspective descent, terrain LOD and renderer feasibility | Shared height sampler |
| `03-MATERIALS-AND-LIGHTING.md` | Continuous materials, relief, natural color | Terrain and climate fields |
| `04-COASTS-RIVERS-AND-WATER.md` | Terrain/water agreement, drainage and optical rendering | Shared terrain and drainage |
| `05-ATMOSPHERE-AND-CLOUDS.md` | Aerial perspective, sky, cloud systems and shadows | Camera and surface depth |

These are workstreams, not mutually isolated features or required separate modules. In particular drainage constraints belong in terrain reconstruction, not a downstream cosmetic patch.

## Suggested approach (open to revision)

1. Record a baseline with fixed seeds and views (orbit, mountains, desert, coast, humid basin, polar area). Measure frame time, atlas preparation cost, upload frequency and deep-time throughput.
2. Prototype a shared continuous height sampler and a convincing erosion-like enhancement on a small area. Compare with ordinary fBm and with no detail. Try simple shader normals/continuous materials in the current globe renderer for immediate aesthetic improvement. Keep the experiment small and reversible.
3. In parallel or first, depending on feasibility, prototype a perspective camera and displaced terrain patch with depth testing in KorGE. Prove oblique, horizon-facing views and stable cursor picking before committing to a planet-wide geometry pipeline. A perspective camera is essential for the desired airplane view; the first two steps alone cannot deliver it.
4. Combine geometry and materials, then make coast and river reconstruction consistent. Add distance/altitude-aware atmosphere early enough to evaluate aesthetics. Expand coverage only after one compelling vertical slice, e.g. descending from orbit into a mountain-coast landscape.
5. Polish transitions and temporal behavior; add better clouds/water when justified. Remove superseded physical paths if the unified replacement is simpler. Avoid starting all subsystems simultaneously.

### Evaluation

Use paired screenshots and recorded camera paths at identical seeds, lighting and snapshots; compare against aerial references. Evaluate at least top-down orbit, nadir regional and oblique 10 km above terrain. Pause, rotate, zoom, revisit the same location and run geological evolution. Watch for geometry/texture pop, seams, flickering grain, stutter, incorrect picking, disconnected rivers, alien-looking geology and exaggerated mountains. Include poles, antimeridian and difficult water boundaries. Benchmark typical desktop resolutions on available hardware; 60 fps is a desirable target rather than a measured guarantee. Establish a memory and frame-time budget empirically.

No renderer was run or benchmarked during this research. KorGE 3D capabilities and shader/backend limitations need a real prototype. The exact algorithms, file split and order are proposals, not commitments.
