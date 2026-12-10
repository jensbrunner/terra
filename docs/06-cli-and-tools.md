# 06 — CLI and tools

The headless tools are the scientific and automation surface. They build without
a window and are exercised by CI on Linux.

## 1. `terra-cli`

`crates/terra-cli` depends only on `terra-core`, `terra-landscape` and `glam`.
Subcommand tokens are parsed by `arguments.rs`; the shared legacy-fixture width
and regional header live in `csv.rs`. Both have unit tests, so a schema change
fails locally instead of producing a misaligned report.

```sh
cargo run --locked --release -p terra-cli -- --help
```

### `simulate`

```text
terra-cli simulate [--seed N] [--frequency N] [--years N] [--warmup-years N]
                   [--load PATH] [--save PATH] [--reference CSV] [--weather]
```

| Option | Meaning |
| --- | --- |
| `--seed N` | Signed 32-bit world seed |
| `--frequency N` | Icosphere frequency (1–128) |
| `--years N` | Years to advance after warm-up |
| `--warmup-years N` | Untimed warm-up before the measured interval |
| `--load PATH` | Load a checkpoint instead of generating |
| `--save PATH` | Save after advancing |
| `--reference CSV` | Compare against a Kotlin fixture |
| `--weather` | Use 60-step weather fidelity instead of representative seasons |

Rules:

- `--seed` and `--frequency` are rejected with `--load`; the loaded world owns
  them.
- Time targets are relative to the newly generated or loaded world.
- Warm-up is advanced before the timer starts; the measured interval is
  warm-up end → target.
- Advance overflow and malformed options are errors.

Output example:

```text
Year 1,000,000 · Day 1 00:00:00.000
Seed 31742 · frequency 35 · 24500 cells · 3 geological steps
Land 33.57% · sea datum 0.000 m · mean temperature ... °C · CO₂ ... ppm
Advanced 1000000 years in ... s (... Myr/s)
```

The exact values depend on seed, age and fidelity. The summary reports
area-weighted land fraction and mean annual temperature.

#### Paired scientific workload

The programme uses a warmed 20–80 Myr run:

```sh
cargo run --locked --release -p terra-cli -- simulate \
  --seed 31742 --frequency 35 \
  --warmup-years 20000000 --years 60000000
```

Repeat trials alternately between two binaries and report medians and ranges.
Do not compare a single run or a different power state; Phase 10 documents
large throughput scatter from battery/thermal state on identical binaries.

#### Checkpoint continuation

```sh
cargo run --locked --release -p terra-cli -- simulate \
  --load world.checkpoint --years 5000000 --save next.checkpoint
```

Checkpoints preserve exact time, weather state and plate material. See
[Data and formats](07-data-formats.md).

#### Legacy comparison

```sh
cargo run --locked --release -p terra-cli -- simulate \
  --seed 31742 --frequency 1 --years 0 \
  --reference tests/fixtures/legacy/31742-f1-y0.csv
```

`reference.rs` checks the header (`seed`, `frequency`, `years`), zero sub-year
time, row count, row order, 29 columns and then prints area-weighted means/RMSE
and max error for:

| Metric | CSV column (0-based) |
| --- | ---: |
| Bed (m) | 13 |
| Annual temperature (°C) | 20 |
| Annual precipitation (mm/yr) | 21 |
| Grounded ice (m) | 22 |
| Annual runoff (mm/yr) | 23 |
| Tree fraction | 27 |
| Soil water (mm) | 26 |

It also prints plate-assignment and drainage-receiver agreement.

### `terrain`

```text
terra-cli terrain OUTPUT_DIRECTORY [SEED] [WORLD_AGE_YEARS] [--regional-fields]
```

Defaults: seed `31742`, age `0`, no regional fields. The command generates a new
world, advances it at Representative fidelity, and exports six 64 km × 64 km
surveys at 250 m spacing (`257 × 257` samples):

| Scene | Selection |
| --- | --- |
| `mountain` | Highest land bed |
| `coast` | Land near 45 m with an ocean neighbour |
| `wet-hills` | 250–980 m bed, maximum annual precipitation |
| `arid` | >380 m and |latitude| < ~39°, minimum precipitation |
| `floodplain` | <450 m, maximum river discharge |
| `glaciated` | >50 m grounded ice, maximum ice |

Outputs per scene:

- `<name>.csv` — bed relative to sea in metres, with a comment header;
- `<name>.pgm` — P5 hillshade;
- with `--regional-fields`:
  - `<name>-regional.csv` with columns
    `x_m,y_m,physical_bed_m,macro_bed_m,regional_bed_m,routing_grade_m,contributing_area_m2,sediment_m,annual_runoff_mm,reach_from,reach_to,potential_storage`;
  - `<name>-opposite.pgm` — hillshade from the opposite light.

The command also prints latitude/longitude/relief per scene, slope percentiles,
and first-sample timing per geographic domain.

Example:

```sh
cargo run --locked --release -p terra-cli -- terrain \
  build/survey/04-31742-45000000 31742 45000000 --regional-fields
```

## 2. CLI examples

`crates/terra-cli/examples/` contains two targeted diagnostics.

### `phase07_water`

Samples the shared valley reach `22365` at seed 31742, year 45 Myr.

```sh
cargo run --locked --release -p terra-cli --example phase07_water -- --mouth
```

It prints 401 longitudinal stations × 13 cross-section taps with bed, solid,
routing grade, water level, reach/basin identity and whether unstitched level
9–12 tiles actually draw water. Use it to diagnose “canonical water exists but
the mesh is dry” failures.

### `phase08_bench`

Samples ecology and ground at the forest site (0.040994°N, 46.009°E).

```sh
cargo run --locked --release -p terra-cli --example phase08_bench -- --walk
cargo run --locked --release -p terra-cli --example phase08_bench -- --scarp
```

Outputs bed, slope, ice, forest, meadow, grade, wetness, canonical water and
drawn water for the default grid, a walk line or a scarp transect.

## 3. Legacy Kotlin fixtures

`tests/fixtures/legacy/` holds six CSVs generated by the archived Kotlin physics
at commit `f79fc431eeea7c4976345d6ce5ee6180095c79e2` (Kotlin/JVM 2.4.21,
OpenJDK 26.0.2, Apple silicon).

| File | Cells | Time |
| --- | ---: | ---: |
| `31742-f1-y0.csv` | 20 | 0 |
| `31742-f1-y500000.csv` | 20 | 500,000 |
| `31742-f1-y2500000.csv` | 20 | 2,500,000 |
| `60821-f2-y0.csv` | 80 | 0 |
| `60821-f2-y500000.csv` | 80 | 500,000 |
| `60821-f2-y2500000.csv` | 80 | 2,500,000 |

Each file has two metadata lines, a 29-column header, then one row per physical
cell. See [Data and formats](07-data-formats.md#2-legacy-csv-fixtures).

Regeneration requires a JDK/Kotlin toolchain and the archived source:

```sh
legacy=$(mktemp -d)
git archive f79fc431eeea7c4976345d6ce5ee6180095c79e2 src | tar -xf - -C "$legacy"
TERRA_LEGACY_ROOT="$legacy" tools/plan7/legacy-reference.sh export build/plan7-reference
TERRA_LEGACY_ROOT="$legacy" tools/plan7/legacy-reference.sh benchmark
```

Larger frequency-35 and frequency-8 exports are generated, not checked in.

## 4. Tools

### `tools/plan7/legacy-reference.sh`

- Reconstructs the Kotlin sources from Git or uses `TERRA_LEGACY_ROOT`.
- Compiles common + JVM sources plus `LegacyReference.kt` with
  `kotlinc -Xmulti-platform`.
- Runs `terra.simulation.LegacyReferenceKt` for `benchmark` or `export`.
- Exports seeds/frequencies `(31742,1)`, `(60821,2)`, `(−17,8)`, `(31742,35)`,
  `(60821,35)` and writes gzip CSVs plus small-grid `.terra` files.

### `tools/plan7/CompareDem.java`

Compares a 257 × 257 Terra terrain CSV against a Copernicus/WorldDEM raster,
writes a side-by-side hillshade and reports relief and slope percentiles. This is
evaluation tooling only; no real Earth data is baked into a world.

Typical capture command:

```sh
cargo run --locked --release -p terra-app -- --check-gpu \
  --diagnostic-maximized --lab build/terra-valley \
  --fixture valley-low --physical-light
```

## 5. Continuous integration

`.github/workflows/native.yml` runs two jobs:

**Headless (Ubuntu):**

```sh
cargo fmt --all --check
cargo test --locked -p terra-core -p terra-landscape -p terra-cli
cargo clippy --locked -p terra-core -p terra-landscape -p terra-cli \
  --all-targets -- -D warnings
python3 scripts/check_docs.py --strict
python3 scripts/test_check_docs.py
cargo test --doc --locked -p terra-core -p terra-landscape
cargo doc --locked -p terra-core -p terra-landscape --no-deps
```

**Desktop compile check (macOS and Windows):**

```sh
cargo check --locked -p terra-app
```

CI does not run the desktop renderer, captures, benchmarks or headless
`terra-app` tests. Local verification should include the full workspace commands
in [Development guide](08-development.md).

## 6. CLI limitations

- `simulate` has no repeat/batch mode; benchmark scripts loop externally.
- Output is human-readable stdout, not JSON/CSV.
- `terrain` always generates a fresh world and uses Representative fidelity; it
  cannot load a checkpoint.
- `--reference` requires the exact 29-column schema and a year boundary.
- CLI and desktop share `terra-core`, so a physics change must be validated in
  both. The CLI is the easier place to isolate scientific parity; the desktop is
  the place to validate presentation and LOD.
