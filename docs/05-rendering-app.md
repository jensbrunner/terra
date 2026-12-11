# 05 — Desktop application (`terra-app`)

`terra-app` is a Bevy 0.20 desktop client. It does not contain the physics; it
owns a simulation worker, a terrain worker, a camera, rendering, UI and
instrumentation. This chapter covers behaviour and the practical contracts you
need when changing visuals or controls.

## 1. Startup and command line

`main()` in `crates/terra-app/src/main.rs` reads argv once through
`invocation::Args` (`crates/terra-app/src/invocation.rs`), builds the window,
starts the simulation worker, then installs plugins and systems. Workers, render
modules and the lab/replay drivers receive typed options or a borrowed `Args`;
none of them reads the process environment again.

### Core flags

| Flag | Effect |
| --- | --- |
| `--seed N`, `--frequency N`, `--age YEARS` | Initial world |
| `--start-at NAME` | Named fixture pose/seed/age |
| `--check-gpu` | Adapter limits, R32Float round-trip, render diagnostics |
| `--capture DIR` | Automated orbit → flight → ground screenshot storyboard |
| `--site glacier\|alpine` | Capture site override |
| `--audit` | Flight ray reprojection audit during capture |
| `--lab DIR` | Reproducible visual lab output |
| `--fixture NAME` | Lab fixture |
| `--viewport WIDTHxHEIGHT` | Fixed capture viewport |
| `--diagnostic-fullscreen`, `--diagnostic-maximized` | Native-size diagnostic window |
| `--flight-replay DIR` | 440 km controlled flight and coverage trace |
| `--benchmark-window flight\|orbit` | Max-throughput window benchmark |
| `--stress-publication` | Speed/world/publication stress test |

### Render and quality flags

All are parsed in `RenderOptions::parse` (`main.rs`) from the single `Args`
value read at startup:

`--unlit`, `--nearest`, `--no-atmosphere`, `--no-sun`, `--no-ambient`,
`--no-shadows`, `--local-shadows`, `--no-foliage-transmission`,
`--no-specular`, `--no-detail`, `--no-material-normals`, `--no-water`,
`--no-vegetation`, `--orbital-roots`, `--orbital-weights`,
`--orbital-directions`, `--orbital-swatches`, `--physical-light`,
`--solar-time`, `--game-light`, `--clouds`, `--no-clouds`, `--only-terrain`, `--only-water`,
`--only-cover`, `--only-sky`.

The default window is windowed and sized to 95% of the primary monitor in each
dimension, then centred; it is not fullscreen and leaves a visible border. This
rule applies to every launch, including capture, lab, replay and benchmark runs,
so those drivers also open large and force a scale factor of 1.0 so their pixels
follow the window. An explicit `--viewport WIDTHxHEIGHT` keeps that exact size,
and diagnostic runs with `--diagnostic-maximized` or `--diagnostic-fullscreen`
keep their native-size mode. Capture and lab screenshots therefore follow the
current window rather than a fixed 1080×760 frame.

### Plugins and scene

- `DefaultPlugins` with a custom `WindowPlugin`, `PresentMode::AutoVsync`;
- `EguiPlugin`;
- `GroundMaterialPlugin` for the terrain shader;
- `TerrainPlugin` for streaming;
- `PhotoPlugin` for PNG capture;
- `FrameTimeDiagnosticsPlugin`;
- optionally `RenderDiagnosticsPlugin` under `--check-gpu`.

Startup spawns:

- the player camera: HDR, AgX tonemapping (or none with `--unlit`), EV100 14.55,
  `Msaa::Sample4` (4× MSAA), atmosphere settings with a 140 km aerial LUT;
- an optional planetary `Atmosphere` shell;
- a warm directional sun (88,000 lx, Earth sun disk);
- a survey-marker glTF and a simple procedural shelter;
- global ambient light, whose brightness is driven later by `sky_fill`.

## 2. Simulation worker

`crates/terra-app/src/worker.rs` runs `Simulation` on a dedicated
`"Terra simulation"` thread. The UI never owns the mutable model.

```rust
enum Command {
    Pace(Speed), AdvanceSeason, Generate(WorldSettings),
    Save(PathBuf), Load(PathBuf), Marker(Uuid, u64, bool),
}
```

`Speed` controls both pacing and climate fidelity:

| Speed | Advance | Fidelity |
| --- | --- | --- |
| `Paused` | none | current |
| `Real time` | wall-clock 1 s/s | Weather |
| `1 year/s` | wall-clock | Weather |
| `1,000 years/s` | wall-clock | Representative |
| `Max` | one geological step per loop iteration | Representative |

Important details:

- A bounded `sync_channel(16)` carries commands. `try_send` means a full queue
  surfaces a status message instead of blocking the UI.
- Starting at a nonzero `--age` fast-forwards at Representative fidelity before
  the interactive loop.
- `Max` ignores wall-clock pacing and advances step by step; it publishes a
  snapshot at most every 150 ms.
- `Generate` and `Load` increment a presentation `generation`, pause, and reset
  timing. A load preserves `world_id` but is still a new generation.
- A snapshot is published on command or when the simulated time has changed and
  at least 150 ms has passed since the previous publication.
- `Latest` carries the snapshot, `Revisions`, speed, achieved years/second,
  publication instant, generation and status text.

The main-world `receive_snapshot` copies `Latest` into the `Atlas` resource and
clears the selected point when the world ID changes.

## 3. Camera and navigation

`crates/terra-app/src/camera.rs` implements a spherical rig with three modes.

| Mode | Start altitude | Start angle from nadir | Notes |
| --- | ---: | ---: | --- |
| Orbit | 12,000 km | 0 | Left-drag pans; scroll zooms |
| Aircraft | 10 km | ~67° | Mouse looks; `Esc` → Orbit |
| Ground | 1.68 m eye height | ~85° | Walk with `WASD` |

- FOV is 54°; near plane is 0.03 m on the ground and scales with altitude in the
  air; far plane is 80,000 km.
- Orbit drag preserves screen-up through the poles by rotating with the
  direction change.
- Aircraft mouse look has 0.004 rad/pixel sensitivity and clamps tilt to
  `[0, 1.70]`; right-drag looks in Orbit/Ground.
- `WASD` speed is 3.5 m/s on the ground and `max(altitude × 0.8, 60)` m/s in the
  air.
- Ground movement is rejected when the destination is water, inside the
  shelter, blocked by a visible trunk, or has a ground normal less than 0.5 with
  the movement direction.
- The camera eye is kept above the local drawn surface by at least 12 m in the
  air, blending from survey altitude to refined terrain at low clearance.
- A moving `Origin` keeps render coordinates near zero. The rebase interval is
  4,096 m in the air and 128 m on the ground. The marker, shelter, clouds,
  terrain and vegetation all consume the same `Origin`.

`CameraRig::terrain_view()` creates the LOD request:

| Setting | Orbit | Aircraft | Ground |
| --- | ---: | ---: | ---: |
| Target screen error | 4.0 px | 4.0 px | 1.8 px |
| Max level (normal) | adaptive `[8, 15]` (11 floor in the mid-orbit band) | adaptive `[8, 15]` | 17 focus |
| Patch budget | 2,000 below 500 km; 10,000 from 500 km to 5,000 km; 4,000 whenever viewport height ≥ 2,000 px | 3,000 | 360 |
| Vertex spacing target | 5.5 px | 9 px | off |

`maximum_level` comes from `detail_level(altitude, viewport_y)`: it solves for a
level whose `2R / (2^level · SEGMENTS)` vertex spacing is at most about 2.5
pixels at nadir and clamps the helper to `[4, 15]`. Air modes then raise the
result to at least 8, and to 11 between 500 km and 5,000 km, so the P2 shoreline
term can reach its stop. The helper alone gives 5 at 12,000 km, 11 at 290 km and
15 at 10 km. Below 500 m the focus level rises toward 17 and `refine_at` pins the
patch under the camera to it. Below 2,000 km the air modes also set
`target_vertex_pixels`, so the cut splits on projected vertex spacing even where
radial relief is already under target; the values above are the measured fit
inside the Orbit and Flight budgets. The 500 km–5,000 km band raises the budget
to 10,000 because a level-11 coastline (the 1,880 km silhouette) needs ~9,100
patches with `budget_limited == 0`. The 12,000 km survey leaves the spacing term
off; its coast patches refine on the horizontal shore error instead, and the rest
of the cut still stops near level 1 on radial error. A high-DPI viewport raises
the orbit budget to 4,000 before the altitude bands are considered.

## 4. Terrain streaming

`crates/terra-app/src/terrain_render.rs` owns the display cut, tile cache and
uploads.

### Workers and cadence

- A dedicated `"Terra landscape"` thread receives jobs through a mutex/condvar
  pair. Jobs are cancellable; results publish only if the whole request
  completes and was not cancelled.
- LOD selection runs at most every ~90 ms.
- Field-only refreshes run every 500 ms, or 1,250 ms while a refined atlas
  exists and the simulation is not paused.
- Stale batches are cancelled after 120 s. The settled 10 km flight cut takes
  ~17 s, the 290 km cut ~33–40 s, and the level-11 1,880 km cut ~113 s to build;
  the older 5 s and 80 s deadlines cancelled the coast batch before it could
  publish.
- Uploads stage at most 4 MiB or 32 tiles per frame. Entities stay hidden until
  the render asset is actually resident.

### Cache and reuse

- `BuildCache` keeps up to 128 MiB of prepared geometry and 8,192 deviation
  entries, evicting by least-recent use. Air cuts hold ~2,800 patches (~67 MiB)
  after P0, so the old 64 MiB cap evicted tiles the same cut still needed.
- `Selection` compares `SolidKey`, `WaterKey` and `AppearanceKey`. A compatible
  tile reuses its solid geometry; water-only updates rebuild water; appearance
  updates recolor vertices and rebake the atlas without touching solid meshes.
- `Max` drains to six level-zero roots, no refinement, and a coarse atlas. The
  previous cut remains visible while a replacement is prepared.
- If a batch fails or is cancelled, the existing compatible cut stays.

### Publication

A committed cut stores:

- resident `Patch` → `Tile` entries;
- lookup by `TileKey`;
- deepest level, mesh-set hash, revision and world;
- overlay, cut/cache statistics, and the wall-clock CPU time of the batch;
- the source `Landscape`.

`TerrainView` is the read-only façade used by the camera, vegetation, UI,
capture and replay. It exposes `tiles`, `world`, `snapshot`, `landscape`,
`patch_at`, `plant_surface`, `ground_at`, `canonical_ground_at`,
`placement_ground_at`, `drawn_water_at`, `canonical_water_at`, `hit`,
`revisions`, `overlay`, `orbital_size`, `published_at`, `publication`, `busy`
and `diagnostic`.

`move_origin` retranslates every `PlanetPosition` entity whenever `Origin`
changes (camera entities are excluded and own their transforms), so no mesh is
rebuilt for a camera move.

## 5. Materials and shaders

### Terrain material

`GroundSurface` is an `ExtendedMaterial<StandardMaterial, GroundSurface>`
(`material.rs`). It adds:

- a uniforms block with the moving render origin modulo 65,536 m,
  planet origin, inspection light, feature flags, and atlas metadata;
- a 12-layer `texture_2d_array` containing the orbital atlas.

Solid vertices carry linear reflectance and squared roughness in the colour
attribute. The two UV pairs carry rock/vegetation fractions, soil fraction and
the vertex sampling spacing. The separate cover diagnostic draws the ecology's
snow and grounded-ice fractions. The shared sampling tier at stitched vertices
gives both sides the same colour, coverage and spacing.

The terrain shader compares local vertex spacing with atlas texel size and the
pixel footprint. It blends toward vertex reflectance in close views where the
mesh can show more detail and fades to atlas colour in wide views. Metre-scale
material bands use the ecological fractions even when several pixels share
almost the same material. The bands depict fractured rock, forest clumps, turf,
gravel and ice. They filter using the world-space pixel footprint, and normal
perturbation fades at grazing angles. Refined cuts also add relief shading
at orbital and intermediate scales. Max root cuts skip the procedural bands.

Water uses depth-dependent colour, inland-water roughness and the sea-ice mask.
The refined material adds filtered swell and ripple normals, plus a grazing sky
reflection when specular lighting is enabled. Wide orbit blends to analytical
inspection lighting. Local views use Bevy's standard PBR lighting.

The atlas corrects each mip's edge-texel centres before blending adjacent mips.
It uses `min(sqrt(fx · fy), 2 · min(fx, fy))` for the angular footprint. Live and
photo cameras both use HDR, AgX and 4× MSAA.

### Orbital atlas

`orbital.rs` bakes a six-face cube texture array:

- `COARSE = 64`, `REFINED = 512`, and a `LARGE = 1024` atlas while the camera is
  between 500 km and 5,000 km altitude, where the water shoreline is the largest
  screen-space feature;
- 12 array layers: six land (linear RGB + squared roughness) and six water
  (linear RGB + sea-ice fraction);
- sRGB encoding for colour and linear alpha/coverage;
- full mip chain built with solid-angle-aware box filtering and explicit shared
  face boundaries;
- `Rgba8UnormSrgb`, 2-D array, mip-major, linear sampler.

A refined atlas is 16 MiB including mips; a coarse atlas is 256 KiB. Atlas bakes
are cancelled when a new cut supersedes them. The 1024 face costs 64 MiB, ~2.76 s
bake and ~0.95 s upload, so it is used only in the 500 km–5,000 km band where the
water shoreline is the largest screen-space feature. At 12,000 km it changed the
frame by a mean of 0.2 levels, so the global 512 atlas remains the default there
(see `PLAN-RESULTS.md` P3).

The P3 regional clipmap is a second, 2-D land texture (`REGION = 128`, 87 KiB
with mips) over a face-aligned square window of `clamp(altitude × 8, 100 km,
4,000 km)`. The window is 2,320 km at 290 km and 100 km at 10 km; with 128
texels that is about 18 km and 0.8 km per texel. At 12,000 km the window caps at
4,000 km and gives about 31 km per texel, coarser than the 512 atlas at 19.6 km,
so the clipmap adds no sharpness there and can be softer than the atlas; it
matters only below roughly 300 km, where its texel is smaller than the atlas
texel. The shader uses binding 103
(reusing the atlas sampler) only inside the window and on the chosen face;
elsewhere, on water, and when no clipmap was committed it falls back to the
global atlas. The clipmap metadata is published only with the `REFINED` atlas;
`LARGE`, `COARSE` and Max therefore use the global atlas even if a region was
baked. 512/1024 regional textures sampled white on the test Metal backend, so
128 is the verified size.

### Sky and atmosphere shaders

- `sky_composite.wesl` is adapted from Bevy 0.20.1 (MIT; license file alongside)
  and replaces only Bevy’s fullscreen sky fragment. It reuses Bevy’s atmosphere
  LUTs and bindings. It blends into ray integration near the top of the
  atmosphere and around the inner-shell tangent, where the LUT's two
  transmittance branches can leave a colour stripe on terrain.
- `clouds.wesl` renders the optional weather layer.
- `height_check.wgsl` is used only by `--check-gpu` to verify an R32Float
  compute/load round trip.

No external textures or meshes are vendored. The survey marker is a generated
glTF embedded in the binary; vegetation and the shelter are procedural.

## 6. Lighting and atmosphere

`lighting.rs` builds an Earth-like scattering medium:

- exponential falloff terms at 8 km and 1.2 km;
- a broad ozone layer centered 25 km above the sea datum;
- shell from 9 km below to 92 km above the sea surface;
- ground albedo (0.20, 0.24, 0.16);
- reduced scattering and aerosol extinction for clearer foreground terrain.

Sun modes:

- **Game** — afternoon survey daylight at the approach site, blended to a
  view-relative inspection light as orbit widens above 40–200 km.
- **Physical / Calendar** — declination and subsolar longitude from the
  simulation’s `millis_of_year`; year-zero midnight shows the night side.
- **Fixture** — a fixed lab sun.

`update()` also:

- tracks the sea datum by moving the atmosphere shell;
- switches to a lookup texture at `Max`, raymarched otherwise;
- scales the aerial LUT distance with altitude;
- computes ambient `sky_fill` from sun incidence, with a twilight shoulder and
  altitude fade;
- enables 42 km aircraft shadow cascades in Flight mode below 60 km when shadows
  and long shadows are on and not at Max; the band is asymmetric (enters at
  1.8 km, leaves at 1.2 km) so it does not flicker at the boundary;
- anchors shadow cascades to planet texels, preventing shadow swimming under
  origin rebasing.

The directional light casts shadows; terrain is a shadow caster in Natural view,
water and diagnostic terrain are not, and only the nearest high-detail trees cast
plant shadows.

## 7. Clouds

`clouds.rs` adds one thin, geographically anchored shell at 4,200 m:

- visible only above 5,300 m, in Natural view, with atmosphere and sun enabled,
  and never at Max;
- enabled in normal launches, with `--no-clouds` to disable it. Automated
  captures and benchmarks use `--clouds` to opt in;
- six cube faces, 64 intervals, 65 × 65 vertices, 49,152 triangles;
- per-vertex cloud fraction/humidity/precipitation, east/north wind and radial
  normal;
- weather payload refreshed at most every 4 s (about 1.8 MB of mesh payload per
  rebuild, excluding CPU allocation overhead);
- fragment shader builds animated noise, applies sun incidence, relief, haze and
  atmospheric transmittance, and writes HDR radiance.

The cloud layer is an illustrative weather visualization, not a participating
medium or a precipitation simulation.

## 8. Vegetation

`vegetation.rs` generates deterministic plant records from canonical ecology.

### Identity and generation

- Blocks are cube level 16, 16 × 16 slots, at most 256 resident blocks.
- `PlantId { world, version, block, slot }` is stable for a given world and
  generator version.
- A `PlantKey` hashes `SolidKey` plus every cell’s tree/grass fraction. Snow,
  lake depth and palette changes reuse existing placements; a change to bed,
  grounded ice, regional runoff or rooted cover regenerates. Temperature enters
  only through the solid revision’s binned runoff.
- For each slot, ecology/rooting determines tree vs meadow. Trees use a
  crown-area probability; meadow uses a wetness probability.
- Slopes steeper than ~35° are rejected using a local 2 m ground normal, not the
  240 m ecological grade.
- Generation runs as one cancellable async job at a time; up to 128 publication
  updates per frame.

### Representation and LOD

- 10 shared meshes: 3 tree variants × 3 detail levels + 1 grass mesh.
- Tree detail changes at projected sizes (100/18/22 px thresholds with
  hysteresis); grass appears within 76 m. Visibility tapers by each plant’s rank
  instead of ending on a hard ring: grass `76 − 16·rank` m, ground trees
  `350 − 60·rank` m, airborne trees `range × (1 − 0.28·rank)`.
- Trees beyond 80 m are visually offset toward the drawable terrain, reaching the
  full drawn-cut offset at 200 m, while their canonical anchors and collision
  stay on the committed surface.
- Range is capped at 1,770 m; Ground mode further reduces it.
- Vegetation is disabled under `--nearest`, diagnostic overlays, `Max`, below a
  level-8 cut, and within 60 m of missing terrain.
- At Max, plant entities are evicted and aggregate canopy colour is used.

### Collision and local objects

`Vegetation::blocks_step` sweeps visible non-grass trunks against the player’s
step in geographic coordinates. Trunk radius is `0.37 × size × width + 0.24 m`.
Shelter collision is a local box around the shelter; water and steep slopes block
walking separately.

The survey marker and shelter are shown only in Ground mode after ground
refinement, never at Max. The marker respects its durable `deployed` flag. The
shelter sits 4.5 m east and 3.5 m north of the marker.

## 9. UI and inspection

`ui.rs` builds the egui atlas:

- simulation time and, when different, the visible terrain time;
- Orbit/Aircraft/Ground selector;
- time speed and achieved years/s;
- 21 map layers with legends;
- day/night lighting toggle (Game sun mode only);
- cloud toggle (disabled at Max);
- ground marker/rebase controls;
- scenic views (a low aircraft approach to the highest land cell, low coast, survey site);
- world settings (seed, frequency 1–128, relief, erosion, sea level, Generate);
- checkpoint path, Save, Load;
- frame time, patch count, snapshot time, terrain busy/ready state;
- an inspection window for the selected point.

Shift-click casts a camera ray through the current displayed cut. The inspection
panel shows latitude/longitude, displayed solid height, water kind/level/depth,
canonical basin/reach and inferred discharge, plate/boundary, crust thickness and
age, annual climate, runoff, ice and river discharge.

Keyboard shortcuts are disabled while egui wants keyboard input, so typing in a
path field does not pause the world.

## 10. Capture, replay and visual lab

### Screenshot capture

`photo.rs` spawns a second camera at order −1 with an image render target,
copies the player camera’s exposure/tonemapping/projection, reads back after six
frames, strips row padding, and writes an sRGB PNG. Lab captures also write a
`width/2 × height/2` crop taken at `(width/4, height/3)`. `F12` writes `terra.png`.

### `--capture` storyboard

Eight stages at fixed seconds after the first terrain tile is resident:

1. orbit screenshot + diagnostics;
2. switch to Flight, choose glacier/alpine/mountain site;
3. flight screenshot, optional `--audit` ray reprojection;
4. switch to Ground, 960 × 640;
5. ground screenshot;
6. force origin rebase;
7. rebased screenshot;
8. report p50/p95 display frame deltas and exit.

The storyboard waits until at least one terrain tile exists.

### Flight replay

`--flight-replay DIR` starts at the highest suitable relief, flies 440 km out in
eight seconds and back in eight more, and records:

- sampled nadir coverage and patch changes;
- display frame intervals;
- opaque CPU and GPU pass diagnostics (GPU is often unavailable);
- screenshots at waypoints;
- a final terrain diagnostic.

`--benchmark-window flight|orbit` runs Max for the 20–80 Myr window and reports
throughput, lag and publication age. `--stress-publication` cycles speeds,
regenerates a world, and requires the new cut to settle within 120 s.

### Visual lab

`--lab DIR --fixture NAME` drives a deterministic stage machine:

- refine;
- capture start;
- optionally advance a season, switch layer, update appearance/water, rebase,
  or cycle Max;
- capture settled and moving frames;
- write `events.log` and `fixture.toml`, a `<name>.png` still, an
  `<name>-rays.csv` audit (11 × 15 screen grid plus `--probe` points) and, for
  `forest-*`, `sparse-*` and `glacier` only, an `<name>-plants.csv` inventory;
- apply a 90 s watchdog per stage; a timed-out stage or missing screenshot exits
  with an error.

An explicit `--viewport WxH` is kept as the fixture/LOD/capture size even if the
OS clamps the on-screen window. The photo camera renders to an offscreen target
of that size, so a 2× viewport (for example `3200x3160`) produces a true
high-DPI still rather than an upscaled window copy.

Fixture families:

| Family | Names |
| --- | --- |
| Core | `flight`, `mountains`, `orbit`, `orbit-polar`, `orbit-route`, `orbit-zoom`, `orbit-local`, `orbit-roundtrip`, `ground`, `ground-route`, `glacier`, `snowline`, `horizon-pan`, `coast-route` |
| Forest | `forest-orbit`, `forest-10km`, `forest-1km`, `forest-100m`, `forest-ground`, `forest-edge`, `forest-roundtrip` |
| Shared valley | `valley-orbit`, `valley-aircraft`, `valley-low`, `valley-ground`, `valley-flythrough`, `valley-walk`, `valley-mouth`, `valley-shore` |
| Sparse comparison | `sparse-orbit`, `sparse-aircraft`, `sparse-low`, `sparse-ground` |

Lab flags include `--lab-low-sun`, `--lab-clearance`, `--lab-nadir`,
`--lab-raw-bed`, `--layer`, `--switch-layer`, `--season-update`,
`--appearance-update`, `--water-update`, `--lab-macro-maps`, `--lab-rebase`,
`--lab-max-cycle`, `--lab-no-motion-photos` and `--probe`.

`lab/macro_maps.rs` additionally writes global DEM/conditioning/river maps and
PGM height rasters; `lab/phase02.rs` is a frozen comparison DEM.

## 11. Performance modes and graceful degradation

`Max` is a distinct rendering mode, not just a faster clock:

- six level-zero terrain roots, no refinement;
- coarse 64-texel orbital atlas;
- lookup-texture atmosphere;
- no clouds;
- no vegetation;
- no long aircraft shadow cascades or cascade anchoring;
- ground refinement and local objects suspended;
- publication still at ~150 ms so the globe can be inspected.

The diagnostics line from `TerrainView::diagnostic()` reports commit/generation,
time, revision keys, overlay, resident count, deepest level, mesh-set hash,
pending work, build counters, atlas timing/bytes, LOD budget/level, cache
hits/misses, batch milliseconds, vertex/triangle counts and first-upload bytes.
Use it instead of guessing whether a visual difference came from geometry,
water, appearance or the atlas. Every duration in that line is wall-clock CPU
time (build, bake, upload, latency); the app does not measure GPU time there.
Use the `replay.rs` series for display frame deltas and opaque-pass timings, and
report GPU and display numbers separately.

## 12. Known app limitations

- Ground movement is kinematic: no jumping, gravity, swimming, step-up or
  pathfinding. Water and steep slopes simply reject a step.
- Vegetation has a 1.77 km range, 256-block cap, one generation job at a time,
  and no plants at Max.
- Clouds are a single thin layer and do not cast shadows.
- Displayed terrain can lag the simulation; the UI shows both times.
- The prepared cache is 128 MiB. Large traversals can still evict and rebuild
  tiles.
- Low air below ~500 m is level-capped at 15/16. At 100 m and 38 m the 4 px
  target would need level 21/22, beyond `MAX_LEVEL = 19`; `sparse-low` would need
  level 18 and ~64× its patch count. This is a deliberate cost limit.
- The 1,880 km transition shoreline is refined to level 11 for mixed shore
  patches, and the 10,000-patch budget reaches `budget_limited == 0`
  (`lod_px 3.999`, ~113 s at 1600×1580). The moving orbit-zoom frame is smooth at
  that level. The wide settled frame still shows patch-scale white/blue steps:
  probes report full level-8–10 solid and water meshes at mixed adjacent levels,
  while a scanline puts the visible boundary at ~level 7. The water polygon is
  therefore coarser than the solid at the coast, not a missing mesh. Removing the
  steps needs sub-patch water and sea-level clipping at one level for both sides
  in mesh generation; further cut selection or apron work has not changed it.
  Details and the failed buffer experiments are in `PLAN-RESULTS.md` P5.
- The worker command channel can reject commands when full.
- GPU adapter availability is environment-dependent on macOS sandboxes.
- `--check-gpu` exists because the rendering path expects R32Float texture
  support; run it after driver or backend changes.
- GPU pass timings were often unavailable on the tested Metal device. Reports
  distinguish display frame deltas from opaque CPU command recording.
