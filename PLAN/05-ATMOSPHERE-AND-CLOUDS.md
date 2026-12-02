# Atmosphere and clouds — depth, weather and the feeling of flight

Read `00-RENDERING-OVERVIEW.md` and `02-CAMERA-AND-GEOMETRY.md`. These proposals range from inexpensive approximations to advanced techniques. The correct amount of complexity should be decided with screenshots and performance measurements, not by implementing every effect.

## Motivation and current state

At airplane altitude much of the impression of scale comes from atmospheric perspective: distant mountains lose contrast, blue-gray haze accumulates along long sightlines, the horizon is bright and nearby landscape stays detailed. Space-to-airplane continuity requires both sky and aerial perspective. The current shader's limb glow and `pow(1-depth,3)` haze are attractive at orbit but don't integrate atmospheric density along a perspective view ray; cloud cover is a surface-color overlay. They cannot represent overlapping mountain ranges, a real sky horizon or clouds suspended above terrain.

`EnvironmentSnapshot` exposes relative humidity, cloud cover, temperature, pressure, precipitation, wind components/speed, sunlight, snow and sea/land ice among other fields. The current atmosphere is a low-resolution simulation; it does not provide a fully resolved 3D cloud density or detailed cloud heights. Build visual inference over it, not a second weather simulator.

## Research

- [Bruneton & Neyret, Precomputed Atmospheric Scattering (2008)](https://diglib.eg.org/items/0af15b7c-795a-4cca-97d3-4cc9b99126e4); [documented OpenGL implementation](https://ebruneton.github.io/precomputed_atmospheric_scattering/index.html). Physically based spherical atmosphere, sky and aerial perspective across arbitrary view/light directions; useful reference, not necessarily the simplest implementation.
- [Hillaire, A Scalable and Production Ready Sky and Atmosphere Rendering Technique (2020)](https://doi.org/10.1111/cgf.14050). Compact lookup tables, real-time multiple-scattering approximation, sky and aerial perspective. Investigate if a simple ray integration does not suffice.
- [Guerrilla, Nubis: Authoring Real-Time Volumetric Cloudscapes (2017)](https://www.guerrilla-games.com/read/nubis-authoring-real-time-volumetric-cloudscapes-with-the-decima-engine). Weather-controlled cloud coverage, noise-based density and cloud lighting. Key ideas transfer; its performance numbers and implementation complexity do not directly transfer to Terra/KorGE.

## 1. Aerial perspective first

Use actual camera position, view ray, planet radius, terrain/water hit distance and sun direction. In a spherical atmosphere with outer radius `R + topHeight`, integrate only the segment inside the atmosphere and before the visible opaque surface. If the ray misses the planet, integrate to the outer boundary for sky or limb. Respect terrain/planet occlusion of sunlight.

A minimal approximation uses exponential density profiles with altitude `h = |x| - R`:

```
rho_R(h) = exp(-max(h,0) / H_R)
rho_M(h) = exp(-max(h,0) / H_M)
T = exp(-integral extinction(x) ds)
L_view = T * L_surface + L_in_scatter
```

Earthlike illustrative scale heights: Rayleigh ~8 km, aerosols ~1–2 km; a ~80–100 km atmosphere top is a useful initial bound. Use plausible RGB wavelength dependence and Rayleigh/Mie phase functions (Mie strongly forward scattering), not constant blue fog at all altitudes. Choose a small stable sampling budget and an approximate sun transmittance or LUT. Integrating only camera extinction plus a fixed scatter color can be an acceptable first prototype if the limitations at sunrise/night are explicit.

A fog approximation based on distance and altitude is sufficient for the first perspective slice. Upgrade if it fails the orbital limb, sunset or horizon. Do not introduce a huge precomputed multiple scattering system without evidence. If using LUTs, prefer low-resolution parameterized lookup tables and account for the graphics backend's available texture formats. Compute atmosphere in linear radiance and tone-map the final composite once. Avoid atmospheric color applied twice (current globe haze plus new sky haze).

In real solar mode, use the actual simulation sun direction. In geological fast-forward, use a stable illustrative illumination mode; the sky, atmosphere, land, water and clouds should share the chosen light direction. Keep atmosphere behavior consistent across orbit/near render paths.

## 2. Clouds as a separate altitude layer

First implement a thin spherical shell (or a small number of shells) sampled in planet-space at plausible altitudes, with proper view parallax, sunlit color, opacity, limb behavior and planet/terrain depth occlusion. For the chosen aerial view, the camera can be inside or above the cloud layer. Do not composite it as if it were painted on the ground. If a ray crosses multiple layers or shells, composite in geometric order.

Use interpolated simulated cloud cover as a control field, not the final opacity texture. Combine it with stable procedural large shapes and fine erosion/noise, preferably threshold/coverage remapping that preserves broad cloudy and clear regions. Humidity, wind, precipitation and temperature can condition visual cloud type/density, within the limits of what the model knows. Avoid manufacturing large weather systems in simulation-clear regions. Show coherent cyclone/front patterns if they are actually supported by simulated fields rather than inventing them from scratch.

Shadow approximation: project cloud opacity along the sun direction to the terrain/water; attenuate direct illumination, leave ambient sky light. At low sun angles guard against unrealistic long or unstable shadows. The ground shadow and visible cloud must share the same density field and revision. This alone can add convincing depth.

## 3. Volumetric clouds only if worthwhile

If shell clouds look flat when viewed obliquely, investigate a low-cost raymarch through one altitude interval, with a base density from coverage, vertical profile, low-frequency coherent noise and finer erosion-like noise (Nubis uses Perlin-Worley-style shaping). Start with one generic cloud family or a smooth continuum from thin stratiform to thicker convective shapes. Exact cloud base/top/3D structure are inferred, not simulated facts. Cloud altitude should be in physically meaningful units; avoid placing low clouds inside mountains or floating clouds at implausible heights.

Integrate extinction/scattered sunlight with bounded steps, early termination and empty-space skipping. Clip raymarch distance to opaque terrain/water. Consider half-resolution rendering and depth-aware upsampling only if needed; temporal reprojection can reduce cost but is complicated by rapid camera motion and deep-time jumps. Test the cheaper shell-based version first. Avoid full 3D voxel storage or general-purpose fluid simulation.

Atmosphere and cloud transmittance must compose consistently: where practical account for atmosphere along camera-to-cloud and cloud-to-surface segments. In a simpler first pass, use altitude/distance-dependent cloud haze and ensure clouds don't appear pasted over foreground peaks. Correct silhouettes and distance layering are more important than perfect scattering.

## Temporal behavior and performance

Use stable geographically anchored density patterns, with optional wind advection at real/slow time rates. Avoid evaluating huge absolute simulated seconds in float phase functions; reduce phase or use a bounded accumulated offset. Never seed cloud shapes by frame or weather snapshot number. At fast-forward, use smoothed changes in simulated coverage when meaningful, or disable fast advection and present coherent climate/coverage snapshots. Do not interpolate physically unrelated deep-time weather systems across large jumps merely to create smooth animation. Weather changes must not invalidate terrain geometry. Keep a cloud toggle for visual exploration and measurement.

Static atmosphere parameters can share LUTs; dynamic weather/cloud maps should update only at relevant snapshot changes. No requirement to march every pixel through thick clouds from orbit if a cheaper distant representation produces the same silhouette and coverage. Evaluate compositing depth availability in the KorGE feasibility spike.

## Acceptance

Compare orbit, 100 km, 10 km above terrain and horizon-facing views. A distant mountain ridge should progressively fade while nearby terrain remains contrasted. No abrupt atmosphere boundary, discontinuous horizon color or repeated scattering. A cloud should move relative to the ground under camera parallax; it should be visible above terrain, obscure terrain behind it where appropriate, and cast a corresponding shadow. Check clear, broken-cloud, overcast, polar and low-sun scenarios. Compare atmosphere/cloud passes independently, measure GPU cost at actual viewport resolution and retain the simplest result that creates the desired sense of depth.
