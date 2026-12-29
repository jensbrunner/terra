# 02 • Navigation results

## 02b • Landing readiness • 16 December 2026

**Scope.** Address the [first measured obstacle](PLAN-01-RESULTS.md) to a
continuous descent. Base `9a32374` plus the existing uncommitted navigation,
terrain, appearance, lab, maximization and documentation changes. This is one
experiment within [02b](PLAN.md). Guidance, oblique approaches and manual
acceptance remain open.

### What changed

- `crates/terra-app/src/camera.rs` requests level-17 support early when the
  commanded movement is radial and downward. The actual floor, wet ground,
  walker eligibility and level-19 walking ring are unchanged.
- `crates/terra-app/src/terrain_render.rs` cancels abandoned landing and
  low-altitude targets. The landscape coordinator distributes larger batches
  across bounded scoped workers. Cache writes and staging follow original
  request order regardless of completion order. Root-only work stays serial.
- `crates/terra-landscape/src/regional.rs` and `surface.rs` reuse solved
  domains for nearby normal and ecology samples, checking the actual sample
  key before reuse. The region cache checks the most recent entry first.
- Updated `docs/02-architecture.md`, `docs/04-landscape.md`,
  `docs/05-rendering-app.md`, `PLAN.md` and this result file. No dependency,
  physical simulation, seed, public interface, revision key or save changes.

### Reviewed experiments

Local evidence lives under `build/landing.PwWAwA/`. Before the paired runs,
each variant used `cargo build --locked --release -p terra-app` and
`target/release/terra-app --lab "$out/$variant" --fixture world-descent --clouds`.
Each completed successfully. These one-off trials guided the next change.

| Variant | Observation and decision |
| --- | --- |
| `early` | Early focus reduced the landing hold to 0.417 s. The first level-17 cut still took 7.43 s. |
| `parallel` | Solving the mandatory regional domains ahead of selection still left a 7.20 s batch. Dropped this prepass. |
| `narrow` | Selection took 126 ms but the 345-patch batch took 7.12 s. Dropped this budget reduction. |
| `tiles` | Concurrent contiguous groups completed the first support batch in 5.48 s. Grouping concentrated fine tiles on a few workers. |
| `striped` | Distributing successive tiles across workers and checking recent domains first brought that batch to 4.68 s. |
| `local` | Reusing each tile's solved region when sample addresses matched brought it to 3.13 s. Retained for paired trials. |

### Paired verification protocol

macOS 27.2.1, Metal, release, maximized at native resolution, fixed fixture sun, seed
31742, frequency 35, year zero. Each fresh process starts a paused world. The
lab holds boosted descent, tilts toward the horizon, walks for 1.4 s, then
ascends to orbit. The old executable is a copy from the initial interactive
review. Its source state includes the pilot trace and window changes. The
updated build includes the changes above. Interleave in the same order three
times. Commands from the repository root follow.

```sh
out=build/landing.PwWAwA
cargo build --locked --release -p terra-app
sh "$out/pairs.sh"
python3 "$out/read.py"
```

The local script runs each of the following once per trial, with trial set
to 1, 2 and 3. Every fixture manifest contains the expanded arguments.

```sh
"build/planet-baseline.KclEbQ/Terra Flight.app/Contents/MacOS/terra-app" --check-gpu --lab "$out/baseline-$trial" --fixture world-descent --clouds
target/release/terra-app --check-gpu --lab "$out/candidate-$trial" --fixture world-descent --clouds
```

Count hold duration from each waiting sample until the next pilot sample.
Touchdown is the first on-foot sample relative to the first descent sample.
The first level-17 or finer patch beneath the eye is a residency observation.
Its altitude is clearance at that sample. Frame intervals include screenshot
readback. The standard coverage count omits frames blocked on readback.
These are wall-clock app frame intervals. GPU pass time was unavailable.

### Results

All six processes exited successfully. macOS gave pair 1 a 3024 × 1654
viewport and pairs 2 and 3 a 3024 × 1656 viewport. A single-size assumption
failed during analysis. Verify size and bytes within each pair. All three
pairs had identical settled PNGs and settled ray CSVs. All six flights
returned to orbit with complete nadir coverage on the samples checked.

| Run | Pilot samples | Covered / checked | Hold s | Touchdown s | First support m | Frame p50 / p95 / p99 / worst ms |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Before 1 | 3923 | 3899 / 3899 | 9.125 | 21.682 | 38 | 8.335 / 16.425 / 17.325 / 330.486 |
| After 1 | 2752 | 2728 / 2728 | 0 | 11.815 | 5432.56 | 8.346 / 16.795 / 17.677 / 51.301 |
| Before 2 | 3941 | 3917 / 3917 | 9.259 | 21.542 | 38 | 8.341 / 16.406 / 17.154 / 54.596 |
| After 2 | 2758 | 2734 / 2734 | 0 | 11.816 | 5752.23 | 8.346 / 16.777 / 17.495 / 52.104 |
| Before 3 | 4009 | 3985 / 3985 | 10.192 | 22.484 | 38 | 8.343 / 16.603 / 17.204 / 59.546 |
| After 3 | 2708 | 2684 / 2684 | 0 | 11.818 | 7346.69 | 8.345 / 16.790 / 21.280 / 51.502 |

**Landing.** Median touchdown fell from 21.682 to 11.816 seconds. In every
updated trial the terrain beneath the pilot was ready several kilometres
above the safety floor. The pilot spent zero measured time waiting at 38 m.

**Frame pacing.** Median whole-route p95 rose from 16.425 to 16.790 ms.
During descent alone the p95 range rose from 9.099–9.280 to 16.744–16.762 ms.
The baseline includes many stationary frames while waiting. Compare moving
frames over matching altitude bands before tuning worker count. Trial 3 also
deserves review for the higher p99. Three pairs on one machine provide
limited evidence. The isolated 330 ms baseline frame needs separate tracing.

### Regression checks

Both commands passed in maximized windows.

```sh
target/release/terra-app --lab build/landing.PwWAwA/max --fixture orbit --clouds --lab-max-cycle
target/release/terra-app --stress-publication
```

- Max used six roots at level 0. After pause the lab recorded 1,899 resident
  tiles up to level 7. Publication stress settled at generation 1, commit 11,
  year zero at 3024 × 1654. The first stress wrapper assigned a read-only zsh
  variable after the run. A repeat confirmed exit 0.
- Added tests for radial intent and the safety floor, cancellation of
  obsolete targets, concurrent versus serial baking and region hint reuse.
  Workspace checks below passed with 101 Rust unit and integration tests,
  three doc tests and 13 documentation checker tests.

```sh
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

### Remaining work

The 10 km approach crops from pair 1 still show little surface texture.
Settled equality covers the final view only. No new manual flight, arbitrary
diagonal approach, lower-core hardware trial or GPU pass timing in this
session. Keep the existing safety floor for missed predictions. Continue
with 02a guidance, then record diverted approaches and compare moving-frame
intervals before extending prefetch to oblique flight.
