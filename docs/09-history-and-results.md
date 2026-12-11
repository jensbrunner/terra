# 09 — Project history, results and direction

This chapter summarises the Phase 01–10 landscape and appearance programme. The
original plan and result files are no longer in the working tree; this chapter
preserves the programme summary and measured outcomes.

## 1. From Kotlin to Rust

Terra began as a Kotlin/KorGE project. Commit `f79fc43` (“out-of-tokens”) is the
last Kotlin reference. The native rebuild is preserved in:

```text
25da118 Backup before rebuild
a590429 Capture scientific reference for the native rebuild
4d4e1ca Prove Bevy Metal rendering and port the spherical geology core
43b1d12 Integrate native planetary physics, rendering and exploration
5754d10 Verify the Cargo desktop build and retire the legacy renderer
ab4da96 Record full-grid and release flight verification
59b9a1a Rust rebuilt
b082b50 Work — Phase 01–10 landscape and appearance implementation
```

The rebuild kept the physically meaningful headless model and replaced the
renderer with Rust + Bevy 0.20 + wgpu/WESL. The old Kotlin source is in history
only; `src/` is an empty directory shell. `tools/plan7` can regenerate legacy
fixtures and compare a Terra survey against a real DEM.

`REBUILD-RESULTS.md` (deleted in `b082b50`; preserved in Git history) records the
initial parity and performance evidence:

- warmed headless **4.977 Myr/s Rust vs 4.172 Myr/s Kotlin**;
- frequency-35 seed 31742: 100 % plate and receiver agreement, scientific
  fields equal at six decimals;
- frequency-8 seed −17 1 Gyr: bed RMSE 0.462 m, max 13.9 m;
- early interactive Max around 3.9 Myr/s orbit and 3.8 Myr/s aircraft;
- early Metal frame p50/p95 around 8.85/10.39 ms.

These are agent-reported baselines, not independent reproductions.

## 2. The ten-phase landscape programme

The programme's mission was to make a generated, evolving planet beautiful and
explorable from orbit to ground, while keeping the physical model stable enough
for a future inhabited world. The phases were work slices, not immutable
specifications.

| Phase | Outcome | Depends on |
| --- | --- | --- |
| 01 | Continuous fields, revision keys, visual lab | rebuild |
| 02 | Independent orbital atlas, richer palette, inspection light | 01 |
| 03 | Geology-conditioned macro geography and coarse drainage | 01–02 |
| 04 | Nested regional erosion and connected channels | 03 |
| 05 | Canonical terrain, geometric-error LOD, orbit-to-ground continuity | 03–04 |
| 06 | Ecological cover and physically based materials | 01–05 |
| 07 | Coherent water, margins, rivers, lakes and ice | 03–06 |
| 08 | Deterministic vegetation from orbit to forest floor | 05–07 |
| 09 | Physical lighting, atmosphere, shadows and clouds | 02, 05–08 |
| 10 | Integration, visual acceptance, performance, next direction | all |

The phase outcomes below preserve the programme summary; the original detailed
plans and result files were removed from the working tree.

## 3. What each phase established

### Phase 01 — fields and diagnostics

- Added the continuous `sample_environment` sampler used by appearance, UI and
  ecology.
- Defined `BedKey` / `SolidKey` / `WaterKey` / `AppearanceKey` lifetimes.
- Built the visual lab with unlit, normal, depth, coverage and diagnostic
  captures.
- Found and separated three visual causes: coarse orbital normals (black land
  spot), direct-water specular (bright coastal patch), and material-normal
  perturbation (dark glacier patch).
- Headless 20–80 Myr: 4.3661 → 4.3316 Myr/s (−0.8 %). Live Max aircraft:
  3.9824 → 4.0449 Myr/s. Flight replay 1,915/1,915 nadir coverage.

### Phase 02 — orbital appearance

- Introduced the independent six-face, 12-layer orbital atlas: 512 texels refined
  (16 MiB with mips) and 64 texels coarse (256 KiB).
- Added seam-safe mip generation and inspection lighting.
- Raw albedo changed at 198,392 of 820,800 pixels in a fixed orbit view.
- Headless 4.4159 → 4.3869 Myr/s (−0.7 %). Max remained near 4.0–4.2 Myr/s with
  six roots, ~0.78 Myr display lag and ~280 ms publication age.

### Phase 03 — macro geography

- Added geology-conditioned parent terrain and named coarse drainage.
- Kept the core bed as authority; parent residual stayed within about ±900 m,
  with p95 109–151 m and mean −2 to −7 m.
- Land-mask changes were small (0.06–0.63 % of the sphere), but relief and slope
  became more structured.
- Headless 4.8300 → 4.8765 Myr/s; Max orbit 4.3849 → 4.3716, flight unchanged at
  4.3193 Myr/s. Six headless runs printed identical summaries through 80 Myr.

### Phase 04 — regional erosion and hydrology

- Replaced the local regional solver with a nested 24/48/96-interval
  reconstruction and shared reach corridors.
- Added stream-power-style incision, deposition, sediment and nested area/flux
  accounting.
- Improved survey relief/slope in wet hills, arid and glaciated scenes, while
  straight two-leg reaches remained.
- Native spillway first-hit p95 was 38.97 m; the glacier comparison showed a
  418 m p95 at a grazing view. Both motivated Phase 05.
- Max orbit 4.4888 → 4.5977 (+2.4 %), flight 4.6482 → 4.6273 (−0.45 %).

### Phase 05 — canonical terrain and LOD

- Defined the canonical surface contract: `bed_m`, `solid_m`, `water_m`,
  `ground_at`, sea-relative metres and geocentric radius.
- Added sampled geometric-error LOD, 1.8 px target, 2:1 balanced cuts, shared
  normals and a 64 MiB prepared cache.
- Foreground reprojection p95 improved substantially:

| Capture | Phase 04 → 05 p95 |
| --- | ---: |
| 3.5 km spillway | 10.300 → 3.853 px |
| Wet hills | 1.261 → 0.150 px |
| Mountain | 0.873 → 0.204 px |
| Glacier | 0.447 → 0.193 px |
| Ground | 0.002 px |

- Flight replays kept full coverage. Max stayed ~4.2 Myr/s with p95 ~18 ms at
  the native viewport. Warmed headless 4.7343 → 4.7607 Myr/s; all six summaries
  identical at 80 Myr.

### Phase 06 — ecological materials

- Added `Landscape::ecology_at` with rock, forest, meadow, dry cover, soil,
  alluvium, snow and land-ice fractions.
- Added 240 m grade, sediment/depression and wetness descriptors, and a shared
  dielectric palette.
- Material changes affected millions of pixels in matched views while solid
  meshes stayed stable.
- Headless/Max throughput within ~1 %. Sparse and glacier surfaces still looked
  broad and lightly textured.
- Established the shared valley (31742) and sparse southern (60821) evaluation
  sites.

### Phase 07 — water and ice

- Fixed the disconnected river ribbon with reach-aware tile sampling. Canonical
  wet centerline coverage went from 259/401 to 401/401; drawn water from 1–4/401
  to 400–401/401.
- Added coherent lake/ocean/river clipping and shoreline crossings.
- Spillway foreground p95 improved 4.30 → 2.79 px.
- Water triangle counts rose in the valley; cumulative coast-route mesh payload
  fell from 418.0 to 237.5 MiB.
- Max orbit +6.0 %, flight +3.3 %; headless −1.7 % with identical summaries.
- Remaining: angular shores, analytic river→ocean level step, no deltas, foam,
  flow animation or refraction.

### Phase 08 — vegetation

- Added deterministic plant identity, blocks, LOD meshes and trunk collision.
- Placements stayed stable across 1 km/100 m/ground, origin rebases, seasonal
  appearance and water-only revisions.
- Ground/100 m/1 km had 1,436/2,619/6,473 trees; placement memory was
  1.5–7.7 MiB and shared plant meshes 149,020 bytes.
- Display p50/p95 mostly 8.3/8.6 ms; one moving edge run had a 17.76 ms p95 and
  a 54.53 ms p99. Reverse-order runs showed much smaller tails, so the motion
  cost was not fully isolated.
- Max throughput +0.1–0.3 %. Remaining: low-poly crowns, repetitive ground
  foliage, dense crown shadows, no wind/phenology.

### Phase 09 — lighting, atmosphere and clouds

- Added physical/calendar and inspection sun modes, sky fill, cascade anchoring,
  long aircraft shadows, an Earth-like atmosphere and optional clouds.
- Sky-fill work raised a dark tap from RGB (0,0,0) to (29,32,27); rebase
  differences fell from 6,978 to 3,026 pixels >8 codes.
- Cloud mesh: 25,350 vertices, 49,152 triangles, 1,806,624-byte payload, bake
  2.28–2.33 ms.
- Close-orbit clouds raised p95 to ~16.9 ms; wide globe stayed ~8.6 ms.
- Max throughput −0.84 % orbit, −0.35 % flight, within run spread.

### Phase 10 — integration and acceptance

- Reduced the atmosphere seam at 92 km from **0.9204 to 0.0060 RGB
  codes/channel**; pixels >8 codes 264 → 259.
- All 165 settled first-hit records matched across 15 primary stills.
- Spillway 2.71 px p95 / 4.84 px max, improved but still above the 1–2 px goal.
- Forest edge p99 11.57 → 10.94 ms; clear close orbit p99 16.95 → 10.34 ms;
  cloud close orbit p95 remained ~16.97 ms.
- Max orbit 4.3218 → 4.3505 Myr/s, aircraft 4.3558 → 4.3296; peak RSS
  393–400 MiB.
- Warmed headless pairs showed large scatter (3.75→3.66, 3.60→3.64,
  5.12→5.06 Myr/s) attributed to power/thermal state, not the desktop patch.

## 4. Visual acceptance ratings

Phase 10 rated scenes 1–5 on structure / material / atmosphere / coherence /
readability:

| Scene | Ratings | Main observation |
| --- | --- | --- |
| Year-zero globe, 31742 | 3 / 3 / 4 / 3 / 4 | Recognizable continents and belts; some green regions still painted |
| Shared valley orbit and shelf | 3 / 3 / 4 / 3 / 3 | Readable shore; a long coastal corner dominates |
| 10 km and 1 km valley | 3 / 3 / 3 / 4 / 4 | Same valley/channel; soft material gradients |
| River mouth and shoreline | 3 / 2 / 3 / 4 / 4 | Connected outlet; straight reach and simple banks |
| Forest edge and floor | 3 / 3 / 4 / 4 / 4 | Recognizable stand and clearing; low-poly crowns, uniform floor |
| Sparse 60821 | 2 / 2 / 3 / 4 / 3 | Pale bench, long ribbons, near-monotone bare ground |
| Glacier 60821 | 2 / 2 / 4 / 3 / 3 | Ice and haze read at distance; little surface relief/flow |
| Held-out −17 / 4 Myr | 3 / 3 / 4 / 4 / 4 | Distinct coasts and partial daylight |
| Held-out 48109 / 12 Myr | 2 / 2 / 4 / 4 / 3 | Aircraft pose landed over open ocean |
| Held-out 91007 / 73 Myr | 3 / 3 / 3 / 3 / 3 | Broad relief, muted foreground variation |

## 5. Current limitations

These are the honest open issues at the end of Phase 10. The later visual
sharpness programme (P0–P5 in the root `PLAN.md` and `PLAN-RESULTS.md`) changed
the LOD budgets, buffers and cache described in [Landscape](04-landscape.md) and
[Desktop application](05-rendering-app.md); its remaining open defect is the
1,880 km shoreline steps recorded there.

### Terrain and water

- Angular coastlines and simplified, often straight rivers remain the largest
  visual defects.
- The 3.5 km spillway still exceeds the 1–2 px foreground target.
- Lake shape is bounded by the parent basin; there are no deltas, distributaries,
  foam, flow animation, refraction or full waves.
- Earth DEM calibration of reconstructed relief is still open.

### Surface appearance

- Sparse and glaciated surfaces look broad and lightly textured.
- Some large green regions read as painted rather than ecological.
- Forest floor and crowns are visibly low-poly.
- Material provinces are proxies, not lithology or soil maps.

### Climate and physics

- No prognostic atmospheric momentum/moisture beyond the diagnostic transport
  cycle; no full GCM or dynamic ocean.
- No volcanic CO₂ outgassing; carbon relaxes through weathering only.
- No flexural isostasy or mantle convection beyond per-plate forcing.
- Erosion consumes the previous climate runoff and runs every ~2 Myr, so
  feedback is lagged.
- Heat solver can panic if it fails to converge to 0.025 W/m².

### Rendering and tooling

- GPU pass durations and GPU residency were generally unavailable on the tested
  Metal device; many numbers are display-frame or CPU recordings.
- Close-orbit clouds cost ~17 ms p95.
- Vegetation motion tails and dense crown shadows need profiling.
- No Windows/Linux runtime graphics validation; macOS Metal is primary.
- Checkpoints are version 1 with no migrations.
- The prepared terrain cache is 128 MiB after the sharpness work and can still
  thrash on long traversals.
- Phase 01–10 is committed in `b082b50`; the P0–P5 visual sharpness changes
  remain uncommitted in the working tree.

## 6. Next scientific workstream

Phase 10 ranks the next steps:

1. **Terrain and water calibration.** Freeze four small evaluation windows
   (rocky shelf, wet hills, dry basin, ice margin). Compare slope–area curves,
   local relief, channel sinuosity and coast complexity after 250 m and 1 km
   filtering. Use Copernicus DEM, WorldCover and MERIT Hydro where coverage and
   terms fit. Tune one canonical shore/drainage reconstruction, then retest the
   shared route and a held-out coast with the six-root Max budget. Record basin
   topology, outlet continuity and solid/water invariants before judging looks.
2. **Ocean heat transport** for stronger regional climate gradients.
3. **Persistent planetary feature IDs** for future structures and edits.
4. **Dynamic biosphere and soils.**
5. **A persistent ground-level vertical slice.**

The visual target remains a planet that is coherent and interesting from orbit,
aircraft and foot, not merely a passing test suite or a good frame time.

## 7. How to read the result files

Each phase result followed a similar pattern:

- locked baseline hashes and environment;
- contract changes and algorithms;
- reproduction commands and fixture manifests;
- matched images and numeric comparisons;
- correctness, coverage and performance tables;
- known regressions, deviations and next dependencies.

The images (`*-METAL.jpg`, `*-FLYTHROUGH.jpg`, etc.) are review references, not
runtime assets. Large captures and logs live under ignored `build/` and reproduce
with the lab and replay commands in the development guide.
