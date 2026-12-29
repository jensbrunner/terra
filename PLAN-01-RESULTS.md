# 01 • First flight baseline

16 December 2026 · [Roadmap](PLAN.md) · Working tree based on `9a32374`.

## Test conditions

The starting tree included uncommitted walking, camera, rendering, landscape
and handbook work, plus removed prior plan files. The ignored run directory
`build/planet-baseline.KclEbQ/` contains `environment.txt` with Git status,
a diff digest, untracked source hashes and system versions. The local review
sheet is `index.html`. Every capture directory contains the resolved pose and
argv, events, PNGs and ray audit. These are local generated artifacts.

macOS 27.2.1, Metal, Rust 1.99.0 release. The lab requested 1280 × 800 physical
pixels. Each still in the sheet was checked against its PNG dimensions.
The two original pilot runs used the pre-instrumentation executable. This
session added per-frame pilot diagnostics to `crates/terra-app/src/lab.rs`
and documented them in `docs/05-rendering-app.md`. The lab watchdog was
already 180 seconds. Corrected the two stale descriptions. No camera,
lighting, geometry, time, shader or sound behavior changed.

## Verified • Initial round trips

These are app frame deltas in milliseconds on one run each. They exclude
frames while the driver waits for photo readback. They do not measure GPU
duration or prove a cloud rendering budget. A terrain hit beneath the pilot
does not prove that the local landing patch was sufficiently detailed.

| World descent | Frames with nadir hit / sampled | p50 | p95 | p99 |
| --- | --- | --- | --- | --- |
| Clouds enabled | 3,781 / 3,781 | 8.33 | 8.61 | 9.01 |
| Clouds disabled | 3,849 / 3,849 | 8.33 | 8.61 | 9.32 |

The cloud-on driver walked 4.93 m and returned to 12,046,906 m clearance.
The first six roots appeared at 0.113 s on the lab clock. The first refined
orbit commit appeared at 1.756 s. These timestamps exclude process startup.
The descent had a level-9 maximum at 8.632 s. The next cut reached level 17
at 17.573 s. On ascent a level-19 cut remained on display while a replacement
took 6.30 s. Investigate time to usable detail separately from frame pacing.

## Verified • Fixed locations through deep time

For each age start a fresh default world, seed 31742, frequency 35. Advance
once to that age at Representative fidelity and take a snapshot. Sample all
24,500 cells. Of locations above 50 m at every sampled date, choose the
smallest bed range among same-plate interiors, and the largest among cells
classified as collision at two or more samples. Break ties by first cell index.
These deliberately selected extremes are controls, not global statistics.
Freeze the locations for future comparisons.

| Age (Myr) | Interior cell 7629 (m) | Initially colliding cell 15066 (m) |
| --- | --- | --- |
| 0 | 939.507 | 197.822 |
| 1 | 938.918 | 265.140 |
| 5 | 918.789 | 508.550 |
| 10 | 925.865 | 2,858.531 |
| 25 | 944.873 | 1,718.889 |
| 45 | 922.179 | 1,033.315 |
| 75 | 913.841 | 2,280.878 |

The values are physical bed relative to the sea datum at each age.
Cell 15066 is classified as interior from the 5 Myr sample onward. Elevation
at a fixed coordinate alone cannot establish the cause of uplift. The probe
source, selection logic, full table and selected directions are in the run
directory as `sites.rs`, `site_selection.py`, `sites.csv` and `selected.csv`.
The first selection attempt correctly rejected an incomplete CSV while the
simulation was running. The completed probe and selection both exited 0.

## Verified • Maximized desktop and landing trace

The initial fixed viewport bypassed the 95% sizing path. At the user's
request `main.rs` now requests a native maximized window for all windowed
drivers. Fullscreen remains explicit. The lab keeps reference image dimensions
independent of the desktop window. Its probe validation now waits for native
dimensions when no fixed viewport is given. Updated `README.md`, `PLAN.md` and
the rendering and development guides.

The interactive macOS release build opened paused at 12,000 km. In a temporary
app bundle (same executable) the ordinary window measured 3024 × 1718 with
title bar. The native lab viewport was 3024 × 1654. The 45 Myr retry logged
`window_px=3024x1654 capture_px=1280x800`. The user's fixed reference no
longer shrinks the live window. Verified on macOS only.

In the interactive window a 23 s Shift+Q input reached the 38 m landing
reserve. The panel reported refinement twice and the camera faced directly
down. Further descent and lateral input showed 36.6 m clearance. No inspection
panel was visible after the attempted Shift-click. This run did not verify a
manual touchdown or a successful pick. The lab pilot, which tilts toward the
horizon automatically, did walk and return to orbit.

| Native cloud-on flight | Result |
| --- | --- |
| Pilot frames including readback | 3,760, including 27 with a photo in flight |
| All intervals p50 / p95 / p99 / max | 8.342 / 16.461 / 17.207 / 46.983 ms |
| Standard motion summary | 3,736 samples, 8.34 / 16.42 / 17.10 ms p50 / p95 / p99 |
| Nadir coverage | 3,736 / 3,736 sampled |
| Landing hold | 920 frames, 12.545493–20.245835 s, 7.700342 s total |
| Landing support | Level 6 at the hold, level 17 at release, level 19 on foot |
| Walk / departure | 4.93 m / 12,017,095.59 m clearance |

No claim of GPU duration. The native trial is a separate baseline and cannot
be compared directly to the smaller trial as a performance change.

## Reviewed • Priorities

1. Landing readiness. The eye stayed at 38 m during a long wait despite
   smooth frames. First test earlier preparation of the support patch on a
   predictable descent. Preserve the hard reserve. Distinguish a real wait
   from water, a steep slope and a blocker in the UI.
2. Weather transition. Clouds read as a flat field of bright fragments on the
   globe. The current 5.3 km cutoff precludes flying under visible clouds.
   Check the inside and below views in the weather pass.
3. Landscape scale. In the low valley a straight river meets nearly uniform
   banks and a sudden tree cutoff. The mountain still has rounded silhouettes
   and fine mottling. At touchdown the repeated grass and polygonal crowns
   dominate. Separate surface shape, material and placement studies.

## Commands and outcomes

These commands exited 0. The first batch used the original reference viewport.
The 45 Myr window was interrupted during the size change and produced no
settled frame. It was repeated in the maximized build. Use a fresh directory
when repeating. The run-local scripts referenced here are under the ignored
output directory. Each fixture also records the exact expanded argv.

```sh
out=build/planet-baseline.KclEbQ
cargo build --locked --release -p terra-app -p terra-cli
target/release/terra-app --check-gpu --lab "$out/orbit" --fixture orbit --viewport 1280x800 --clouds
sh "$out/baseline.sh"
rustc --edition 2024 -C opt-level=3 -L dependency=target/release/deps --extern terra_core=$(ls -t target/release/deps/libterra_core-*.rlib|head -1) "$out/sites.rs" -o "$out/sites"
"$out/sites" > "$out/sites.csv"
python3 "$out/site_selection.py"
cargo test --locked -p terra-app window_tests
cargo build --locked --release -p terra-app
target/release/terra-app --check-gpu --lab "$out/native-descent" --fixture world-descent --clouds
python3 "$out/pilot.py" "$out/native-descent"
target/release/terra-app --lab "$out/age-45000000-retry" --fixture orbit --seed 31742 --age 45000000 --viewport 1280x800 --no-clouds
python3 "$out/sheet.py"
target/release/terra-app
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --doc --locked --workspace
cargo doc --locked --workspace --no-deps
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
git diff --check
```

The sheet contains 27 checked frames. The window suite passed 3 tests.
Workspace tests passed 97 unit/integration tests and 3 doctests, zero
failures. The additional test covers independent capture and window sizing.
The docs suite passed 13 tests and the link checker found no errors or warnings.

**Not run or incomplete** — independent GPU timings, cold process-to-input
latency, continuous video through each transition, complete manual landing and
inspection, other OS launches and any perceptual listening tests. The contact
sheet and trace support triage. They cannot establish a seamless release.
