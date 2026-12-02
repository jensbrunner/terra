# Surface materials and lighting — natural aerial appearance

Read `00-RENDERING-OVERVIEW.md`. This note proposes an appearance model, not a new climate simulation or a mandatory PBR engine.

## Starting point

`LandscapePalette.landMaterial` already blends tree cover, grass, moisture, warmth, snow and grounded ice. It also bakes coarse relief/slope lighting into the land color. `GlobeFields` reconstructs these fields then stores the result in the physical atlas; `GlobeSurfaceView` further modulates the resulting color with atlas lighting, haze and grain. This is much better than discrete biome tiles. Preserve the continuous semantics, but decouple reflectance from illumination as actual terrain normals become available. Baked slope lighting multiplied by real lighting would otherwise produce misleading double hillshade.

## Proposed surface model

A small set of continuous material weights (not discrete terrain types), constrained by the simulated environment and refined by visual elevation, slope, relative relief, proximity to water and deterministic patterns. Prefer a compact shader over dozens of texture assets or material classes.

| Surface | Useful visual cues | Spatial controls |
|---|---|---|
| Forest | Darker canopy masses, soft irregular edges, fine canopy roughness | Tree fraction, moisture, elevation, steepness |
| Grass/shrub | Muted green/ochre variability, open patches | Grass fraction, warmth, season, soil moisture |
| Bare soil | Warm gray/brown to reddish and ochre, darker when wet | Moisture, optional substrate proxy |
| Exposed bedrock | Cool/warm rock, directional strata, rugged normal detail | Slope, relief, geology (only where supported) |
| Desert | Pale dunes, sand sheets, gravel, rocky badlands | Aridity, local relief, optional wind direction |
| Snow/ice | White accumulation, wind/terrain pattern, bluish glacial ice | Snow water, grounded ice, local altitude and slope |
| Wetland/floodplain | Dark wet ground, irregular vegetation and water | Drainage, local depressions, lake margin |

These are visual tendencies, not an exhaustive biome taxonomy. Geological rock type and ecosystem composition are not currently known at fine scale; do not pretend they are. Avoid farmland grids, roads or human settlements unless the world actually contains them.

Use smooth normalized coverage weights as coarse constraints. For example, a cell with 60% tree cover can plausibly have rocky high slopes and forested lower slopes. Perturb local suitability using a shared altitude/slope field and geographically anchored noise, then blend with the source cover. A simple bounded redistribution is likely enough; use approximate area-coverage preservation or bias correction when large changes are obvious. Avoid independent per-material random thresholds that make total coverage exceed one.

Seasonal snow and grounded ice are different layers. Local altitude cooling may shape a plausible snowline relative to the coarse mean, but do not apply a full lapse-rate correction twice if the supplied climate already accounts for elevation. Steep exposed rock may retain less seasonal snow; ice masks take precedence where glaciers are simulated. Change local coverage gradually with committed environment state. Forest canopies should remain geographically anchored while leaf/snow coloration changes.

## Scale-dependent shading

- From orbit: broad color relationships, smooth transitions, meaningful surface reflectance; restrained saturation; snow, deserts and oceans legible through atmosphere.
- Regional: vegetation patch structure, relief-driven rock exposure, coherent mountain illumination. Use shared height gradients, not grain that masquerades as relief.
- Aerial: finer canopy texture, rocks, snow patterns and sediment; no individual tree meshes required. Use band-limited noise, filtered textures or analytic patterns. Below pixel footprint, average rather than shimmer. Triplanar/world-space mapping may be useful for cliff detail; compare complexity to simple 3D noise.

Keep texture and detail frequencies in real metres. Do not introduce camera-anchored noise, repetitive checkerboards or mip transitions that change land cover. Fade high-frequency detail continuously with projected footprint using mipmaps, derivatives or a comparable mechanism. Use a shared geometry normal plus higher-frequency normal variation only for unresolved surface structure. Relief geometry and normal-only detail must not contradict one another.

## Lighting

Start with a small, coherent linear-light model: diffuse sun (`max(0,N·L)`), ambient sky illumination, optional slope-sensitive ambient occlusion, material-dependent specular response for water/ice and modest exposure/tone mapping. Derive normals from displaced geometry or metric height derivatives. Account for spherical radial orientation. Real sun direction from the existing simulation is useful, but maintain a readable fixed-light atlas mode for accelerated deep time; prevent flickering day/night when centuries pass per frame. Fixed-light mode should affect the whole scene consistently (land, water, sky and cloud shadows), not merely a baked slope multiplier.

True terrain shadows greatly help oblique views, but test whether a small shadow map around the camera, approximate horizon occlusion, or analytic coarse-height shadowing is adequate. Avoid building a general cascaded shadow pipeline until the basic render works. Shadow range and bias should be selected for metric scale; watch for peter-panning, acne and abrupt distance cutoffs.

Separate albedo/reflectance, geometry/normal, illumination and atmosphere conceptually; this does not require a full deferred renderer. Verify whether KorGE bitmap/texture paths are linear or sRGB and whether alpha is premultiplied. Do not use the alpha channel as arbitrary independent field data without verifying upload, blending and filtering behavior. If a single packed atlas becomes brittle, split static and dynamic field data, selecting formats based on the tested backend. Retain exact analytical palette views.

## Experiments

Compare fixed screenshots across seeds and climate zones to natural-color reference imagery: alpine forests/snow, dry basin, desert, grasslands, humid basin and ice sheet. Render without atmosphere first to assess material and light independently; then assess composed output. Compare subtle texture on/off at orbit, nadir and oblique views. Look for realistic patch sizes, gentle color relationships, absence of arbitrary lines or noise sparkle, coherent sunlight and visible relief. Do not overfit palette tuning to one particularly pretty seed.

Useful implementation reference: [GPU Gems 3, Generating Complex Procedural Terrains Using the GPU](https://developer.nvidia.com/gpugems/gpugems3/part-i-geometry/chapter-1-generating-complex-procedural-terrains-using-gpu) for procedural sampling and octave scale concepts. Its general volumetric terrain system is not a recommendation to adopt voxel terrain.
