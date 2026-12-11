# Terra visual sharpness plan

**Status:** implemented (P0–P5); results in `PLAN-RESULTS.md`

**Snapshot:** 2026-12-11, working tree based on `b082b50` with P0–P5 uncommitted

**Scope:** `terra-app` terrain LOD, terrain material, orbital atlas, coastline error, anti-aliasing, documentation

**Non-goals:** simulation or climate changes, seed/fixture drift, checkpoint format changes, Max-mode redesign, vegetation/cloud redesign

This plan covers the full sharpness programme, not only the first fix. Each phase is one bounded session. Finish and verify a phase before starting the next; a smaller fully verified change beats a half-finished phase. Record evidence beside the phase that produced it.

---

## 1. Problem statement

The supplied frame reproduces with the existing `orbit-zoom` fixture (seed 60821, 45 Myr): same coast, snow and dry belt. It is not one bug. The renderer has three independent softness regimes plus several aggravators.

### 1.1 Measured evidence

From `--lab ... --fixture ... --viewport 1600x1580` and the `events.log` diagnostic line. The `lod_px_budget_level` tuple is `max_error_px / budget_limited_patches / level_limited_patches`.

| Pose | Resident | Max level | Max LOD error | Budget-limited |
|---|---:|---:|---:|---:|
| Orbit 12,000 km (`orbit` settled) | 24 | 1 | 1.36 px | 0 |
| Orbit ~1,900 km (`orbit-zoom` moving) | 99 | 6 | 3.86 px | 38 |
| Orbit 290 km (`orbit-zoom` final) | 99 | 6 | 50.5 px | 40 |
| Aircraft 10 km (`flight` settled) | 189 | 10 | 53.8 px | 42 |

Atlas at baseline: 512 texels per face, 16,777,200 bytes with mips, ~0.69 s bake, ~0.03 s upload, ~0.74 s batch latency.

### 1.2 The three causes

**A. Close-view LOD is budget-starved.**  
`CameraRig::terrain_view()` (`crates/terra-app/src/camera.rs`) hard-codes Orbit budget 100, Flight budget 190, `maximum_level: 12`, and only raises the focus level below 500 m altitude. At 10 km, level-10 vertices are ~0.5 km apart against ~7 m pixels. At 290 km, level-6 vertices are ~6–8 km apart against ~190 m pixels. The diagnostic says `budget_limited`, not `level_limited`; raising the level cap alone changes nothing.

**B. Orbital colour has no 0.2–55 km signal.**  
`crates/terra-app/src/orbital.rs` bakes a 512-texel-per-face atlas (~25 km nominal spacing). `crates/terra-landscape/src/appearance.rs` adds only 710 km province noise and 143 km / 55 km bands; at 25 km spacing the 55 km band is filtered out. The ecology path contains 490 m / 120 m / 64 m noise, but above 105 km the shader sets `local = 0` (`crates/terra-app/src/ground_surface.wesl`), so vertex colour and all procedural detail are skipped. The shader's detail bands top out at 128 m. The result is soft 100 km-scale blobs at the default orbit view, even though the cut's radial error is already 1.36 px.

**C. Coastlines are refined by radial error only.**  
`Landscape::geometric_error()` (`crates/terra-landscape/src/surface.rs`) measures radial height deviation. Horizontal shoreline displacement is not in the error. At 12,000 km the cut is level 1, which passes the radial target but leaves an angular coast with ~200 km vertices. This is the "long angular segments" already noted in the Phase 10 results
summary (see `docs/09-history-and-results.md`).

### 1.3 Aggravators

- MSAA is off (`Msaa::Off` in `crates/terra-app/src/main.rs`).
- Orbital inspection shading is flat: `0.72 + 0.40·incidence + relief`, with relief capped at ±0.21 (`ground_surface.wesl`).
- The manual atlas mip uses `max(|dpdx|, |dpdy|)`, which over-blurs at grazing angles.
- The lab writes a half-window crop (`photo.rs`); do not judge an upscaled crop as native framebuffer quality.

### 1.4 What not to do

- Do not raise `maximum_level` alone; the hard cases are budget-limited.
- Do not jump straight to a 2048 atlas; it costs 256 MiB and ~11 s per bake and does not fix the 50 px LOD error.
- Do not enable vertex colour at 12,000 km while the cut is level 1; the raw 490 m / 120 m ecology noise will alias.
- Do not force refinement at 12,000 km where the radial target is already met; its problem is appearance detail.
- Do not hide the result behind a global blur, upscaling, or a different camera pose.

---

## 2. Success criteria

### 2.1 Numeric

- `flight` at 10 km: `max_level >= 13`, `lod_px <= 4`, `budget_limited == 0`.
- `orbit-zoom` at 290 km: `max_level >= 10`, `lod_px <= 4`, `budget_limited == 0`.
- `orbit` at 12,000 km: no regression; still roughly 24 patches and ~1.4 px error, not forced to a high level.
- No fixture enters `coarse_recovery` because of the larger cut.
- Display p50/p95, batch milliseconds, upload bytes and resident patches recorded for each phase. GPU and display timings are reported separately; do not infer GPU time from CPU numbers.

### 2.2 Visual

- The 12,000 km land surface shows coherent detail in the ~2–33 km band instead of only 100 km blobs.
- The 290 km and 10 km views resolve material and relief at roughly pixel scale, not 50 px blobs.
- Coastline segments at 12,000 km are materially shorter and no longer dominate the silhouette.
- No new cube seams, mip shimmer, patch flicker, normal acne, or temporal popping during a short orbit move.
- Max still renders six roots with the coarse atlas and no refinement.

### 2.3 Process

- Each phase updates the owning doc (`docs/04`, `docs/05`, or an ADR) and leaves the tree coherent.
- `cargo fmt`, `cargo check`, `cargo test`, `cargo clippy -D warnings`, doc tests, and `scripts/check_docs.py` pass.
- Seeds, fixtures, checkpoint format, revision hashing and public APIs are unchanged. A display-colour change may bump `PALETTE_VERSION`; that is a deliberate appearance-cache change, not a physical key change.
- Evidence is recorded in `PLAN-RESULTS.md` (new, beside this plan) or the session report, with exact commands and capture paths.

---

## 3. Phase P0 — adaptive detail budget and level

**Outcome:** close orbit and aircraft views stop being budget-starved. This is the highest impact and lowest risk change, and it does not depend on the shader work.

### 3.1 Changes

1. In `crates/terra-app/src/camera.rs::terrain_view()`:
   - Keep Ground at `GROUND_LEVEL` (17).
   - Start Orbit and Flight at a budget of ~1,000 patches. Ground may stay at 360 initially; increase only if a ground fixture shows budget limiting.
   - Derive `maximum_level` from altitude and pixel footprint rather than hard-coding 12. Target ~2–4 px per terrain vertex:
     `pixel_m ≈ 2·altitude·tan(FOV/2) / viewport.y`,
     `vertex_m = 2·R / (2^level · SEGMENTS)`,
     solve for `level` with a target vertex spacing of ~2.5·pixel_m.
   - Clamp to `[4, 16]` (or `[4, 15]`) for non-ground modes. At 12,000 km this allows level 4–5, but the cut should still stop near level 1 because its radial error target is already met.
   - Extend the existing focus-level logic instead of keeping the 500 m-only special case. Keep the focus anchor for ground and very low flight.
2. Add a pure `detail_level(altitude_m, viewport_y) -> u8` helper with unit tests for 290 km, 10 km, 1,900 km and 12,000 km.
3. Measure cache and staging pressure:
   - 1,000 patches are roughly 50–100 MiB of prepared solid/water data. The current cache is 64 MiB (`PREPARED_BYTES`). If eviction thrash appears, raise it to 128 MiB in a separate measured change; do not raise it blindly.
   - Staging is 4 MiB / 32 tiles per frame. A 1,000-patch batch needs ~13 frames; that is acceptable, but record the latency.
   - The 5 s `BATCH_DEADLINE` is binding. If the first 1,000-patch build exceeds it, prefer a larger deadline or a smaller budget in this phase; do not silently collapse to roots.
4. Update the `docs/05-rendering-app.md` §3 table that documents budget 100/190/360 and max level 12.

### 3.2 Acceptance

- `flight` at 10 km: `max_level >= 13`, `lod_px <= 4`, `budget_limited == 0`.
- `orbit-zoom` at 290 km: `max_level >= 10`, `lod_px <= 4`, `budget_limited == 0`.
- `orbit` at 12,000 km: still ~24 patches, `max_level <= 2`, error ~1.4 px.
- No `coarse_recovery`; batch/upload times fit the configured deadline.
- Native captures at 1600×1580 for `orbit`, `orbit-zoom` and `flight`.

### 3.3 Risk

The main risk is build/upload time on the single terrain worker. Mitigate with measurement, a 1,000-patch first step, and a cache/staging adjustment only if the numbers require it.

---

## 4. Phase P1 — mid-scale appearance detail and colour-source blend

**Outcome:** the 0.2–55 km band is no longer empty, and close views use the sharper of atlas and vertex colour without aliasing.

Depends on P0: vertex colour must not be enabled on a level-6 cut.

### 4.1 Changes

1. **Cut-density-aware colour blend** in `ground_surface.wesl` and `material.rs`:
   - Replace the hard `1 - smoothstep(35_000, 105_000, distance_m)` gate. Distance alone is the wrong control.
   - Add a fourth `vec4<f32>` to `SurfaceSettings` (or an equivalent extension of the uniform block) carrying the cut's representative vertex spacing in `.x` and spare lanes for tuning. Update `GroundSurface` field order, `update_material_origin`, and the `uniform_fields_and_flag_lanes_match_the_shader_block` layout test.
   - Populate the spacing from `TerrainView`. Use the deepest resident level scaled by `2R/(2^level·SEGMENTS)`, not the coarsest level: the six root faces are always level 0 and would otherwise force the atlas path everywhere. The shader's distance/cover factors keep the far roots on the atlas.
   - Compute the atlas texel size in metres from the planet radius and atlas dimensions, e.g. `(π/2 · R) / (n - 1)` for a face, or an equivalent exact face-centre/edge measure. Do not hard-code 25 km.
   - Blend to vertex colour only when `cut_spacing_m < atlas_texel_m` (with a smooth 1–2× shoulder). At 12,000 km the cut is level 1 (~200 km spacing) and the atlas stays; at 290 km with P0 the cut is level 10–11 (~0.5 km spacing) and vertex colour takes over; at 10 km with level 14 it is ~32 m and vertex colour dominates.
   - Keep the existing `1 - smoothstep(70, 200, pixels_m)` factor so subpixel vertex colour does not alias.

2. **Ecology noise gating** in `crates/terra-landscape/src/ecology.rs`:
   - `patch` (490 m wavelength) and `vegetation_patch` (120 m) are currently ungated. Multiply them by a spacing feather derived from their Nyquist limits, similar to `grove` and `opening`.
   - Ground spacing 0 must reproduce current ground colour exactly. Only coarse vertex colour changes.
   - Bump `PALETTE_VERSION` because rendered vertex colour meaning changes; update the appearance key tests if any assert the old value.

3. **Orbital-scale bands** in `ground_surface.wesl`:
   - Use the existing `band`/`detail` machinery. Periods must be powers of two so the lattice wrap and the 65,536 m phase remain valid:
     - period 2 → ~32.8 km
     - period 8 → ~8.2 km
     - period 32 → ~2.05 km
     - optionally period 128 → ~512 m
   - Modulate albedo by a small factor and add a bounded normal tilt. Start with ~2–6% albedo amplitude and a normal contribution smaller than the existing 0.16 cap; tune against the fixtures.
   - Do not bypass `keep`; the existing footprint filter is what prevents shimmer. Compute derivatives before new branches, as the file already requires.
   - The bands must be evaluated even when the atlas is the colour source. They are not part of the `local`-gated ecological detail.
   - Do not add a texture fetch or a new dependency.

4. Update `docs/04-landscape.md` (appearance bands, ecology spacing gates) and `docs/05-rendering-app.md` (colour-source blend and new detail).

### 4.2 Acceptance

- 12,000 km native crop gains visible 2–33 km texture; the land no longer reads as only 100 km colour provinces.
- 290 km and 10 km views combine the refined cut with vertex colour/local detail; no aliasing or patch-level colour blocks.
- A short orbit move shows no new shimmer, cube seams, or popping.
- P0 diagnostics unchanged or better; no new budget-limited patches.
- Uniform layout test and palette/revision tests pass.

### 4.3 Risk

The main risk is aliasing from ungated ecology noise or a too-aggressive normal tilt. Mitigate with spacing feathers, the existing footprint filter, and low amplitudes first.

---

## 5. Phase P2 — shoreline-aware LOD

**Outcome:** coastlines stop being the dominant angular silhouette at orbital range.

### 5.1 Changes

1. Extend `Deviation` in `crates/terra-landscape/src/cut.rs` with a separate horizontal shoreline error, e.g. `shore_error_m`. Keep `min_radius_m`/`max_radius_m` radial; do not corrupt the conservative culling bounds.
2. In `Landscape::geometric_error()` (`surface.rs`), detect subcell land/water transitions:
   - Sample the canonical solid height at the patch centre and at the existing subcell probes.
   - If the patch contains both land and water, set `shore_error_m` from the patch span (start with ~0.15–0.25 × patch edge span; cap it). Tune so the 12,000 km coast refines to roughly level 5–8, not to a runaway level.
   - Do not use a raw `patch_span / 2` without a cap; it will over-refine.
3. In `View::projected_error()`, use the maximum of the radial error and the shoreline error for split priority, while keeping the radial bounds for culling.
4. Consider a minimum level near the view-centre coast only if the error term causes budget churn; prefer the error term.
5. Add tests:
   - A patch with mixed land/water gets a nonzero shore error; an all-land/all-water patch does not.
   - The selected cut remains 2:1 balanced and within budget.
   - A 12,000 km coast fixture shortens the visible segment count without exhausting the budget.
6. Update `docs/04-landscape.md` §5 (cut selection/errors).

### 5.2 Acceptance

- At 12,000 km, the coast is visibly less faceted; segments are no longer the largest silhouette artefact.
- `budget_limited` stays controlled; no `coarse_recovery`.
- No new terrain holes or water/solid mismatches at the coast.
- Existing determinism/cut tests pass.

### 5.3 Risk

A naive horizontal error can explode the patch budget. Keep the term capped, measure the patch count at 12,000 km, and tune against the fixture.

---

## 6. Phase P3 — atlas resolution or regional clipmap

**Outcome:** the global atlas supports high-DPI globe views and the remaining regional magnification; if a global increase is the wrong shape, a regional clipmap replaces it.

Only start P3 after measuring P1. P1 may already provide the needed mid-scale detail.

### 6.1 Decision gate

Try the cheaper option first:

- **1024 atlas:** 64 MiB with mips, ~4× the current bake (roughly 2.7 s on the baseline machine). It retains the 55 km band at ~12.4 km spacing and halves magnification at 12,000 km. Risks: the 5 s batch deadline, live-refresh cadence (1,250 ms), and memory.
- **Regional clipmap:** bake a view-cone window at 1–4 km around the camera, reuse cube face addressing, and fall back to the global 512 atlas for the horizon and Max. This is the scalable long-term shape but a larger feature.

Do not go to 2048 globally as a first move; 256 MiB and ~11 s per bake are disproportionate.

### 6.2 Changes if 1024 is chosen

1. Add a size policy in `terrain_render.rs`/`orbital.rs`: 512 while live, 1024 when paused or settled, or a separate atlas batch so the bake does not compete with tile builds.
2. Keep `COARSE = 64` for Max.
3. Update the atlas tests for the new size, mip count and memory; verify cancellation and the shared-edge invariants at 1024.
4. Record bake/upload/latency, peak RSS and atlas upload bytes.
5. Update `docs/05-rendering-app.md` §5 and any atlas size constants in docs.

### 6.3 Changes if a regional clipmap is chosen

1. Design the window/texture layout, addressing and fallback before coding.
2. Reuse `TileKey`/`Face` conventions and the existing seam rules.
3. Keep the shader's atlas binding contract or add an explicit second path; do not silently change the 12-layer contract.
4. Add a max-mode fallback and a no-region fallback.
5. This is a separate session with its own plan; do not fold it into P0–P2.

### 6.4 Acceptance

- The 12,000 km frame at high-DPI native resolution is sharper than the P1 baseline; no visible cube seams.
- Atlas bake/upload fits the configured deadline and cadence, or the renderer explicitly falls back without a visible pop.
- Max still uses the coarse atlas.
- Memory and bake numbers reported.

---

## 7. Phase P4 — edges, shading and anisotropy

**Outcome:** the sharpened geometry and colour read cleanly at the edges and under the inspection light.

### 7.1 Changes

1. **Anti-aliasing:** enable MSAA 4× on the player and photo cameras (`main.rs`, `photo.rs` copies `Msaa`). Measure the display p50/p95 and memory. If MSAA is too costly or incompatible with a render target, add a post-process AA path; do not disable HDR.
2. **Inspection shading:** reduce the 0.72 ambient term and/or raise the ±0.21 relief cap so the new normal detail is visible. Add a control capture with `--unlit`, `--no-detail`, `--no-atmosphere`, `--no-ambient` to separate lighting from data.
3. **Anisotropic atlas sampling:** the current `max(|dpdx|, |dpdy|)` selects the worse footprint. Add a capped anisotropic path using two gradients and `textureSampleGrad`/an explicit anisotropic ratio, or at minimum clamp the over-blur at grazing angles. Verify cube-face layer selection and per-mip edge correction still hold.
4. **Optional atlas normal/height channel:** only if P3 shows the atlas is the dominant colour source and the shader bands are insufficient. Do not add a second full RGBA atlas without a measured need.
5. Update `docs/05-rendering-app.md` §5/§6.

### 7.2 Acceptance

- Coast edges are visibly smoother at 12,000 km, 290 km and 10 km.
- Inspection shading shows relief without punching through the terminator or creating normal acne.
- Grazing-angle terrain is not softer than nadir terrain at the same distance.
- No measurable regression in the 12,000 km orbit fixture; frame cost reported.

### 7.3 Risk

MSAA and anisotropic sampling cost GPU time; GPU pass timings are often unavailable on the test device. Report display frame deltas and CPU command recording, and state GPU time as unmeasured rather than inventing a number.

---

## 8. Phase P5 — integration and final acceptance

**Outcome:** the programme is coherent, documented, measured and safe to keep.

### 8.1 Fixture matrix

Run at native viewport, not upscaled crops:

- `orbit`, `orbit-zoom`, `orbit-local`, `orbit-roundtrip`
- `flight`
- `ground`, `ground-route`
- `valley-orbit`, `valley-aircraft`, `valley-low`, `valley-ground`, `valley-flythrough`
- `glacier`, `snowline`, `coast-route`
- `forest-orbit`, `forest-10km`, `forest-1km`, `forest-100m`, `forest-ground`
- `sparse-orbit`, `sparse-aircraft`, `sparse-low`, `sparse-ground`
- a Max cycle and a paused/refined recovery

For each: capture the native still, record the diagnostic line, and check terrain/water/vegetation invariants. Do not rerun every fixture at every phase; use the matrix for P0 and the final integration, and the focused fixtures for intermediate phases.

### 8.2 Performance and memory

- Record display p50/p95/p99, batch milliseconds, upload bytes, resident patches, max level and prepared-cache hits/misses.
- Report GPU pass timings only if actually available; otherwise say so.
- Check peak RSS against the baseline. A 1,000-patch cut and a 1024 atlas may raise memory; document the trade.
- Confirm the 5 s batch deadline is not being hit in the settled fixtures.

### 8.3 Documentation

- `docs/04-landscape.md`: appearance bands, ecology spacing gates, shoreline error.
- `docs/05-rendering-app.md`: budget/level tables, colour-source blend, atlas size policy, AA, anisotropy.
- `docs/07-data-formats.md` only if a format changes (it should not).
- Add an ADR if adaptive LOD, shoreline error or the atlas policy becomes a cross-cutting contract. Do not rewrite the Phase 01–10 history.
- Run `python3 scripts/check_docs.py` and `python3 scripts/test_check_docs.py`.

### 8.4 Final definition of done

- P0–P4 changes are coherent and individually attributable.
- All acceptance metrics in §2 are met or explicitly deferred with evidence.
- No seed, fixture, checkpoint, revision hash, public API or Max-mode regression.
- Native before/after captures exist for the focused fixtures.
- Full workspace checks pass.
- `PLAN-RESULTS.md` records the commands, diagnostics, capture paths, what was verified and what was not.

---

## 9. Dependency and session order

| Session | Phase | Depends on | Exit condition |
|---|---|---|---|
| 1 | P0 adaptive budget/level | baseline captures | flight/orbit-zoom meet LOD targets; 12,000 km unchanged |
| 2 | P1 mid-scale detail | P0 | 2–33 km texture visible; no aliasing; no LOD regression |
| 3 | P2 shoreline LOD | P0 (and ideally P1) | coast segments reduced without budget explosion |
| 4 | P3 atlas decision | P1 measurements | 1024 or clipmap decision with bake/cadence evidence |
| 5 | P4 AA/shading/anisotropy | P0–P2 | edges/relief improved; cost reported |
| 6 | P5 integration | all | full fixture matrix and docs |

If time is limited, stop after a complete phase. P0 is the most valuable standalone change; P1 is the most valuable default-orbit change.

---

## 10. Risk register

| Risk | Phase | Mitigation |
|---|---|---|
| Single-worker tile build exceeds 5 s deadline | P0, P3 | start at 1,000 patches; measure batch/upload; raise deadline or cache only with evidence; never silently fall back to roots |
| 64 MiB prepared cache thrashes | P0 | measure hits/misses; raise to 128 MiB only after profiling |
| Vertex colour aliases at coarse LOD | P1 | cut-density gate + ecology Nyquist gates + distance factor |
| Orbital detail shimmers | P1, P4 | existing `band` footprint filter; low amplitudes; anisotropic sampling |
| Coast error explodes patch count | P2 | capped horizontal term; budget and 2:1-balance tests |
| 1024 atlas bake competes with tiles | P3 | paused/settled-only policy or separate atlas batch; coarse fallback |
| MSAA cost or target incompatibility | P4 | measure; fall back to a post-process AA path |
| Max mode regresses | all | Max still drains to six roots and coarse atlas; test the Max cycle |
| Determinism/seed drift | all | no RNG changes; display-only changes; no fixture rewrite |
| GPU unavailable on test machine | all | state it; rely on CPU/lab diagnostics and do not claim GPU time |

---

## 11. Evidence log format

For each phase, append to `PLAN-RESULTS.md`:

```text
## Phase Pn — <name>
Date:
Commit/worktree state:
Commands:
Before diagnostics:
After diagnostics:
Native captures:
Display p50/p95/p99:
Batch ms / upload bytes / resident / max level:
Peak RSS:
Checks run:
Not run / blockers:
```

Baseline captures should be made before the first edit and kept under a new `build/goal-baseline/` directory. After-captures go in `build/goal-after/`. Do not modify existing generated captures or unrelated uncommitted work.

---

## 12. Verification commands

Run from the repository root:

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --doc --locked --workspace
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
```

Focused captures:

```sh
target/release/terra-app --lab build/goal-baseline/orbit-zoom --fixture orbit-zoom --viewport 1600x1580
target/release/terra-app --lab build/goal-baseline/flight --fixture flight --viewport 1600x1580
target/release/terra-app --lab build/goal-baseline/orbit --fixture orbit --viewport 1600x1580
```

Repeat into `build/goal-after/` after each relevant phase. Compare the native `settled.png`, not an upscaled `settled-crop.png`.

---

## 13. Ask-first decisions

Stop and ask before:

- adding a dependency or tool;
- changing CI, a public API, checkpoint format, revision keys or seeds;
- moving/renaming modules or crates;
- choosing a 1024 global atlas versus a regional clipmap if the measurement is ambiguous;
- adding a post-process AA dependency rather than using MSAA;
- editing existing generated captures or unrelated uncommitted work.

No dependency is expected for P0–P2. P3/P4 may require a decision.
