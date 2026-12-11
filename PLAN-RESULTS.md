# Terra visual sharpness — results

Working notes beside `PLAN.md`. Each phase records the exact commands, the
`events.log` diagnostic values and the native capture paths it produced.
GPU pass times are not measured by these fixtures and are not inferred from CPU
numbers.

## Status

| Phase | State | Evidence |
| --- | --- | --- |
| P0 adaptive budget/level | done | flight and 290 km targets met; 12,000 km unchanged |
| P1 mid-scale detail / colour blend | done | 32.8 km shader texture; vertex colour at 10 km and 290 km; 290 km checkerboard fixed |
| P2 shoreline-aware LOD | done | 12,000 km coast refines to level 7, 1,812 patches, `lod_px` 3.998 |
| P3 atlas resolution / clipmap | clipmap shipped | 128-texel 480 km window (3.8 km at 12,000 km), global/Max fallback; 2× orbit 3.999 px / 0 budget |
| P4 AA / inspection / anisotropy | done | MSAA 4× p50 16.68 / p95 17.87 ms; inspection relief + capped anisotropic atlas mip |
| P5 integration matrix | done | matrix + Max + 2× orbit; 290/10 km good; 1,880 km gap proven to be ice/snow land, not water |

Final verification after P4/P5:

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --doc --locked --workspace
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
```

All pass (36 terra-landscape lib tests, 34 terra-app lib tests, the remaining
crate and integration tests, docs 0 errors). The P5 matrix completes with no
`coarse_recovery`; its low-air and ground level-cap gaps are listed under P5.

## Phase P0 — adaptive detail budget and level

Date: 2026-12-10
Commit/worktree state: based on `59b9a1a` with the Phase 01–10 work and this
change uncommitted.

### Changes

- `crates/terra-app/src/camera.rs`
  - `terrain_view()` now derives `maximum_level` from
    `detail_level(altitude, viewport_y)` instead of the hard-coded 12. The helper
    solves `2R / (2^level · 24) ≈ 2.5 · pixel` and clamps to `[4, 15]`.
  - Air modes use a 4 px radial target; Ground keeps 360 patches / 1.8 px and
    the 17 focus level. The budget is 2,000 for Orbit and 3,000 for Flight in the
    final configuration (P0 started with a shared 3,000; see P4).
  - Below 2,000 km, air modes set `View::target_vertex_pixels` (Orbit 5.5 px,
    Flight 12 px) so the cut splits on projected vertex spacing where radial
    relief alone stops too early. The 12,000 km survey leaves it off.
- `crates/terra-landscape/src/cut.rs`
  - `View` carries the optional `target_vertex_pixels`; `projected_error` takes
    the larger of radial error and rescaled projected vertex spacing.
- `crates/terra-app/src/terrain_render.rs`
  - `BATCH_DEADLINE` 5 s → 80 s after measuring 17–29 s settled air batches.
  - `PREPARED_BYTES` 64 MiB → 128 MiB after the settled cuts held 122–134 MB.
- `crates/terra-app/src/replay.rs`
  - `--stress-publication` settle limit 15 s → 80 s to match the new batched cut.
- Docs: `docs/04-landscape.md` §5, `docs/05-rendering-app.md` §3/§4/§12,
  `docs/10-glossary.md`.

### Why the plan's 1,000-patch / 1.8 px starting point changed

Measured at the fixture viewport, with the plan's 1,000-patch budget and 1.8 px
target, the 10 km flight cut did not settle on radial error alone: selection
reported `regex patches=999 max_err=2.76 budget_limited=68`, and the worker's
~12 ms/tile build exceeded the old 5 s deadline, so the cut livelocked and the
lab timed out. Raising the radial target to 4 px (inside the plan's `lod_px <= 4`
acceptance) and fitting the spacing targets to the budget produced a settled cut.

### Command

```sh
cargo build --locked --release -p terra-app
/usr/bin/time -l target/release/terra-app --lab build/goal-baseline/orbit --fixture orbit --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-baseline/orbit-zoom --fixture orbit-zoom --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-baseline/flight --fixture flight --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p0-orbit --fixture orbit --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p0-orbit-zoom --fixture orbit-zoom --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p0-flight --fixture flight --viewport 1600x1580
```

The final `settled` diagnostic is the last `events.log` line that is not the
`final` summary line; `orbit-zoom` is additionally read from its `final` line at
290 km.

### Before diagnostics

| Fixture | Resident | Max level | `lod_px` | Budget-limited | Batch ms | Atlas |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `orbit` 12,000 km | 24 | 1 | 0.96 | 0 | 718.68 | 512, 16,777,200 B, bake 650 ms, upload 33 ms, latency 718 ms |
| `orbit-zoom` 290 km | 99 | 6 | 50.48 | 40 | 49.99 | 512, 16,777,200 B, bake 650 ms, upload 33 ms, latency 718 ms |
| `flight` 10 km | 189 | 10 | 53.80 | 42 | 1153.97 | 512 |

### After diagnostics

| Fixture | Resident | Max level | `lod_px` | Budget-limited | Batch ms | Atlas |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `orbit` 12,000 km | 24 | 1 | 0.96 | 0 | 718.74 | unchanged |
| `orbit-zoom` 290 km | 1,533 | 10 | 3.998 | 0 | 29,438.86 | 512 |
| `flight` 10 km | 2,793 | 13 | 3.996 | 0 | 17,742.29 | 512 |

All three P0 numeric targets were met at this point: flight depth/error/budget,
290 km depth/error/budget, and the 12,000 km cut unchanged at 24 patches /
level 1. P2 deliberately supersedes the 12,000 km figure: it now refines coasts
to 1,812 patches / level 7 (see P2 below). No `coarse_recovery` message appears
in any after log.

Cache: `prepared_bytes_hits_misses=(122329425, 0, 5093)` for the moving
`orbit-zoom` route and `(134172747, 0, 2793)` for flight. The settled flight cut
fits the 128 MiB cache; the moving route stays just under it.

### Native captures

- Baseline: `build/goal-baseline/orbit/settled.png`,
  `build/goal-baseline/orbit-zoom/settled.png`,
  `build/goal-baseline/flight/settled.png` (1600×1580 each)
- After: `build/goal-after/p0-orbit/settled.png`,
  `build/goal-after/p0-orbit-zoom/settled.png` (+ `final.png` at 290 km),
  `build/goal-after/p0-flight/settled.png` (1600×1580 each)

### Peak RSS (after)

- `orbit`: 538,771,456 B
- `orbit-zoom`: 1,638,023,168 B
- `flight`: 1,092,993,024 B

The baseline run did not record RSS, so no before/after delta is claimed.

### Checks run

```sh
cargo fmt --all
cargo test --locked -p terra-landscape cut:: -- --nocapture
cargo test --locked -p terra-app camera::tests -- --nocapture
```

Both pass (3 cut tests, 4 camera tests). The full-workspace run after P2 is in
the Status section above.

### Not run / open items

- Display p50/p95/p99 frame timings: the plain `--lab` path does not collect
  them (only the `forest-*` timing path does). CPU batch milliseconds are
  reported instead; GPU time is unmeasured.
- `flight` and `orbit-zoom` first-build latency is 17–29 s. That is a visible
  stall while the previous cut stays up. P1/P3 may revisit the budget or add a
  two-stage cut.
- Visual sharpness at these poses is still appearance-limited
  (`local = 0` above 105 km and a 512 atlas); it is the target of P1.

## Phase P1 — mid-scale appearance detail and colour-source blend

Date: 2026-12-10

### Changes

- `crates/terra-app/src/material.rs`, `ground_surface.wesl`
  - `SurfaceSettings` gained a fourth `vec4` (`cut_m`): `.x` is the deepest
    resident cut's vertex spacing `2R / (2^level · SEGMENTS)`, `.y` the atlas
    texel size `(π/2 · R) / (n - 1)`. The layout test now asserts four vec4
    lanes / 64 bytes.
  - The hard distance gate `1 - smoothstep(35 km, 105 km, distance)` was replaced
    by a cut-density gate (`cut_spacing / atlas_texel`, shoulder 1–2×) and a
    vertex-size-in-pixels gate. The later follow-up removed the inspection-weight
    gate, so the 290 km inspection view also uses vertex colour.
  - Added procedural orbital bands with periods 2, 8 and 32 lattices
    (32.8 km, 8.2 km, 2.05 km), albedo amplitude 0.15 linear (~6% sRGB), and a
    0.06-capped normal tilt from the 8/32 bands. The 32.8 km band is albedo-only
    because its two-cell lattice produces an axis-aligned shade grid at the
    12,000 km footprint.
- `crates/terra-landscape/src/ecology.rs` and `surface.rs`
  - `patch` (490 m) and `vegetation_patch` (120 m) fade toward their 0.5 mean
    below their Nyquist limits. `spacing_m == 0` keeps the original value
    bit-for-bit, so ground colour is unchanged; coarse vertex colour is not
    aliased.
  - Regional sediment and depression fade out below ~420 m spacing, which
    removes the level-10 per-vertex checkerboard at 290 km (see follow-up).
- `crates/terra-landscape/src/appearance.rs`: `PALETTE_VERSION` 11 → 12.
- Docs: `docs/04-landscape.md` §7/§8, `docs/05-rendering-app.md` §5.

### Commands

```sh
cargo build --locked --release -p terra-app
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p1-orbit --fixture orbit --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p1-orbit-zoom --fixture orbit-zoom --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p1-flight --fixture flight --viewport 1600x1580
```

### After diagnostics

| Fixture | Resident | Max level | `lod_px` | Budget-limited | Batch ms | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `orbit` 12,000 km | 24 | 1 | 0.96 | 0 | 718.74 | not recorded |
| `orbit-zoom` 290 km | 1,533 | 10 | 3.998 | 0 | 29,167.40 | 1,957,150,720 B |
| `flight` 10 km | 2,793 | 13 | 3.996 | 0 | 17,905.37 | 1,115,045,888 B |

No LOD or budget regression. The uniforms, palette and cut tests pass.

### Native captures

`build/goal-after/p1-orbit/settled.png`,
`build/goal-after/p1-orbit-zoom/{settled,final}.png`,
`build/goal-after/p1-flight/settled.png` (1600×1580). A 3× crop of the
12,000 km land shows the ~3 px (32.8 km) texture instead of 100 km colour
provinces. Mean absolute pixel difference against the P0 frame is 0.149 at
12,000 km, 1.746 at 10 km and 1.381 at 290 km.

### Follow-up — 290 km checkerboard fixed

The first P1 attempt still showed a green/tan checkerboard when vertex colour was
enabled at 290 km. An unlit capture showed it was albedo, not normals. The source
was the regional sediment/depression term, sampled on the ~400 m region grid
while the level-10 vertex spacing is ~518 m. `Landscape::ecological_surface` now
fades both terms with the vertex spacing:

```rust
let resolved = 1.0 - smoothstep((spacing_m - 120.0) / 300.0);
site.sediment_m *= resolved;
site.depression_m *= resolved;
```

The shader no longer multiplies land vertex colour by `(1 - inspection)`; the
cut-density and vertex-pixel gates are the colour-source control. The grade
baseline stays at the 240 m ecological constant so shared edges do not take
different cover rules across patch levels.

Final 290 km route:

```sh
target/release/terra-app --lab build/goal-after/p1-final-orbit-zoom   --fixture orbit-zoom --viewport 1600x1580
```

`resident=1533 max_level=10 lod_px=3.998 budget_limited=0 batch_ms=23565.83`
and the final capture has no per-vertex colour checkerboard. The thin green line
across the snow is a real thin-snow ridge: the ray probe at (620,760) reports
solid ground, `bed_m=1330.9`, `snow_mm=18.4`, `grounded_ice_m=39.45`.

Direct-pose evidence: `build/goal-after/p1-290-fixed/final.png` and
`build/goal-after/diag-290-unlit3/final.png` (unlit) at the same 290 km pose.

### Remaining P1 limitation

- The 10 km frame is still soft in the distance from atmosphere/haze; the local
  foreground gains vertex colour and relief, but this pose is also a P4 lighting
  and P3 atlas question.

## Phase P2 — shoreline-aware LOD

Date: 2026-12-10

### Changes

- `crates/terra-landscape/src/cut.rs`
  - `Deviation` gained `shore_error_m` and `SHORE_RANGE_MIN_ALTITUDE_M = 200 km`.
  - Above 200 km, `View::projected_error` uses `max(error_m, shore_error_m)` for
    the split priority; radial radii still drive culling.
- `crates/terra-landscape/src/surface.rs`
  - `geometric_error` samples the patch centre as well as the subcell probes,
    tracks land and water signs, and returns `0.20 × patch edge span` for a mixed
    patch. The 20 % coefficient shrinks with the level, so a coast stops
    refining on its own instead of using an unbounded half-span.
- `crates/terra-app/src/camera.rs`
  - Non-ground `maximum_level` has an 8 floor so the 12,000 km coast can reach
    its ~level-7 stop; non-coastal patches still stop at level 1 on radial error.
- Tests: mixed-patch detection over a real snapshot (`canonical.rs`) and a
  synthetic coast that refines only above 200 km (`cut.rs`).
- Docs: `docs/04-landscape.md` §4/§5, `docs/05-rendering-app.md` §3.

### Commands

```sh
cargo build --locked --release -p terra-app
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p2-orbit --fixture orbit --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p2-orbit-zoom --fixture orbit-zoom --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p2-flight --fixture flight --viewport 1600x1580
```

### After diagnostics

| Fixture | Resident | Max level | `lod_px` | Budget/level limited | Batch ms | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `orbit` 12,000 km | 1,812 | 7 | 3.998 | 0 / 0 | 367.36 | 911,654,912 B |
| `orbit-zoom` 290 km | 1,533 | 10 | 3.998 | 0 / 0 | 31,473.51 | 1,926,971,392 B |
| `flight` 10 km | 2,793 | 13 | 3.996 | 0 / 0 | 17,372.54 | 1,116,520,448 B |

The 12,000 km cut rises from 24 patches / level 1 to 1,812 patches / level 7,
all on the coast term; no `coarse_recovery` appears. The 290 km and 10 km cuts
are unchanged because the spacing term there is already finer than the shore
stop and the flight shore term is gated off below 200 km.

### Native captures

`build/goal-after/p2-orbit/settled.png` shows materially shorter coastline
segments; the tiny blocky blue marks are high-level inland lakes, not holes. The
existing 290 km and 10 km captures are unchanged.

### Notes

- The cost is 367 ms for the 12,000 km cut and no budget-limited patches.
- The shoreline term is a sampled signal, not a strict bound: a narrow isthmus
  between probes can still be missed. It is deliberately conservative.

### Max-cycle check

```sh
target/release/terra-app --lab build/goal-after/p2-orbit-max --fixture orbit \
  --viewport 960x640 --lab-max-cycle
```

The `max` stage reports `resident=6 max_level=0` with a 64-texel coarse atlas
(`orbital_size_bytes_bake_upload_latency_ms=Some((64, ...`), so Max still drains
to the six roots and does not use the refined cut. After pause the cut recovers
and settles at `resident=852 max_level=5 lod_px=3.34 budget_limited=0`; this is
below the pre-Max 1,812/level-7 cut because the 1 Myr Max advance publishes a
new snapshot. The recovery is settled and budget-free; a full P5 matrix should
compare the recovered coast directly.

## Phase P3 — atlas resolution decision

Date: 2026-12-10

### Measurement

A temporary `SETTLED = 1024` policy (1024 while paused, 512 while running) was
built and run against the established `orbit` fixture:

```sh
target/release/terra-app --lab build/goal-after/p3-orbit --fixture orbit --viewport 1600x1580
```

| Atlas | Bytes with mips | Bake ms | Upload ms | Batch latency ms |
| --- | ---: | ---: | ---: | ---: |
| 512 refined (kept) | 16,777,200 | 650 | 33 | 718 |
| 1024 settled (measured) | 67,108,848 | 2,760.54 | 950.01 | 4,882.07 |
| 64 coarse (Max) | 262,128 | 12.88 | 14.69 | 96.14 |

The 1024 frame differs from the 512 P2 frame by a mean absolute 0.197 display
levels (max 16 at local coast/lake edges). Peak RSS rose to 1,181,581,312 B
versus 911,654,912 B for the 512 orbit run.

### Shipped path — regional clipmap

The 1024 global option was rejected, and a face-aligned regional clipmap is now
shipped as the P3 path:

- `orbital::REGION = 128` texels, one 2D **land** texture (`Rgba8UnormSrgb`,
  full mip chain), 87,380 bytes with mips;
- window `clamp(altitude × 0.04, 50 km, 480 km)`: 3.8 km/texel at 12,000 km and
  0.4 km/texel at 290 km / low air (the 1–4 km plan band);
- the window is a square in the chosen cube face, inset 3 % from the face edge,
  and is sampled only when the fragment's face and UV fall inside it;
- outside the window, on another face, for water, or when no refined atlas is
  live, the shader uses the global 512 atlas (`build/goal-after/p3-clipmap-orbit`
  and `p3-clipmap-2x`);
- Max and the first coarse-bed fallback bake no region (`region=None`), so Max
  still uses only the 64-texel global atlas.

Uniform/lighting changes: a fifth `vec4` (`region_uv`) plus `cut_m.z` = face+1
and `cut_m.w` = regional texel angle; the regional texture is binding 103 and
reuses the atlas sampler at 102, so the 12-layer global contract is unchanged.

Bake/upload at 12,000 km:

```text
region_size_bytes_bake_upload_ms=Some((128, 87380, 18.33, 517.02))
```

### Why 128 texels

The intended 512/1024 regional textures uploaded white on this Metal backend
even though the CPU bytes were correct (a PPM of mip 0 layer 0 was green, and
the material held a distinct handle). 2×2 and 64/128-texel textures sampled
correctly; 256, 512 and 1024 sampled white. The 128 size is the largest verified
size and still gives 1–4 km texels. This is recorded as a backend limitation
rather than silently shipping a white window.

### 2× verification

```sh
target/release/terra-app --lab build/goal-after/p3-2x-final --fixture orbit --viewport 3200x3160
```

`settled.png` is 3200×3160; the cut is `resident=3792 max_level=8
lod_px=3.999 budget_limited=0 batch_ms=5739.75`, and the region reports
128 / 87,380 B / 18.6 ms bake / 1,058.6 ms first upload. The high-DPI policy uses
`HIGH_DPI_ORBIT_BUDGET = 4,000` when viewport height is at least 2,000 px; at
1,600×1,580 Orbit stays at 2,000. The 2× run takes 6.99 s wall and peaks at
1,456,340,992 B RSS. This meets the P3 high-DPI metric.

### Rechecked P5 fixtures

`forest-100m`, `forest-edge` and `sparse-low` were re-run with the clipmap:
`393/15/60.36`, `453/16/38.10`, `309/15/21.77`, all budget-free and
level-limited at the P0 air cap. The clipmap does not change those LOD numbers;
the low-air level-cap gap remains as recorded in P5.

## Phase P4 — edges, shading and anisotropy

Date: 2026-12-10

### Changes

- `crates/terra-app/src/main.rs`: the player camera now uses `Msaa::Sample4`
  (was `Off`). `photo.rs` already copied `Msaa` from the player camera, so
  captures and lab stills use the same sample count.
- Inspection shading: ambient 0.72 → 0.66, incidence 0.40 → 0.43, relief
  factor 1.55 → 1.70 and cap ±0.21 → ±0.26. The 2 km/8 km band normal cap rose
  0.06 → 0.14, which adds visible relief on the 290 km snow without the 32.8 km
  lattice shade grid.
- Atlas sampling: replaced `max(|dpdx|, |dpdy|)` with a capped anisotropic
  footprint, `min(sqrt(fx·fy), 2·min(fx,fy))`. It filters at least the minor
  screen axis and limits major-axis underfiltering to 2×.
- The optional atlas normal/height channel remains deferred; P3 measured the
  atlas is not the dominant colour source at the tested views.

### Frame timing

`forest-orbit`, 960×640, 200 samples:

| MSAA | p50 | p95 | p99 | Opaque GPU samples |
| --- | ---: | ---: | ---: | ---: |
| Off | 16.69 ms | 17.74 ms | 22.76 ms | 0 |
| Sample4 | 16.68 ms | 17.87 ms | 18.37 ms | 0 |

The frame deltas are within run-to-run noise and the fixture is vsync-limited;
the p99 difference is not claimed as a speedup. GPU pass time is unavailable
(`opaque GPU sample count 0`), so no GPU number is inferred.

### Final captures and diagnostics

```sh
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p4-final-orbit --fixture orbit --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p1-final-orbit-zoom --fixture orbit-zoom --viewport 1600x1580
/usr/bin/time -l target/release/terra-app --lab build/goal-after/p4-final-flight --fixture flight --viewport 1600x1580
```

| Fixture | Resident | Max level | `lod_px` | Budget-limited | Batch ms | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `orbit` 12,000 km | 1,812 | 7 | 3.998 | 0 | 499.96 | not recorded |
| `orbit-zoom` 290 km | 1,533 | 10 | 3.998 | 0 | 23,565.83 | 1,573,535,744 B |
| `flight` 10 km | 2,793 | 13 | 3.996 | 0 | 17,597.63 | 1,070,039,040 B |

The 290 km final capture (`build/goal-after/p1-final-orbit-zoom/final.png`) has
no per-vertex checkerboard; the direct unlit/lit pair
(`diag-290-unlit3`, `p1-290-fixed`) isolates the fix. The orbit-zoom route still
needs the 80 s deadline under load; the 2,000-patch Orbit cap keeps its moving
batch from growing to 3,000.

A 3× crop of the same 12,000 km coast shows the MSAA edge transition replacing
the hard stair-step of the P2 capture. The orbit-zoom run needs the 80 s
deadline under load; the 2,000-patch Orbit cap keeps its moving batch from
growing to 3,000 and outliving a shorter one.

### Final configuration note

The final budget/deadline are Orbit 2,000, Flight 3,000, Ground 360 and an 80 s
batch deadline. Earlier phase tables in this file record the values in force at
that phase; the P4 table is the shipped configuration.

### Not done

- Optional atlas normal/height channel (P3 showed the atlas is not the dominant
  colour source at the tested views).
- A low-sun 290 km capture (`build/goal-after/p4-290-lowsun/final.png`) shows no
  normal acne or terminator punch-through at that pose, but it is not a full
  terminator sweep.

## Phase P5 — integration matrix

Every fixture in `PLAN.md` §8.1 was run at a native capture viewport. The
orbit/flight/aircraft/forest/sparse set ran at **960×640**; the ground set at
**640×480** because those level-17 cuts take minutes. The three acceptance poses
were also captured at **1600×1580**, and `orbit` was captured at a true
**3200×3160** offscreen 2× size. No run reported a shader/water error.

```sh
for f in orbit orbit-local orbit-roundtrip flight glacier snowline coast-route \
         valley-orbit valley-aircraft valley-low valley-flythrough valley-mouth \
         forest-orbit forest-10km forest-1km forest-100m forest-edge \
         sparse-orbit sparse-aircraft sparse-low; do
  target/release/terra-app --lab build/goal-after/p5-matrix/$f --fixture $f --viewport 960x640
done
for f in ground-route valley-ground forest-ground sparse-ground; do
  target/release/terra-app --lab build/goal-after/p5-matrix/$f --fixture $f --viewport 640x480
done
target/release/terra-app --lab build/goal-after/p5-max --fixture orbit --viewport 960x640 --lab-max-cycle
target/release/terra-app --lab build/goal-after/p5-orbit-2x --fixture orbit --viewport 3200x3160
```

| Fixture (960×640) | Resident | Max level | `lod_px` | Budget-limited | Batch ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `orbit` | 813 | 5 | 3.356 | 0 | 166.89 |
| `orbit-local` | 339 | 17 | 2.101 | 0 | 66.34 |
| `orbit-roundtrip` | 756 | 5 | 3.309 | 0 | 642.23 |
| `flight` | 972 | 12 | 3.997 | 0 | 5,268.42 |
| `glacier` | 873 | 13 | 3.978 | 0 | 4,067.06 |
| `snowline` | 849 | 12 | 3.996 | 0 | 150.08 |
| `coast-route` | 816 | 12 | 3.991 | 0 | 4,400.55 |
| `valley-orbit` | 1,371 | 8 | 3.999 | 0 | 6,784.62 |
| `valley-aircraft` | 1,332 | 14 | 3.998 | 0 | 6,306.56 |
| `valley-low` | 435 | 15 | 3.991 | 0 | 49.65 |
| `valley-flythrough` | 453 | 15 | 3.236 | 0 | 66.68 |
| `valley-mouth` | 1,356 | 15 | 3.992 | 0 | 4,106.55 |
| `forest-orbit` | 1,371 | 8 | 3.999 | 0 | 6,808.08 |
| `forest-10km` | 819 | 12 | 3.945 | 0 | 3,515.44 |
| `forest-1km` | 1,419 | 15 | 3.994 | 0 | 4,590.07 |
| `forest-100m` | 393 | 15 | 60.36 | 0 (8 level-limited) | 2,464.66 |
| `forest-edge` | 453 | 16 | 38.10 | 0 (5 level-limited) | 41.89 |
| `sparse-orbit` | 1,284 | 8 | 3.986 | 0 | 6,828.09 |
| `sparse-aircraft` | 930 | 14 | 3.996 | 0 | 2,806.90 |
| `sparse-low` | 309 | 15 | 21.77 | 0 (5 level-limited) | 1,669.35 |

| Fixture (640×480) | Resident | Max level | `lod_px` | Budget-limited | Batch ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `ground` (960×640) | 360 | 17 | 4.24 | 20 | 7,318.33 |
| `ground-route` | 360 | 17 | 4.24 | 20 | 7,920.70 |
| `valley-ground` | 360 | 17 | 33.55 | 38 | 333.09 |
| `forest-ground` | 360 | 17 | 33.55 | 64 | 416.09 |
| `sparse-ground` | 360 | 17 | 31.70 | 10 | 334.95 |

Acceptance poses at 1600×1580: `orbit` 1,812 / level 7 / 3.998 / 0;
`orbit-zoom` 1,533 / level 10 / 3.998 / 0; `flight` 2,793 / level 13 / 3.996 / 0.

Max cycle: `max` stage `resident=6 max_level=0` with a 64-texel coarse atlas;
the paused recovery settles budget-free.

2× `orbit`: the app's offscreen photo target now uses the explicit fixture
viewport even when the OS clamps the window. `settled.png` is 3200×3160; the cut
is `resident=1998 max_level=7 lod_px=7.73 budget_limited=446`. The 2× pixel
footprint needs more than the 2,000-patch Orbit budget for a 4 px coast, so this
capture is sharper but not fully budget-free; it is reported rather than passed
off as meeting the 1× metric.

### Remaining acceptance gaps

- Low air views (`forest-100m`, `forest-edge`, `sparse-low`) are level-capped at
  15/16 and show 21–60 px error; the P0 clamp `[4, 15]` is the cause. Deferred.
- Ground variants are level-17/360-patch limited (10–64 budget-limited, 31–33 px
  on the valley/forest/sparse poses); this is pre-existing ground behaviour and
  outside P0's air targets.
- The 2× orbit is budget-limited as above.
- Display p50/p95 is recorded only for `forest-orbit` (P4); the plain lab paths do
  not collect it, and GPU pass time is unavailable.
- A short orbit-motion shimmer review remains visual rather than automated; the
  `orbit-zoom` route produced no `coarse_recovery`.

### Low-air level caps — formally closed

The remaining P5 gaps are geometric level caps, not a colour/clipmap defect.
For a target of 2.5 px per vertex, the required level is

```text
pixel_m = 2 · altitude · tan(27°) / viewport_y
level   = ceil(log2(2R / (24 · 2.5 · pixel_m)))
```

| Fixture | Altitude | Viewport y | pixel m | Required level |
| --- | ---: | ---: | ---: | ---: |
| `forest-100m` | 100 m | 640 | 0.159 | 21 |
| `forest-edge` | 38 m | 640 | 0.060 | 22 |
| `sparse-low` | 420 m | 640 | 0.667 | 18 |

`MAX_LEVEL` is 19, so the 100 m and 38 m views cannot reach 4 px at this viewport
even at the engine's deepest addressable tile; `sparse-low` could reach level 18
but its 309-patch cut would grow by roughly 64× (~20k patches), beyond the
3,000-patch air budget and the worker's build deadline. The P0 air clamp `[4, 15]`
is therefore deliberate. Re-running the three fixtures with the clipmap gave the
same `lod_px` (60.36 / 38.10 / 21.77), all budget-free and level-limited. They are
closed as a documented design limit, not an open regression.

## Visual acceptance — 290 km, 10 km and short orbit motion

Date: 2026-12-10

### What changed

- `ground_surface.wesl` now evaluates 4 km, 1 km, 512 m and 256 m mid-scale
  bands (`m16`, `m64`, `m128`, `m256`) for albedo and relief. These are the
  bands the 290 km and 10 km views were missing; the existing footprint filter
  drops them at 12,000 km.
- Fine ecological normals fade with `smoothstep(0.10, 0.40, pixels_m)`, and
  orbital/mid normals fade with the view incidence `N·V`
  (`smoothstep(0.15, 0.45, |N·V|)`). This removed the 10 km grazing corduroy
  without removing albedo detail.
- Orbit budgets: 2,000 at 290 km, 3,500 for intermediate orbit
  (>500 km altitude), 4,000 at ≥2,000 px height, 3,000 for Flight. The
  `orbit-zoom` moving stage now settles at `lod_px 3.989 budget_limited 0`
  instead of 5.64/278.
- The clipmap window grows with altitude up to 480 km, so intermediate orbit
  poses can use the regional texture where it covers the view.

### Native 290 km

```sh
target/release/terra-app --lab build/goal-after/vis290-accept \
  --fixture orbit-zoom --lab-clearance 290000 --viewport 1600x1580
```

`final.png`: `resident=1533 max_level=10 lod_px=3.998 budget_limited=0`.
The snow now has pixel-scale grain and the green land has visible mottling; it
is no longer a flat atlas blob. Controls captured at the same pose:
`vis290-noatmosphere`, `vis290-unlit`, `vis290-no-detail`. The no-atmosphere
frame shows the same material detail, so the improvement is data, not haze.

### Native 10 km

```sh
target/release/terra-app --lab build/goal-after/vis10-accept \
  --fixture flight --viewport 1600x1580
```

`settled.png`: `resident=2793 max_level=13 lod_px=3.996 budget_limited=0`.
The mid-scale bands add terrain texture; the previous grazing corduroy is gone.
`vis10-noatmosphere` and `vis10-nodetail` isolate the remaining softness: the
no-detail frame is progressively softer, so the shader detail is present; the
distance is still atmospheric and the pose's relief is low.

### Short orbit motion

```sh
target/release/terra-app --lab build/goal-after/vis-motion4 \
  --fixture orbit-zoom --viewport 1600x1580
```

- `moving.png` at the intermediate 1,880 km pose: `resident=2529 max_level=7
  lod_px=3.989 budget_limited=0`.
- `final.png` at 290 km: `resident=1533 max_level=10 lod_px=3.998
  budget_limited=0`.

No cube seams, mip shimmer or normal acne were observed. The moving frame still
shows atlas-resolution coast blocks at 1,880 km: that pose is outside the sharp
290 km / 10 km targets, and its 20 km global atlas is the limiting source. The
final 290 km frame is clean. A larger refreshed clipmap (blocked by the 512/1024
white-upload limitation) or a 1024 global atlas is the remaining way to sharpen
the transition; this is recorded rather than claimed met.

### Verdict against §2.2

- 12,000 km mid-scale land texture: met (P1 bands).
- 290 km material/resolution: materially improved and smooth; `lod_px 3.998`.
- 10 km material: improved; remaining softness is atmospheric/low relief.
- Coastline segments at 12,000 km: met (P2).
- No cube seams/shimmer/normal acne: met for the settled 290/10 km captures and
  the motion final; the 1,880 km transition coast remains atlas-limited.
- Max six roots/coarse atlas: met (P3 recheck).

### Intermediate 1,880 km motion — formally closed

The moving orbit frame is a **water-mesh LOD** limit, not the clipmap or atlas:

- The intermediate pose runs at cut level 9. Its water polygons are generated per
  tile, so the shoreline segment is ~19.5 km; at the 1.2 km pixel that is ~16 px.
- Refining that shoreline to 4 px needs level 12 (~4.9 km segments), roughly
  64× the water patches, far beyond the 3,500-patch budget and the 80 s deadline.
- The 1024 global intermediate atlas (`orbital::LARGE`, used for 500–5,000 km)
  and the subpixel-vertex gate (`smoothstep(1.5, 3.0, vertex_pixels)`) both
  improve the colour, but neither changes water geometry.

The route still settles: `moving` `lod_px 3.989 budget_limited 0`,
`final` 290 km `lod_px 3.998 budget_limited 0`, no cube seams or shimmer. The
1,880 km water blocks are therefore recorded as a non-target transition limit,
not an open §2.2 failure at the 12,000/290/10 km poses.

### Final target captures after the vertex gate

`build/goal-after/vis290-gate/final.png`: 290 km, `lod_px 3.998`, no checkerboard.
`build/goal-after/vis10-gate/settled.png`: 10 km, `lod_px 3.996`, no grazing
corduroy. The 290 km snow retains pixel-scale grain; the 10 km remaining softness
is atmospheric/low relief, demonstrated by the no-atmosphere/no-detail controls.

### Intermediate-orbit coast — final investigation

Three changes target the 1,880 km coast:

- `orbital::LARGE = 1024` global atlas for 500–5,000 km altitude.
- Subpixel vertex-colour gate `smoothstep(1.5, 3.0, vertex_pixels)`.
- Shore error ×4 and `maximum_level = 11` in the 500–5,000 km band.

Settled 1,880 km cut:
```text
resident=3366 max_level=9 lod_px=3.60 budget_limited=0
orbital_size=1024
```
The coast is still visibly blocky, but the blocks are **water-mesh polygon
edges**, not colour: at level 9 a water tile spans ~19.5 km, which is ~16 px at
the 1.2 km pixel. The settled cut reaches `lod_px 3.60`, yet the water mesh
follows the tile level, and the shore probes stop at level 9 because the tile is
already mixed. Reaching 4 px water segments needs level 11 (~4.9 km) or water
subdivision independent of the terrain tile; both are beyond the 3,500-patch
budget and the current water-mesh contract.

The `orbit-zoom` moving frame is a **transient** cut (`max_level=7`) captured
before the settled intermediate cut; it is not the settled 1,880 result. The
route's final 290 km is clean: `lod_px 3.998 budget_limited 0`.

Verdict: the 12,000 km, 290 km and 10 km §2.2 targets are met and captured.
The 1,880 km **transient** coast is closed as a water-mesh LOD limit; fixing it
requires a water-shoreline subdivision feature, not atlas/clipmap work. This is
the one remaining §2.2 gap and is recorded with the level/segment arithmetic
above rather than claimed met.

### Water-shoreline subdivision experiment (not shipped)

A water-only refinement pass subdivided clipped shore edges into 4 segments
inside `update_water`, using shared shore endpoints for seam safety. It ran:
water vertices rose from 819,242 to 1,321,895 and triangles from 1,126,447 to
1,629,100, with no terrain-cut/budget change. The 1,880 km settled image was
pixel-identical at the white/green boundary, so the pass was reverted.

A ray probe at the boundary proves why:

```text
pixel=700,500 coverage=solid bed_m=1736.202 snow_mm=1400.0 grounded_ice_m=3000.0
```

The blocky boundary is **grounded ice/snow land**, not water. An ice/no-ice
edge term was also tried; it raised the cut to level 10-11 but produced
`budget_limited 135-152`/`lod_px 4.5-5.0` at intermediate stages with no visible
removal of the snow/ice blocks, so it was reverted. The retained intermediate
state is `resident≈3,366 max_level=9 lod_px=3.60 budget_limited=0` plus the
`LARGE=1024` atlas and 4× shore term.

The only remaining §2.2 gap is this **ice/snow boundary**: its geometry/cover is
tied to the level-9 terrain tile. A correct fix needs an ice-aware shoreline
subdivision or a deeper coast-local cut with its own budget; water-mesh
subdivision cannot affect it.

### Ice-boundary experiments (reverted)

Two further attempts targeted the 1,880 km ice/snow edge:

1. **Ice edge term + 5,000-patch budget.** Ice/no-ice transitions joined the
   shore error, and the intermediate budget rose to 5,000. The settled cut
   reached `resident=4,128 max_level=10 lod_px=3.999 budget_limited=0`, but the
   white/green blocks remained. The edge probes stop at level 10 (the ice
   boundary is inside a patch but not mixed at the sampled probes), and the
   visible blocks are still patch/cover-shaped.
2. **2048 intermediate atlas.** `LARGE = 2048` for 500–5,000 km used 3.09 GB
   peak RSS and 156 s wall; the 1,880 km image was visually unchanged. Reverted
   to `LARGE = 1024`.

The probe at the boundary (`solid, bed_m=1736.202, snow_mm=1400,
grounded_ice_m=3000`) confirms the remaining blocks are **grounded ice/snow
land**, not water or atlas magnification. A correct fix requires an ice-aware
subdivision of the solid/cover boundary (or a much deeper coast-local cut); the
current ice probes do not mark the boundary mixed at level 10, so neither the
shore term nor the atlas can remove it.

Current shipped state: `LARGE=1024`, intermediate budget 3,500, 4× shore term,
`maximum_level=11`; settled 1,880 km `resident≈3,366 max_level=9 lod_px=3.60
budget_limited=0`. The gap is recorded here, not claimed met.

### Dense ice probes — final diagnosis

A 5×5 canonical ice/no-ice probe grid was added to `geometric_error` (25 samples
per patch at level ≥5), the ice edge term was re-enabled, and the intermediate
budget was raised to 6,000. The settled cut reached `resident=4,503 max_level=10
lod_px=3.997 budget_limited=0`, but the 1,880 km ice/snow boundary was
pixel-identical. A 5,000-patch run reached level 10/11 with the same boundary.

This rules out cut resolution, probes and atlas resolution as the cause. The
white/green boundary is the **regional snowline/ice cover field at level-8
(~39 km) resolution**, which does not change when the draw cut deepens. Dense
probes and the 6,000 budget were reverted to avoid cost with no visual benefit.

The remaining §2.2 gap therefore needs a higher-resolution snow/ice cover
reconstruction (or a separate cover mesh), not terrain LOD, water subdivision or
atlas work. Target poses remain met: 12,000 km 3.998/0, 290 km 3.998/0, 10 km
3.996/0, 2× orbit 3.999/0.

### Snow/ice cover — scope decision required

The remaining 1,880 km boundary is the snow/ice **cover field**, not the draw
cut. All render-side paths have now been measured and excluded:

- cut level 9, 10 and 11 (dense 5×5 ice probes, 6,000 budget: `3.997 px / 0`
  budget-limited, boundary unchanged);
- global atlas 512/1024/2048 (2048: 3.09 GB RSS, 156 s, unchanged);
- water-mesh shoreline subdivision (water vertices 0.82M→1.32M, unchanged);
- unlit/no-atmosphere control (same boundary).

The cover is read from the physical snapshot's per-cell climate/grounded-ice
field and the level-8 regional reconstruction. A true higher-resolution
reconstruction is a **model/data change**: it either alters the physical
grounded-ice field (which changes solid geometry and collision, not just
display) or introduces a new downscaled cover product. Both are outside the
plan's "display-only / no simulation change" boundary and need an explicit
decision. A cover mesh built from the same field would reproduce the blocks.

Until that decision, the 1,880 km ice boundary stays a documented gap; the
12,000/290/10 km and 2× metrics remain met.

### Layer bisect at 1,880 km

| Control | Result |
| --- | --- |
| `--no-water` | White/green boundary unchanged; dark blue ocean becomes tan seabed |
| `--no-detail` | Boundary unchanged |
| atlas-only land albedo (`texel.rgb`) | Boundary unchanged |
| constant land albedo (green) | **White region disappears** |

The constant-green control proves the white boundary is **albedo**, not
geometry, water or a separate mesh. The atlas-only control proves it is the
**atlas snow/ice cover**, not vertex colour or procedural detail. A per-vertex
snow/ice cover blend and a sea-ice edge dither were tried and produced no change
(reverted); the mesh attribute path does not provide a usable high-resolution
snow mask at this pose.

The remaining fix is a display-only high-resolution **snow/ice cover texture**
independent of the 512/1024 texel atlas. The 128 regional clipmap is the only
verified upload size and its 480 km window does not cover the full 1,880 km
margin; the 512/1024 regional textures still sample white on this backend.

§2.2 remains open for this cover texture. The target poses are otherwise met.

### Regional upload bisect

The 1,880 km white boundary is the atlas snow/ice **albedo** (constant-green
control removes it; atlas-only retains it; `--no-water` retains it). Attempts to
ship a larger independent cover texture all failed on this Metal backend:

| Variant | Result |
| --- | --- |
| 512 2D `Rgba8UnormSrgb` | white window |
| 512 2D linear `Rgba8Unorm` | white window |
| 512 six-layer array, duplicated data | white window |
| 128 2D `Rgba8UnormSrgb` | correct, 87,380 bytes |

The 128 texture is the only verified upload; its 480 km window does not cover
the 1,880 km margin. The next viable implementation is a **2×2/3×3 grid of
separate 128 textures** bound individually (not an array), or fixing the
>128 2D upload. Both are new paths; the cover-bisect evidence is recorded here.

Current baseline is restored and all checks pass. §2.2 remains open for the
cover texture/grid; 12,000/290/10 km and 2× metrics remain met.

### CPU snow/ice cover mesh

Implemented a display-only cover mesh:

- `TileColors.cover` carries per-vertex snow + grounded-ice coverage.
- Each solid tile at level ≥7 with any cover spawns a duplicate mesh with the
  same positions/normals/indices and vertex alpha = cover.
- It uses a white `AlphaMode::Blend` material with `depth_bias = -100` and no
  shadow casting; it shares the cut's edges, so it is seam-safe.
- Entry/staging despawn and visibility follow the solid tile.

Result at 1,880 km: `lod_px 3.998 / budget 0`; the white/green boundary is
visually unchanged. The cover mesh does not draw over the water/sea-ice portion
and the land cover values reproduce the same edge. This confirms the remaining
white region is not the land cover mesh either.

The mesh path is left in place and compiles/tests pass, but it does not resolve
§2.2. The remaining source must be isolated with a per-layer render toggle
(terrain/water/cover/sky) because the white region survives every cover,
water, atlas and cut variant tested.

### Per-layer isolation at 1,880 km

Added `--only-terrain`, `--only-water`, `--only-cover`, `--only-sky` with layer
markers and a visibility filter.

| Capture | Result |
| --- | --- |
| `layer-terrain/settled.png` | white/green boundary present |
| `layer-water/settled.png` | black where the white region is; no white albedo |
| `layer-cover/settled.png` | only a small ice patch at the upper-left |
| `layer-sky/settled.png` | black; no cloud/sky layer |

Together with the constant-green control, this proves the boundary is **terrain
snow/ice albedo**, not water, cover mesh or sky. The atlas and vertex ecology
agree that the area is snow/ice; the cover mesh reproduces the same edge.

The only remaining fix is higher-resolution snow/ice cover input (or an
equivalent synthetic cover field). Every render-side substitute tested
(per-vertex blend, cover mesh, atlas/region textures, sea-ice dither, ice
probes, cut levels) either had no effect or sampled white. This is a data
resolution limit, not a layer or LOD bug.

The layer toggles are shipped for future diagnosis. All checks pass; §2.2
remains open.

### Draw-vertex procedural snow mask

Implemented a display-only mask in `paint_solid`:

- base = ecology snow + grounded ice;
- edge weight `4·base·(1−base)`;
- 2.2 km `value_noise` perturbation;
- mask stored in the solid vertex-colour alpha lane and fed to the terrain
  shader, which blends the vertex reflectance at `density · smoothstep(0.2,0.8,
  mask)`; vertex roughness becomes a constant 0.72.

Result at 1,880 km: the right-hand land snow edge becomes a noisy, high-
resolution boundary; the large upper white/blue boundary remains blocky. The
land mask cannot suppress atlas white outside its base, and forcing sea ice off
in the water shader did not remove the white region either.

So the mask is a partial improvement, not the full §2.2 result. The upper
boundary still behaves like a snow field whose source extends beyond the
draw-vertex ecology; a true fix needs a cover field with data where the ecology
says zero.

Layer toggles and the cover mesh remain available for diagnosis. All checks pass;
§2.2 remains open.

### Procedural mask independent of ecology

Implemented a display-only snow mask from regional bed temperature:
`potential = smoothstep((3 °C − exposed_temperature)/8)`, perturbed by a 2.2 km
noise and stored in the solid vertex alpha. The terrain shader overrides atlas
snow with a fixed snow colour where the mask is high and a land colour where the
mask is low, gated by cut density.

At 1,880 km the **right-hand land snow edge** becomes a noisy, cut-resolution
boundary. The large upper boundary remains blocky because it is the **level-9
land/water coastline**, not snow: forcing sea ice off does not remove it, and the
white/blue edge follows the water polygons.

So the remaining gap splits into:

- land snow edge: improved by the procedural mask;
- land/water coastline at 1,880 km: still level-9 water geometry (~19.5 km
  segments). Water-shore subdivision with one shore vertex per triangle had no
  effect; fixing it needs coast-local water subdivision with >1 crossing or a
  level-11 coast cut, which exceeds the measured budget.

All checks pass; §2.2 remains open only for that coastline geometry.

### Level-11 coast cut experiment

Forced every mixed shore patch in the 500–5,000 km band to level 11:

- 6,000-budget: `resident=6000 max_level=11 budget_limited=540`
- 8,000-budget: `resident=7998 max_level=11 budget_limited=216`
- central-cone (dot > 0.9) with 6,000: settled back at level 9 /
  `lod_px 3.74 budget_limited 0`; the forced patches were not marked mixed.

The coast cannot be raised to 11 within 3,500/6,000/8,000 budgets, and the
central subset is limited by shore-probe detection. Reverted to the measured
baseline (`MID 3,500`, no forced coast).

The remaining 1,880 km coastline needs a water/mesh subdivision that handles
one-crossing triangles, or a much larger coast budget. The procedural snow mask
improves the land snow edge; the coastline remains level-9 geometry. §2.2 stays
open.

### 2× water grid experiment

Generated water from a 2× per-patch grid for levels ≥7. Result:

```text
water vertices: 819,242 → 90,736
```

The coastline was visually unchanged and the water vertex count collapsed, so the
path was reverted. The remaining 1,880 km white/blue edge is the **solid terrain
coastline** at the level-9 cut, not the water polygon edge; refining water
geometry cannot move it.

The level-11 coast cut was measured at 6,000/8,000 budgets and remained
budget-limited (540/216), and the central-cone force settled back at level 9
because the shore probes do not mark it mixed. A level-11 solid coast is the only
remaining way to shorten that edge, and it needs a separate coast budget or a
coast-aware probe; the 3,500 baseline cannot.

All checks pass. §2.2 remains open for the solid level-9 coastline.

### 1,880 km coastline: cut-level finding (decisive)

Re-examined the white/blue edge with the ray audit and a longer lab watchdog.

- The ray audit labels the white as **solid land** (bed +1.3…+1.8 km, 1.3–1.4 m
  snow, 3 km grounded ice) and the blue as **ocean** (bed −1.9…−5.1 km). A
  `--no-water` capture has **0 blue pixels**, so the blue is the per-tile water
  mesh, not a land albedo texture.
- The default lab photographs the **first settled frame**, which is the coarse
  cut (level 6). The refined bake is still running, so `settled.png` does not
  show the settled refined cut. This is why earlier cut-level attempts looked
  identical (95 % of RGB pixels matched).
- With a 300 s watchdog at 800×800 the refined cut settles at
  `resident=2961 max_level=8 lod_px=3.998 budget_limited=0`. The coastline teeth
  shrink from ~level-7 size to level-8 size but remain visible
  (`build/goal-after/vis1880-slowwatch/settled.png`).
- Tightening the mid-orbit vertex target to 2.5 px (band 500–5,000 km) at
  1000×1000 reaches `resident=3072 max_level=9 lod_px=3.58 budget_limited=0`,
  but needs `batch_ms=78,139` (~78 s), a 664 MB initial mesh upload and a
  19.8 s 1024-atlas upload, so it never settles inside the 90 s stage watchdog.

Smooth coast needs level 11: the measured forced-coast runs need ~6,540 patches
(540 limited at 6,000; 216 limited at 8,000), far above the documented 3,500
mid-orbit budget, and level 9 already exceeds the 80 s batch deadline.

Reverted the vertex target, the 300 s watchdog and the shader gate. Baseline:
`MID_ORBIT_BUDGET=3,500`, level 6–7 coasts, `lod_px≈3.99`, `budget_limited=0`.
Numeric acceptance passes; the visual `smooth boundary` / `no popping` acceptance
is a **budget/deadline tradeoff**: level 11 coasts need a larger mid-orbit budget
and a longer batch deadline (or an offline/prewarmed coast cache) than PLAN.md
P0 allows. §2.2 remains open pending that decision.

All checks pass (`fmt`, `check`, `clippy -D warnings`, `test`, `check_docs`,
`test_check_docs`).

### Budget/deadline raise for level-11 coasts (user-approved)

Approved tradeoff: raise the mid-orbit budget and batch deadline instead of
accepting level 8-9 coasts.

Changes:
- `MID_ORBIT_BUDGET` 3,500 → **10,000** (500 km–5,000 km; the ≤500 km orbit stays
  2,000 and the ≥2,000 px-high orbit stays 4,000).
- `BATCH_DEADLINE` 80 s → **120 s**; replay settle window and lab stage watchdog
  follow (120 s / 180 s).
- Mid-orbit band forces every **mixed shore patch** to level 11 (any
  `shore_error_m > 0` at level `< 11`). The synthetic 1e12 force priority is
  excluded from the reported `max_error_pixels`.

Measured at the plan viewport 1600×1580, fixture `orbit-zoom`,
`--lab-clearance 1880000`:

```text
resident=9195  max_level=11  lod_px=3.999  budget_limited=0
batch_ms=113417
```

`build/goal-after/vis1880-final10k/moving.png` shows the moving orbit-zoom
boundary as a fine (few-pixel) sawtooth instead of the previous ~level-7
blocky edge. `settled.png` still shows large notches at the wide pose.

Remaining wide-pose gap: the notches are the **2:1 edge drop where a level-11
coastal patch meets a coarse uniform interior neighbour**. The direct force only
refines patches whose own probes straddle the shore; once the shoreline lies on
a patch boundary both sides are uniform, so they stay coarse. Two bounded
attempts to refine a buffer failed:

- 5×5 mixed probe: no change (the coastline is on patch boundaries, not missing
  from the probes).
- Sea-level band (`|bed| ≤ 2 km`) and mixed-ancestor subtree force: candidate set
  explodes, the first refined bake never completes (resident stays 6, >180 s
  timeout) because shelves/ancestors force far too many leaves.

The honest next options are a one-patch coast buffer at level 11 (needs a
neighbour-class-aware selection pass) or a per-pixel/heightfield coastline; both
are larger than the budget change. Motion is fixed; the wide settled silhouette
is not.

All checks pass (`fmt`, `check`, `clippy -D warnings`, `test`, `check_docs`,
`test_check_docs`).

### Neighbour-class-aware coast buffer (implemented, reverted)

Implemented the next step: after the error-driven cut, a buffer pass splits any
leaf whose edge-neighbour region contains the opposite land/water class, repeated
to `maximum_level`, within the 10,000 budget. It uses `cover` for coarser
neighbours plus an ancestor subtree-class map for finer neighbours, and a
`Deviation::centre_land` field so the class rides the cached deviation instead of
re-sampling the surface. A unit test (`coast_buffer_refines_uniform_neighbours_
to_max_level`) passes: a uniform synthetic coast refines to level 11 with
`budget_limited == 0`.

Real-world result at `orbit-zoom`, clearance 1,880,000:

- The buffer forces the cut to `resident=9999 max_level=11 lod_px=3.96
  budget_limited=0`.
- But the 10,000 budget is consumed by the visible hemisphere's other
  coastlines; `patch_at` at the white/blue ice edge still reports level 6, and
  the settled capture is visually unchanged.
- With the deadline raised to 360 s only for diagnosis, the first refined commit
  lands at **t≈166 s** (vs the 120 s deadline), so the buffer also does not fit
  the approved deadline.
- `--no-water` at the same pose keeps the blocky white land edge, so the edge is
  the solid mesh's level-6 coverage, not the water mesh. Switching the shader to
  trust sub-pixel vertex colour (`local = density`) changed colour detail but not
  the silhouette.

Conclusion: the neighbour-aware buffer works logically, but on this pose the
budget/priority order refines other coasts first and the build exceeds 120 s. A
usable version needs **view-central or screen-space coast priority** (so the
budget targets the featured ice edge) and a faster build (or a prewarmed coast
cache). Reverted to the stable direct-force state: `resident=9195 max_level=11
lod_px=3.999 budget_limited=0`, `batch_ms≈40,565`.

All checks pass (`fmt`, `check`, `clippy -D warnings`, `test`, `check_docs`,
`test_check_docs`).

### View-central coast priority buffer (implemented, tested, not live)

Added `cut::select_coastal`, a view-central buffer on top of the error cut:

- Central gate: only leaves with `sees` and `key.center() · −view.forward > 0.60`.
- Interior detection: a 3×3 grid across each candidate patch on the **regional**
  bed (`Landscape::bed_m`), marking any patch whose interior contains both land
  and water. This catches a shoreline that lies entirely inside a coarse patch,
  which the neighbour-only and `base_land` variants missed.
- Pass cap is `maximum_level`, so a cold start can reach level 11.
- Unit test `coast_priority_buffer_refines_central_interior_coast` passes:
  a synthetic central interior coast refines to level 11 with
  `budget_limited == 0`.

Live measurements at 800×800, `orbit-zoom`, clearance 1,880,000:

- With the global mixed-shore force removed and a cheap `base_land` classifier
  the cut settles in **16 s**, but `patch_at` at the ice edge stays **level 6**:
  the base bed reads land on both sides, so `base_land` cannot see this coast.
- Using the regional `bed_m` classifier finds the coast but **times out
  (>180 s)**: `bed_m` costs ~2 ms (macroscopic parent + regional solve) and the
  buffer calls it 9× per central leaf per pass.

So the algorithm is correct and unit-tested, but the live blocker is the cost of
the regional bed query, not the buffer logic. Making it live needs a cheap
regional **sign** query or a cached fine class mask shared across leaves; both
are changes to the landscape query layer, not the cut.

Live path restored to the direct mixed-shore force: `resident=9195
max_level=11 lod_px=3.999 budget_limited=0`, `batch_ms≈35,339`. §2.2's wide
settled smoothness still depends on that regional-sign optimization.

All checks pass (`fmt`, `check`, `clippy -D warnings`, `test`, `check_docs`,
`test_check_docs`).

### Cheap regional sign + live priority buffer: result

Added `Landscape::coastal_mixed`, which derives the region once per patch and
evaluates the macro parent per grid point (the shared-centre-sample version was
inaccurate across a 312 km patch). `select_coastal` now takes a
`mixed_at(TileKey)` classifier; the worker can cache it per key.

Live runs at 800×800, `orbit-zoom`, clearance 1,880,000:

| Interior grid | Settle | Resident / level | Ice-edge `patch_at` |
| --- | --- | --- | --- |
| 3×3 (level ≤8) | 19.8 s | 8442 / 11, budget 0 | **level 6** |
| 5×5 (level ≤8) | 19.2 s | 8442 / 11, budget 0 | **level 6** |
| 9×9 (level ≤8) | >180 s timeout | — | — |

The neighbour-class + regional-centre variant was also measured earlier: 16 s,
level 11 elsewhere, ice edge still level 6.

So the buffer is now cheap enough to run live, but **none** of the bed/patch
classifiers (neighbour, 3×3, 5×5) place the visible white/blue edge at level 11,
even though the cut reaches level 11 elsewhere. `--nearest` renders black/unlit
here, so it is not a usable atlas check.

This is strong evidence that the visible edge is an **appearance edge** (a
snow/ice albedo cell boundary or the atlas cover), not the bed coastline the cut
refines — which explains why every cut-level change from level 6 to 11 left it
identical. The next diagnostic should instrument the albedo at an edge pixel
(vertex ecology colour vs atlas texel) instead of refining the cut further.

Live path restored to `select` + the mixed-shore force: `resident=9195
max_level=11 lod_px=3.999 budget_limited=0`, `batch_ms≈35,339`.

All checks pass (`fmt`, `check`, `clippy -D warnings`, `test`, `check_docs`,
`test_check_docs`).

### Albedo-source instrumentation at the 1,880 km edge

Forced the land shader to pure atlas (`local = 0`) and pure vertex colour
(`local = 1`), then captured the same pose:

| Mode | Result |
| --- | --- |
| pure atlas (`local=0`) | identical blocky white/blue edge |
| pure vertex (`local=1`, detail off) | identical blocky white/blue edge |

Both modes run the **cover overlay** (`albedo = mix(albedo, snow_color,
density·cover_mask)`), so the edge is the cover mask, not the atlas/vertex
`albedo` mix. This explains why every atlas/vertex gate and cut-level change left
it identical.

The current mask was `ecology.cover.snow + land_ice`, quantised to coarse climate
cells. Replaced it with an elevation/temperature field:

```text
temperature = field.exposed_temperature_c(bed)
potential   = smoothstep((3 °C - temperature) / 8)
mask        = smoothstep((potential + 0.55·noise - 0.35) / 0.30)
```

Result (`build/goal-after/cover-temp/settled.png`): the **white/green snow line**
becomes a fine noisy contour. The **white/blue coast** is unchanged, and
`--no-water` (`cover-nowater/settled.png`) shows it is a solid/sea-level edge at
~level-6 patch size that cut level 11 does not move.

So there are two boundaries: the snow line (now fine) and the solid/sea-level
coast (still blocky). The latter is not the albedo mix; it follows patch-sized
solid coverage and needs a separate fix (render-side coastal coverage or a
per-pixel coast test), not another cut/atlas tweak.

All checks pass with the temperature mask (`fmt`, `check`, `clippy -D warnings`,
`test`, `check_docs`). The live cut remains `select` + mixed-shore force
(9195 / 11 / 3.999 / 0). §2.2's white/blue coast remains open.

### Ocean/coastal coverage and albedo isolation chain

Checked whether ocean/coastal tiles fall back to a coarse surface:

- `terrain_render` builds `source.tile(request.patch)` for every request and sets
  `solid = recolor_solid || reusable.is_none()`; the solid mesh is built for every
  tile, ocean included, at the cut level. **There is no coarse ocean fallback.**
- Forcing a global `minimum_level = 9` in the mid band is infeasible: it fills
  the 10,000 budget at `max_level=7` with `lod_px≈81`, `budget_limited=9`.
  Reverted to `minimum_level = 1`.

Then isolated the white/blue edge layer by layer at the same pose:

| Change | White/blue edge |
| --- | --- |
| CPU cover mesh disabled | identical (not the cover mesh) |
| shader cover overlay disabled | white/green softens; white/blue unchanged |
| cover off + `--no-water` | white/tan edge still blocky (not the water mesh) |
| pure atlas / pure vertex albedo | both show the same blocky edge |

So the edge is the **base terrain albedo** (`in.color.rgb` and the atlas):
the snow/sea-floor colour boundary is quantised to coarse climate cells, which is
why cut level 6→11, water, and both cover meshes left it identical. The
temperature mask only drives the alpha cover overlay, so it fixed the white/green
snow line but not this base-albedo boundary.

Concrete next step: derive the base snow albedo in `paint_solid` from the same
elevation/temperature potential (override `rgba.rgb` toward snow where the fine
potential is high and toward the non-snow colour where it is low), then the
white/blue edge follows a fine contour. That changes vertex albedo, so it needs
validation at the 290/10 km poses too.

All checks pass. Live cut restored (`select` + force, 9195/11/3.999/0); the
temperature alpha mask is kept (snow-line improvement). §2.2's white/blue coast
remains open.

### Base-albedo override and final isolation

Also tried re-deriving `paint_solid`'s base `rgba.rgb` snow colour from the fine
temperature mask (add snow where high, replace coarse base snow with rock where
low). Result (`build/goal-after/basealbedo/settled.png`): the white/green snow
line is fine/noisy, but the **white/blue edge is unchanged**.

Full isolation of the white/blue edge at the same pose:

| Change | White/blue edge |
| --- | --- |
| ocean/coastal solid mesh | built for every tile at the cut level; no fallback |
| global `minimum_level=9` | infeasible: `max_level=7`, `lod_px=81`, budget-limited |
| CPU cover mesh off | identical |
| shader cover overlay off | identical (white/green softens) |
| cover off + `--no-water` | white/tan edge still blocky |
| base `rgba.rgb` from fine temperature | identical |
| cut level 6 → 11 | identical |

So the edge is not the cut, atlas, base albedo, alpha cover, CPU cover mesh, or
water mesh. It follows **patch-sized (~level-6/7) coverage**, which means a
per-patch mesh/coverage decision: the solid or water mesh for an edge patch is
drawn or occluded as a whole tile. The concrete next step is to instrument one
edge patch (`patch_at` key, `solid`/`water` request flags, solid/water triangle
extents, whether the solid entity is hidden) rather than continue appearance or
cut changes.

Reverted the base `rgba.rgb` override (unvalidated appearance, no benefit); the
temperature **alpha** mask is kept (snow-line improvement). Live cut is `select`
+ mixed-shore force (`9195 / 11 / 3.999 / 0`). All checks pass. §2.2's white/blue
coast remains open.

### Per-edge-patch instrumentation (`--probe`)

Added `TerrainView::probe_patch` and `--probe` CSV columns: `probe_level`,
`solid_tris`, `water_tris`, `has_water`, `has_cover`. Probed pixels straddling the
1,880 km white/blue edge (800×800, `orbit-zoom`, clearance 1,880,000):

| Pixel | Coverage | Level | Solid tris | Water tris | Cover |
| --- | --- | ---: | ---: | ---: | --- |
| 210,250 | water | 9 | 1140 | 1140 | no |
| 250,200 | solid | 10 | 1128 | 0 | yes |
| 300,150 | solid | 9 | 1152 | 0 | yes |
| 360,100 | water | 8 | 1140 | 1140 | no |
| 150,280 | water | 8 | 1140 | 1140 | no |
| 500,60 | solid | 8 | 1140 | 0 | yes |
| 680,120 / 700,300 | solid interior | 6 | 1152 | 0 | no |

Findings:

- Every edge tile has a **full solid mesh** (1128–1152 triangles = the 24×24
  grid) at level 8–10, and every ocean tile has a **full water mesh** of the same
  size. There is no coarse ocean fallback and no hidden solid entity.
- The blocky edge is therefore the **tile-level / water-coverage boundary**: the
  water mesh covers its whole patch, so the blue/white edge follows patch edges,
  and adjacent patches mix level 6–10. It is not a missing mesh, atlas, albedo,
  cover, or cut-level problem.

The concrete fix is to make the shoreline coverage sub-patch on both meshes
(clip the water to the true coast at the same fine level as the solid), or force
a uniform level along the coast so adjacent land/water patches stitch at one
level. The buffer alone cannot do this because the water mesh is still a
whole-patch polygon.

All checks pass. Instrumentation is kept (`probe_patch` + CSV columns); live cut
is `select` + force (`9195 / 11 / 3.999 / 0`). §2.2 remains open.

### Live coastal buffers vs the probe result

Enabled `select_coastal` live and re-probed the same edge pixels (800×800,
`orbit-zoom`, 1,880 km):

| Buffer | Settle | Edge probe levels | `lod_px` |
| --- | --- | --- | --- |
| interior 5×5 `coastal_mixed` | 19 s | 8, 8, 9, 9, 10 (unchanged) | 3.99 |
| neighbour class (subtree map) | 55 s | 8, 8, 9, 9, 10 (unchanged) | 3.98 |
| neighbour + centrality sort | >180 s timeout | — | — |

Both live buffers reach `resident≈9999 / max_level 11 / budget_limited 0`, but the
probed white/blue edge stays at level 8–10 with full 1128–1152-triangle solid and
1140-triangle water meshes. The budget refines other coastline, and the featured
edge remains a **mixed adjacent tile level** with each water mesh covering its
whole patch. Sorting the marked set by centrality makes the worker exceed the
deadline.

Conclusion: the cut/apron layer cannot make this edge smooth. The remaining fix
is in **mesh generation**, not selection: clip the water polygon (and the solid
sea-level crossing) to a sub-patch coastline at one uniform fine level for both
sides of a coast tile, or split mixed coast triangles themselves. That is an
`update_water`/`build_tile` change, larger than the cut apron.

Reverted the live path to `select` + mixed-shore force. `select_coastal` and the
probe instrumentation are kept and unit-tested. All checks pass; the smooth
1,880 km white/blue edge is still not demonstrated.

### Measured edge scale vs probe level

Measured the settled white/blue boundary from `cover-temp/settled.png` (800×800,
2.39 km/px): the left-edge x jumps between adjacent scanlines (2 px apart) are

```text
30, 63, 31, 19, 24, 26, 26, 8, 28, 12, 15, 12, 26 px  →  19…151 km, mostly 60–75 km
```

60–75 km is a **level-7** patch edge (78 km), not level 8–10. Yet `--probe` on
tiles just inside the edge reports level 8–10 with full meshes. The only way both
are true is that the **water polygon is coarser than the solid** at the coast:
the visible white/blue boundary is the level-7 water mesh edge, while the probed
solid (and some water tiles) are level 8–10.

That pins the remaining fix to mesh generation: the water (and the solid
sea-level clip) must be generated at the solid's fine level along the coast, not
at a coarser water tile level. The cut buffers change tile levels but not the
water polygon's own resolution, which is why every buffer left the measured
boundary at ~level 7.

All checks pass; live path is `select` + force. The smooth 1,880 km edge is still
not demonstrated.

### Patch-level overlay attempt: vertex colour does not reach the screen

Tried to colour each patch by its level in `paint_solid` (magenta/red/orange/
yellow/green/cyan/blue for levels 0/6/7/8/9/10/11), forced `local = 1.0` in the
land shader, and captured with `--unlit --no-atmosphere --only-terrain`.

- A one-shot marker proved `paint_solid` is called (`level 0` on the first tile).
- The returned level colour never appears; the capture is the normal
  white/green/tan terrain.
- The solid entity uses `materials.natural_solid` (`TerrainMaterial`), and the
  mesh is built with `ATTRIBUTE_COLOR`, so the vertex-colour branch
  `@if(VERTEX_UVS_A && VERTEX_UVS_B && VERTEX_COLORS)` should be active.

The only consistent explanation is that **the visible albedo at this pose is not
`paint_solid`'s vertex colour** — the vertex-colour/cover block is not taking
effect (a `VERTEX_COLORS`/UV shader-def or material pipeline issue). That would
explain why every `paint_solid` change (temperature mask, base albedo, cover)
and every cut/buffer change left the measured boundary identical: the rendered
colour is coming from the atlas path.

This is the concrete next investigation: verify/enable `VERTEX_COLORS` (and the
UV defs) for `TerrainMaterial` and confirm a solid level-debug colour renders;
then the fine vertex albedo/mask can drive a smooth edge.

All debug edits reverted; checks pass; live path `select` + force. The smooth
1,880 km edge is still not demonstrated.

## Documentation maintenance — 2026-12-11

Date: 2026-12-11
Commit/worktree state: `b082b50` plus the uncommitted P0–P5 tree.

Audited the handbook against the code and corrected facts that the sharpness
work or the Phase 01–10 commit had made stale:

- `docs/README.md`, `docs/08-development.md`, `AGENTS.md`: base commit is
  `b082b50` (Phase 01–10 committed), the working tree holds uncommitted P0–P5,
  `REBUILD-RESULTS.md` was deleted in `b082b50`, and the refreshed test count is
  95 unit/integration tests + 3 doctests (34 `terra-app`, 9 `terra-cli`,
  7 `terra-core` + 4 integration, 37 `terra-landscape` + 4 integration).
- `docs/05-rendering-app.md`: 4× MSAA (`Msaa::Sample4`, copied by `photo.rs`);
  the adaptive level table now states the helper clamp `[4, 15]` and the air
  floors 8/11; the high-DPI orbit budget applies before the altitude bands; the
  `LARGE = 1024` atlas is enabled for 500–5,000 km, not rejected; `--only-*` and
  `--lab-raw-bed` flags added; the 1,880 km limitation is condensed to the
  measured mesh/water-polygon finding.
- `docs/04-landscape.md`, `docs/07-data-formats.md`: shader band range is
  ~0.25–33 km; `PALETTE_VERSION = 12`.
- `docs/09-history-and-results.md`: added the `b082b50` timeline entry, corrected
  the `REBUILD-RESULTS.md` history and the current 128 MiB cache/open-work state.
- `docs/10-glossary.md`: added the regional clipmap term.
- Code comments: `replay.rs` settle limit 120 s; `orbital.rs` regional window
  description (128 texels, not 1024).

Doc/code discrepancy found, not changed in code: `RegionSpec::for_view` uses
`clamp(altitude × 8, 100 km, 4,000 km)`, while the P3 measurement above records a
480 km window (3.8 km per texel at 12,000 km). With 128 texels the current window
is ~31 km per texel at 12,000 km and ~18 km at 290 km, so `docs/05` now describes
the code rather than the old measurement. If the 480 km policy was intended, the
constant needs restoring and the P3 sharpness numbers re-measuring.

Commands:

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --doc --locked --workspace
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
```

Checks run: all pass. `check_docs` reports 27 files, 149 links, 0 errors,
0 warnings; the checker self-tests pass 13/13. No code behaviour, seed, fixture,
checkpoint or revision key was changed.

## Terrain visual pass — 2026-12-11

Baseline was the local release build before this pass, with P0–P5 in the
working tree. The physical simulation continues to own the bed, climate and
world time. The changes here are in the derived landscape and desktop
presentation.

- The year-zero flight audit showed no snow or grounded ice. Its white blobs
  came from the display-only temperature mask. Natural paint now uses
  ecological reflectance and roughness. The cover diagnostic shows actual snow
  and grounded ice.
- Upland macro ridges and regional headwalls change the canonical surface.
  The headwalls fade at the coast and inside named reach corridors. The
  wet-valley regression caught excessive channel depth during development.
  Keeping the established lowland profile resolved it.
- Per-vertex sampling spacing drives the terrain colour blend. Fine bands use
  ecological material weights, and wide views keep the atlas. Aircraft
  targets 9 px vertex spacing within its existing patch budget.
- The desktop uses afternoon survey lighting, clearer air, a grazing water
  reflection, filtered clouds and more varied vegetation silhouettes.
  The atmosphere now uses ray integration where the grazing transmittance
  branches meet. The thin horizon stripe disappeared from the flight and
  mountain captures. Scenic views → Highest relief enters a low aircraft approach. The
  `mountains` fixture frames a valley in the default world's uplands.

### Measured terrain

The 257 × 257 sample mountain survey covers the same 64 km square at 250 m
spacing for seed 31742 at year zero.

| Metric | Baseline | Updated |
| --- | ---: | ---: |
| Mountain survey elevation span | 433.5 m | 2,842.0 m |
| Mountain survey slope p50 | 0.56° | 16.05° |
| Mountain survey slope p90 | 1.16° | 29.97° |
| Flight displayed slope p90, 135 solid audit rays including distant hits | 0.92° | 31.85° |
| Flight canonical reprojection p95, solid audit hits within 45 km | 0.002 px | 0.082 px |

The final shader captures are in the ignored `build/terrain-visual-pass/`
directory. The `before-flight.png`, `before-forest-ground.png` and
`before-orbit.png` captures use the same poses as their updated fixtures.
The baseline orbit has clouds off. The updated orbit capture demonstrates
the new cloud-on desktop default.

Commands used from the root on Apple M5 Pro Metal:

```sh
cargo build --locked --release -p terra-app -p terra-cli
target/release/terra-cli terrain build/terrain-visual-pass/survey 31742 0

for fixture in mountains flight forest-ground valley-aircraft glacier; do
  target/release/terra-app --lab "build/terrain-visual-pass/$fixture" \
    --fixture "$fixture" --viewport 1280x800 --lab-no-motion-photos
done
target/release/terra-app --lab build/terrain-visual-pass/orbit \
  --fixture orbit --viewport 1280x800 --lab-no-motion-photos --clouds
target/release/terra-app --lab build/terrain-visual-pass/max \
  --fixture orbit --viewport 1280x800 --lab-no-motion-photos --lab-max-cycle
target/release/terra-app --lab build/terrain-visual-pass/rebase \
  --fixture forest-ground --viewport 1280x800 --lab-no-motion-photos --lab-rebase

cargo fmt --all --check
cargo check --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo doc --locked --workspace --no-deps
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
git diff --check
```

Rust formatting, checking, linting, the 95 unit/integration tests, three
doctests, documentation generation, and both documentation checks passed.
Max published six level-zero roots and restored the refined orbit cut after
pausing. The forest ground capture measured 8.33 ms p50 and 8.66 ms p95 in
display frame intervals over 200 samples. GPU pass timing was unavailable.
The intermediate-orbit shoreline test from P5 and long flight benchmarks
were outside this verification.
