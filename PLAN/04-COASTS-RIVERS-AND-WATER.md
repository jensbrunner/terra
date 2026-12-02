# Coasts, rivers and water — geography before effects

Read `00-RENDERING-OVERVIEW.md` and coordinate tightly with `01-TERRAIN-RECONSTRUCTION.md`. Water is a geometric constraint, not simply a layer painted on finished terrain. This is a visual reconstruction proposal; do not replace the coarse hydrology with a fine simulation merely for appearances.

## Existing foundation

`PhysicalGeography` exposes signed metres relative to sea level and ocean classification. `SurfaceWaterSnapshot` and hydrology topology contain coarse drainage, lake data and discharge. `GlobeFields.prepareRivers` prepares river segments and rasterized coverage; its physical atlas contains elevation, lake coverage and river information. The shader mixes depth-based ocean color and river/lake colors. These are sensible orbital approximations but are not sufficient for actual three-dimensional valley and lake views. Inspect current drainage accessors and definitions (e.g. whether the source defines wetness, water surface elevation, lake ID, outlet and receiver) before deciding what to export.

## Research

- [Terrain Generation Using Procedural Models Based on Hydrology (2013)](https://doi.org/10.1145/2461912.2461996): construct compatible terrain and drainage using a graph and terrain shaping operators.
- [Procedural Riverscapes (2019)](https://doi.org/10.1111/cgf.13814): hydrologically inspired paths, channel carving and compatible animated flow surfaces. Relevant architectural principle even if most close-range effects are unnecessary.
- [GPU Gems, Effective Water Simulation from Physical Models](https://developer.nvidia.com/gpugems/gpugems/part-i-natural-effects/chapter-1-effective-water-simulation-physical-models): inexpensive wave spectra, normals and view-dependent water shading. A small subset is sufficient at airplane altitude.

## Coastline and ocean geometry

Define sea surface as radius `R` (or the snapshot's relevant sea-level convention) and shoreline as the intersection with reconstructed signed terrain. Use the same terrain function as the land mesh for masks and depth. If coarse land/ocean classification depends on cell-center sign, preserve its broad land/ocean area rather than treating every coarse cell as a uniformly wet or dry triangle. Fine shorelines are inferred.

Initial safe approach: suppress uncontrolled terrain displacement near the zero contour; add modest coherent coastline variation only at scales with plausible topographic gradients. Then improve with smooth domain warping or constrained elevation perturbations. Steep rocky coasts can remain rugged; low sedimentary shores favor smoother contours, estuaries and broad shallow margins. Avoid ringing, disconnected puddles, noisy salt-and-pepper islands or a uniform dark outline. Preserve major islands, peninsulas, straits and drainage outlets. Do not add arbitrary archipelagos just to beautify a seed.

If seabed relief is only a coarse inferred field, keep water optics approximate. Detail must not create a different water budget or modify the authoritative sea level.

## River and lake reconstruction

Use existing drainage connectivity and discharge as anchors. For major channels, preserve source/receiver/outlet connectivity across patches, with stable shared crossing points, water surface heights and river identity. Avoid making rivers trace every coarse triangle center or exact straight segment. A river network is spatially continuous even when the terrain is divided into render chunks.

Possible implementation levels:

1. Reconstruct smooth stable main channels through the existing receiver graph, choosing valley-following paths where possible. Estimate widths monotonically with discharge (`w = k * Q^b` is a generic hydraulic geometry relationship; illustrative b around 0.5, calibrate k and caps visually, not a universal law). At orbit, use an antialiased or minimum-visibility diagnostic representation, not physically gigantic river geometry.
2. In a refined terrain patch, route the constrained channel through plausible low-cost/downhill corridors. Use smooth valley carving and channel banks around the same curve; constrain water surface profiles to be non-increasing downstream except explicitly modeled structures. Preserve cross-patch endpoints, confluences and lake outlets. If the path would climb a ridge, revise the path or the visual terrain, not merely its color.
3. Optional tributaries using local drainage accumulation on an expanded patch with prescribed inflows/outflows, or a small hierarchical feature model. In steep valleys, prefer straighter channels, in flat alluvial plains more meanders, and on appropriate sediment-rich slopes braided forms. This extra topology is invented; it must not contradict the simulated main drainage and need not be stored in saves.

Avoid meandering every river sinusoidally. Do not introduce a fine-grid hydraulic time solver by default. A stable river curve and terrain correction may be enough. Evaluate whether local routing is needed at the chosen minimum altitude before implementing it.

Lakes have a shared level for each connected body (relative to planetary radial elevation), not individual wavy levels per cell. Lake masks and surface geometry should be derived from terrain below that level within the connected basin, with coarse lake ID/extent as constraints. Match terrain reconstruction at outlet sills. Prevent accidental isolated fill far outside the known basin; simplify tiny or ambiguous features if necessary. Frozen lakes/sea ice are surface conditions; don't treat them as exposed rock.

## Water optics

Start with an opaque or simplified transmissive water surface with:

- Smooth depth-dependent color via an approximate absorption term, e.g. `T = exp(-absorptionRGB * opticalPathLength)` and a water-scattering color. Shallow shelves can show brighter seabed color; deep water should lose bottom visibility. Not every shallow coast should be tropical turquoise.
- Schlick Fresnel (`F = F0 + (1-F0)*(1-N·V)^5`, `F0 ≈ 0.02` for air-water), mix sky reflection with water body color, modest specular sunlight glint. Use coherent atmosphere/sky color, not an unrelated reflection texture.
- Wind-driven small normal waves, geographically anchored phase and frequency-filtered highlights. From kilometres up, statistical roughness is more useful than geometric individual waves. Use dynamic animation only at appropriate time speeds; deep time should not visibly strobe.
- Optional shoreline foam, sediment coloration at river mouths, glacial lake color, river flow cues. Only if they improve the actual aerial scale. Expensive screen-space reflections, detailed caustics and fluid simulation are low priority.

Water shading and fog must use the actual visible surface depth, not always the submerged terrain depth. Ocean can be rendered as an intersecting sphere or patch mesh at sea level; ensure depth ordering, no exposed cracks, and consistency with land. Shallow refraction is optional and should not show land through water or cause coastline misalignment.

## Acceptance

Coastlines align across all zoom levels; islands and straits remain recognizable; an inlet is water from orbit and from an oblique view. Inspect a steep river, flat meandering river, confluence, lake outlet, wetland and glacial coast. No uphill flow, disconnected segments or water floating across ridges. Compare source/coarse drainage topology and land/ocean area to the visual reconstruction, with reasonable subcell deviation. Ensure changing water/climate state does not rebuild static terrain unnecessarily. Maintain an inexpensive far view and preserve actual simulation discharge and lake values for inspection.
