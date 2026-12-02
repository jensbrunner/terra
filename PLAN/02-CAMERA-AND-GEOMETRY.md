# Camera and planetary geometry — continuous descent

Read `00-RENDERING-OVERVIEW.md` and `01-TERRAIN-RECONSTRUCTION.md`. Research notes and architectural options; choose after a working prototype.

## Problem and visual target

The current `GlobeProjection` is orthographic and `GlobeMapView.zoomBy` increases the projected sphere radius, limited to 8×. `GlobeSurfaceView` shades an analytic sphere; mountains have no actual geometry, silhouettes or occlusion. More zoom, color detail and hillshade will help nadir views, but not create an airplane-like perspective.

The camera should move smoothly between full disk orbit, regional/nadir views and oblique views at ~5–15 km above terrain. Aerial altitude refers to distance above local ground, not sea level; a camera 5 km above sea level can be inside mountains. An initial lower limit of a few kilometres above terrain is enough. No ground-level game camera needed.

## Research

- [Losasso & Hoppe, Geometry Clipmaps (2004)](https://hhoppe.com/proj/geomclipmap/); [GPU implementation notes](https://developer.nvidia.com/gpugems/gpugems2/part-i-geometric-complexity/chapter-2-terrain-rendering-using-gpu-based-geometry). Nested regular grids centered on the viewer, predictable budgets, continuous transitions; planar method, not a ready-made spherical solution.
- [Terrain Rendering using Spherical Clipmaps (EuroVis 2006)](https://doi.org/10.2312/VisSym/EuroVis06/091-098). Spherical extension useful for comparing against patch trees.
- [Cesium tile selection algorithm](https://cesium.com/learn/cesium-native/ref-doc/selection-algorithm-details.html). Production example of screen-space geometric error, refinement and fallback. Terra generates its own geometry, so networking and 3D Tiles formats are irrelevant.

## Camera proposal

One geographic camera state: target direction, altitude/range, heading, tilt, optional roll; derive a perspective pose and view/projection transforms. Use doubles for planet-scale pose and a local floating origin or camera-relative GPU coordinates. At 6,371 km radius, 32-bit world-space precision is insufficient for arbitrary near-surface fine detail. Choose practical near/far depth handling (camera-dependent planes, reversed Z if supported, or partitions only if necessary). Surface point is `p * (R + H(p))`.

- Exponential zoom in altitude/range, smoothed in log space with predictable input response. Orbit around the cursor's terrain intersection when possible; preserve the anchor while zooming. Rotation should preserve local heading and avoid polar singularities. For a horizon/sky click with no surface hit, use the last valid target or center instead of jumping.
- Drag to orbit/pan, an explicit tilt gesture/modifier, convenient north-up/reset and center-on-selection. Keep top-down control available for analytical layers. Use quaternion/basis math rather than Euler-only pole hacks if that simplifies.
- Avoid flying into reconstructed mountains during zoom or deep-time uplift. Test camera clearance against a conservative local height bound and adapt gently; guard against large jumps when terrain changes.
- Retain selection and meaningful scale readout (screen-center ground footprint, not a constant scale across oblique views). A terrain hit should map to the containing simulation cell, using the actually displayed snapshot. Preserve analytical overlay semantics rather than approximating them with unrelated textures.

## Geometry options

**A. Adaptive spherical patch mesh (likely baseline)**. Six cube-sphere faces with quadtree patches, or a hierarchy over the twenty icosahedron faces. Fixed reusable patch grids/index buffers, radial displacement from common `H`, frustum/horizon culling using conservative height bounds, screen-space refinement, bounded cache. Cube faces are convenient for grids but not aligned with simulation cells; there is no need for alignment if field sampling is consistent. Icosahedral patches reuse the natural topology but triangulation, neighbor stitching and addressing may cost more. Choose based on simplicity.

For geometric error `e` in metres, distance `d` to a conservative patch bound and vertical FOV `f`, approximate projected error as:

```
errorPixels = e * viewportHeight / (2 * d * tan(f / 2))
```

Refine using a conservative bound on omitted terrain/displacement, not patch width alone. A 1–3 px tolerance is a useful experiment, not a fixed requirement. Add hysteresis and cap frame work; if children are unavailable, retain the parent until coherent coverage exists. Restrict neighbor LOD gaps or stitch edges, use skirts only if visually acceptable, and geomorph heights/edge samples to avoid cracks and popping. Use the same shared coordinates on face boundaries.

**B. Spherical or local geometry clipmaps**. Predictable triangle counts and sliding rings around the viewer. Can be attractive for a single close-up camera, but local tangent charts must preserve planet curvature, rotate/recenter seamlessly, and not resample incompatible geometry at ring joins. If using a planar local projection, use an explicit curvature mapping and transition to the far planet; don't create a flat disk floating above the globe.

**C. Ray-cast/ray-marched heightfield**. A natural extension of the current fullscreen shader. Could offer excellent shader-only prototyping without setting up a full mesh renderer. Horizon rays through rough terrain are expensive; conservative intersection, acceleration, depth composition, terrain picking and consistent shadows are nontrivial. Heightfields are not signed distance fields: naive sphere tracing can miss terrain. Benchmark before selecting as the production solution.

Far view can retain a perspective analytic sphere with terrain-derived shading if its geometry error is imperceptible. Prefer one unified displaced-mesh renderer if inexpensive and simpler; otherwise overlap/cross-transition far and near using identical coarse fields, lighting, camera and waterline. Avoid double-blended horizons or a visible planet curvature jump.

## KorGE feasibility spike

Do not assume KorGE's present `ShadedView` path supports all desired 3D operations. First prove a small perspective displaced mesh with arbitrary orientation, depth buffering and correct depth/coordinate handling, and verify it can coexist with the existing UI. Inspect the exact pinned KorGE version (`build.gradle.kts`, Gradle catalog) and available rendering APIs. Test vertex-stage field sampling or CPU-generated vertex buffers; actual GPU texture limits, float formats and mipmapping; shader uniform and sampler constraints; transparent passes and render-to-texture/depth access. Determine which complexity belongs in the KorGE backend versus a custom minimal renderer. Engine migration is a last resort, not ruled out if empirical constraints are decisive.

Preserve the existing asynchronous publication pattern from `GlobeMapView`; replace it if a simpler coherent solution emerges. Geometry and atlas uploads should be bounded, with latest-revision requests prioritized. Don't rebuild mesh topology every camera frame. A weather update should not invalidate static geometry.

## Acceptance

One uninterrupted camera path from orbit to a mountain at ~10 km above ground and back; then tilt toward the horizon. Real ridgelines obscure terrain behind them, perspective and planet curvature are plausible, no visible patch seams, no drift of anchored features, no terrain collision. Verify poles, antimeridian, changing FOV, viewport resizing, surface picking and a fast-changing tectonic snapshot. Compare actual frame times and rebuild cost against the existing renderer. Decide whether the prototype's complexity is justified before implementing additional features.
