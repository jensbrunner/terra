# 08 — Development guide

## 1. Prerequisites

- Rust **1.99.0** (pinned by `rust-toolchain.toml`) with `rustfmt` and `clippy`.
- A working GPU for the desktop app. Terra has been validated on macOS/Metal;
  Linux and Windows are compile-checked.
- On macOS, run outside a graphics sandbox if Metal is hidden.
- Optional: Kotlin/JDK only for regenerating legacy fixtures or DEM comparison;
  not needed to build Terra.

The workspace pins dependencies in `Cargo.lock`; always use `--locked` for
verification.

## 2. Standard commands

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

Run the desktop:

```sh
cargo run --locked --release -p terra-app
```

Run the CLI:

```sh
cargo run --locked --release -p terra-cli -- simulate --seed 31742 --frequency 35 --years 1000000
```

A debug desktop build is allowed, but `terra-core` and `terra-landscape` are
compiled at `opt-level = 3` in the dev profile so simulation and terrain remain
usable. Release is the reference for performance.

## 3. Verified baseline for this documentation

The current baseline, verified on **11 December 2026** from the working tree
based on `b082b50`:

| Check | Result |
| --- | --- |
| `cargo fmt --all --check` | passed |
| `cargo check --locked --workspace` | passed |
| `cargo test --locked --workspace` | **95 unit/integration tests + 3 doc-tests, 0 failed** |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | passed |

Test breakdown:

| Crate | Tests |
| --- | ---: |
| `terra-app` | 34 |
| `terra-core` | 7 unit + 4 integration |
| `terra-landscape` | 37 unit + 4 integration |
| `terra-cli` | 9 |
| doc-tests | 3 |

Logs from the earlier 10 December baseline remain in `build/docs-verify/`; the
counts above come from a fresh 11 December run. CI runs a subset as described in
[CLI and tools](06-cli-and-tools.md#5-continuous-integration).

## 4. Where to make a change

| Change | Start here | Also inspect |
| --- | --- | --- |
| Plate motion, crust, erosion | `crates/terra-core/src/tectonics/` | `tests/fixtures/legacy`, climate runoff |
| Temperature, wind, rain, ice | `crates/terra-core/src/climate/` | heat/air/water tests, `ClimateCell` consumers |
| Initial continents | `crates/terra-core/src/terrain.rs` | legacy fixtures, `TerrainSettings` |
| Drainage / lakes | `crates/terra-core/src/hydrology*` | `climate/water.rs`, basin tests |
| Save format | `crates/terra-core/src/checkpoint.rs` | restore validation, versioning |
| Macro landforms | `crates/terra-landscape/src/macro_*` | shared-edge and shoreline tests |
| Regional erosion / rivers | `crates/terra-landscape/src/regional.rs` | `phase07_water` example |
| Canonical bed/water/ground | `crates/terra-landscape/src/surface.rs` | pick/collision/placement call sites |
| Land cover / palette | `ecology.rs`, `appearance.rs`, `fields.rs` | revision keys, atlas bake |
| LOD/stitching | `cut.rs`, `address.rs` | `surface::tile`, terrain worker |
| Terrain streaming | `crates/terra-app/src/terrain_render.rs` | `TerrainView`, diagnostics |
| Materials/shader | `material.rs`, `ground_surface.wesl` | atlas layers, cover UVs |
| Lighting/atmosphere | `lighting.rs`, `sky_composite.wesl` | sun modes, cascades |
| Clouds | `clouds.rs`, `clouds.wesl` | weather sampling, Max behaviour |
| Vegetation | `vegetation.rs`, `vegetation/mesh.rs` | ecology/rooting, collision |
| UI/inspection | `ui.rs` | `TerrainView` queries |
| Camera/controls | `camera.rs` | `terrain_view`, origin rebasing |
| Captures/replays | `photo.rs`, `replay.rs`, `lab.rs` | lab fixtures, `build/` captures |
| CLI | `crates/terra-cli/src/` (`arguments.rs`, `csv.rs`) | fixtures, survey format |

## 5. Rules of the codebase

1. **Do not move authoritative physics into the renderer.** If the CLI does not
   see it, it is presentation.
2. **Keep one canonical geography.** Geometry, water, collision, picking and
   plant placement must call the same `Landscape` queries.
3. **Respect revision lifetimes.** A new dependency must either be added to the
   correct key or explicitly be allowed to lag. Never relabel old geometry with
   a newer snapshot time.
4. **Preserve determinism.** Seeded RNG draw order, cube sample order and shared
   edge anchors are contracts. Adding an RNG draw changes worlds and fixtures.
5. **Do not let mesh triangles define natural boundaries.** Use continuous fields
   and the cube-sphere atlas.
6. **Keep Max usable.** Any new high-resolution feature needs a cheap coherent
   fallback or a documented suspension.
7. **Measure before and after.** Use matched seeds, ages, poses, resolution and
   quality. Report display frame deltas separately from CPU/GPU pass time.
8. **Update docs and results together.** A contract change belongs in
   `docs/` and the active plan's results file with the commands actually run.

## 6. Testing strategy

### Unit and integration tests

- `terra-core`: legacy parity for mesh, terrain, tectonics, climate, drainage,
  snapshots, checkpoint round-trip and time arithmetic.
- `terra-landscape`: shared cube edges, nested levels, shoreline sign,
  deterministic macro terrain, regional cache eviction, water/lake clipping,
  canonical ground vs drawn mesh, revision independence, ecology fractions.
- `terra-app`: worker generation/load, lighting modes, vegetation collision,
  shader/material invariants, origin/rebase behaviour.
- `terra-cli`: no unit tests; its behaviour is covered by examples, fixtures and
  CI compilation.

Run one crate while iterating:

```sh
cargo test --locked -p terra-core
cargo test --locked -p terra-landscape
cargo test --locked -p terra-app
```

Run one test:

```sh
cargo test --locked -p terra-landscape macro_terrain -- --nocapture
```

### Visual checks are not unit tests

A passing suite does not prove the planet is beautiful. Visual work needs fixed
captures:

```sh
cargo run --locked --release -p terra-app -- --check-gpu \
  --diagnostic-maximized --lab build/review \
  --fixture valley-low --physical-light
```

Then inspect `settled.png`, crops, `events.log`, ray CSVs and the terrain
diagnostic. Compare against the previous release at the same pose and viewport.

### Performance checks

- Paired warmed headless run:
  `--seed 31742 --frequency 35 --warmup-years 20000000 --years 60000000`.
- Live Max: `--benchmark-window flight|orbit`, repeated, alternating order.
- Flight route: `--flight-replay build/terra-flight`.
- Publication stress: `--stress-publication`.

Report median and range over repeated runs. Distinguish:

- display frame interval (wall-clock main-world delta);
- opaque CPU command recording;
- GPU pass duration (often unavailable on the tested Metal device);
- simulation Myr/s (a workload rate, not a frame rate);
- peak RSS (process memory, includes startup).

Investigate a >5 % slowdown and justify >10 %. The documented engineering floor
is roughly 3–4 Myr/s for comparable physical workload; it is not a universal
promise.

## 7. Debugging playbook

### “The terrain is dark or black”

Check in this order: unlit colour (`--unlit`), geometric normals
(`--orbital-directions` / normal overlay), then lighting/atmosphere. Phase 01
found a coarse-normal artifact and a separate glacier material-normal artifact.
Use the atlas layers and capture CSVs to separate cause from symptom.

### “Water exists in queries but not on screen”

Run the `phase07_water` example and compare canonical vs drawn water at levels
9–12. Phase 07 fixed this with reach-aware sampling; a regression usually means
the tile’s channel refinement or water clipping is not following the canonical
reach.

### “The world changed when I only changed weather”

Check `Revisions::of`: a snow/cover/wind change should alter `AppearanceKey`
only. If solid or water keys change, inspect the hashes and quantization. The
revision test `flat_fixed_bed_resources_follow_their_own_dependencies` is the
model.

### “The globe looks painted at high zoom”

The physical mesh is 24,500 cells by default. Ensure you are looking at the
macro/regional reconstruction and the orbital atlas, not the raw bed, and that
the atlas size is `REFINED` (512) or `LARGE` (1024), not the 64-texel Max atlas.

### “Ground mode never becomes ready”

Ground needs an active patch at level ≥ 16 under the camera. Check the terrain
diagnostic (`resident`, `max_level`, `pending`) and wait for refinement. At Max,
ground refinement is intentionally suspended.

### “Shadows swim when I move”

Verify cascade anchoring is active (`lighting::anchor_cascades`) and the origin
changed with the camera. The anchored texel test is a regression guard.

### “Metal adapter not found”

The macOS sandbox can hide the GPU. Run from a native terminal. `--check-gpu`
must pass before trusting capture or benchmark results.

### Build lock / stale artifacts

Cargo may wait on a lock if another build is running. A clean rebuild is
expensive; first check for a concurrent `cargo` process. Do not delete `target/`
unless you need to diagnose a corrupted build.

## 8. Captures and reproducibility

- Fix seed, age, frequency, camera pose, viewport, sun and quality flags.
- Use `--diagnostic-maximized` or `--diagnostic-fullscreen` for native-size
  captures; capture runs force scale factor 1.0 unless native-size.
- Prefer lab fixtures over ad-hoc mouse poses for comparisons.
- Keep small previews and fixture manifests in Git; keep large PNGs, logs and
  binaries under ignored `build/`.
- The lab writes `fixture.toml`, so a result can be rerun exactly.
- External datasets are evaluation references, not world content. Check licenses
  and attribution separately.

## 9. Documentation

The documentation in `docs/` is plain Markdown with Mermaid diagrams and needs no
build step; GitHub renders it directly. There is intentionally no separate static
site generator. If you change a contract, update the relevant chapter and the
active plan's results file.

Check links, anchors, page/ADR indexes and the `AGENTS.md` size limit:

```sh
python3 scripts/check_docs.py        # links, anchors, indexes
python3 scripts/check_docs.py --strict   # same, with warnings treated as errors
python3 scripts/test_check_docs.py   # checker self-tests
```

To browse Rust API documentation:

```sh
cargo doc --locked --workspace --no-deps
```

This writes `target/doc/`, which is a useful supplement to these narrative docs
but not a replacement for them: many important contracts are behavioural and
cross-crate.

## 10. Repository hygiene and current state

- `b082b50` contains the Phase 01–10 landscape and appearance implementation.
- The P0–P5 visual sharpness changes are **uncommitted** in the working tree.
- `REBUILD-RESULTS.md` was deleted in `b082b50`; its content is preserved in Git
  history.
- Legacy Kotlin source is preserved in Git history (`f79fc43`) and is not active;
  `src/` is an empty directory shell.
- `build/`, `target/`, `.gradle/`, `.kotlin/` are ignored.
- The active visual sharpness plan is the root `PLAN.md`; evidence is in
  `PLAN-RESULTS.md`.

Before committing a phase, make sure the working tree contains the intended
results note, the fixture manifest, and all new source files, and that the four
workspace checks above pass from a clean state.
