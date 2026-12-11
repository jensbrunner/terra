# Terra documentation

Terra is a Rust desktop simulation of a generated, evolving planet. It models
plate tectonics, climate, drainage, ice, terrain materials and vegetation, then
renders the same planet at orbital, aircraft and ground scale in a Bevy desktop
application. A headless CLI exposes the simulation and terrain survey tools.

These documents are a code-grounded handbook for the repository as it stands on
**11 December 2026**. They describe the implementation in the working tree, not
only the last commit.

## Current state at a glance

| Item | Value |
| --- | --- |
| Repository | `terra`, Rust workspace (edition 2024, Rust 1.99) |
| Base commit | `b082b50` — “Work”, 10 Dec 2026; Phase 01–10 landscape/appearance implementation |
| Working tree | P0–P5 sharpness and the terrain visual pass present but not committed |
| Crates | `terra-core`, `terra-landscape`, `terra-app`, `terra-cli` |
| Default physical grid | Icosahedron frequency 35 → 24,500 triangular cells |
| Default geological step | 390,625 years at frequency 35 |
| Desktop stack | Bevy 0.20, wgpu, Metal on macOS; egui atlas |
| Verification | `cargo fmt`, `cargo check`, `cargo clippy -D warnings`, `cargo test` all pass (95 unit/integration tests + 3 doctests) |

The working tree includes the sharpness programme and the subsequent terrain
visual pass. The root results file records the verification for both.

## Read this first

| If you want to… | Read |
| --- | --- |
| Understand what Terra is and what it is trying to become | [Overview](01-overview.md) |
| See how the crates, threads and data snapshots fit together | [Architecture](02-architecture.md) |
| Understand tectonics, climate and hydrology | [Simulation core](03-simulation-core.md) |
| Understand terrain reconstruction, water, ecology and LOD | [Landscape layer](04-landscape.md) |
| Understand the Bevy renderer, controls, lighting and vegetation | [Desktop application](05-rendering-app.md) |
| Run the headless CLI, surveys and reference comparisons | [CLI and tools](06-cli-and-tools.md) |
| Inspect checkpoints, fixtures, units and revision keys | [Data and formats](07-data-formats.md) |
| Build, test, lint, profile and debug the project | [Development guide](08-development.md) |
| Understand the ten-phase programme and measured results | [Project history and results](09-history-and-results.md) |
| Look up a term or identifier | [Glossary](10-glossary.md) |

## Decisions and active work

Cross-cutting decisions are recorded in the [decision records](decisions/README.md).
Active work is tracked in the root `PLAN.md`.

## Quick start

```sh
# Desktop application (starts paused)
cargo run --locked --release -p terra-app

# Headless simulation
cargo run --locked --release -p terra-cli -- simulate \
  --seed 31742 --frequency 35 --years 1000000

# Full verification used by this documentation
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The desktop application needs a working GPU. On macOS inside a sandbox, Metal
may be hidden; run from a normal terminal if launch reports no adapter. See
[Development guide](08-development.md) for captures, benchmarks and the visual
lab.

## Source map

```
terra/
├── crates/
│   ├── terra-core/         authoritative headless simulation
│   │   └── src/
│   │       ├── mesh.rs         icosphere topology and interpolation
│   │       ├── terrain.rs      seeded initial continents and relief
│   │       ├── tectonics/      plates, crust columns, boundaries, deformation
│   │       ├── climate/        heat, atmosphere, wind, water, ice, vegetation
│   │       ├── hydrology.rs    priority-flood drainage and basins
│   │       ├── simulation.rs   step ordering and immutable snapshots
│   │       └── checkpoint.rs   versioned binary save format
│   ├── terra-landscape/    derived canonical geography and rendering data
│   │   └── src/
│   │       ├── address.rs      cube-sphere tile addressing
│   │       ├── macro_terrain.rs geology-conditioned parent surface
│   │       ├── macro_drainage.rs named basins, reaches, outlets
│   │       ├── regional.rs     nested regional erosion and channels
│   │       ├── surface.rs      canonical terrain/water queries and tiles
│   │       ├── fields.rs       continuous climate-field sampling
│   │       ├── ecology.rs      derived land cover and rooting
│   │       ├── appearance.rs   orbital palette and reflectance
│   │       ├── revision.rs     dependency-scoped cache keys
│   │       └── cut.rs          error-driven LOD cut selection
│   ├── terra-app/          Bevy desktop renderer and visual lab
│   │   └── src/
│   │       ├── main.rs         startup, plugins, sun, captures
│   │       ├── invocation.rs   argv parsed once into typed options
│   │       ├── worker.rs       background simulation thread
│   │       ├── camera.rs       orbit/aircraft/ground navigation
│   │       ├── terrain_render.rs  streaming, meshes, staged uploads
│   │       ├── orbital.rs      cube atlas, regional clipmap, mip chain
│   │       ├── material.rs / ground_surface.wesl  terrain shader
│   │       ├── lighting.rs / sky_composite.wesl   atmosphere and shadows
│   │       ├── clouds.rs / clouds.wesl            weather layer
│   │       ├── vegetation.rs   deterministic plants and collision
│   │       ├── ui.rs           atlas, inspection, controls
│   │       ├── lab.rs          reproducible visual fixtures
│   │       ├── photo.rs        PNG capture
│   │       └── replay.rs       flight and Max benchmarks
│   └── terra-cli/          headless simulation, surveys, reference checks
├── tests/fixtures/legacy/  archived Kotlin scientific reference CSVs
└── tools/plan7/            archive/reproduction helpers
```

## Documentation conventions

- File references are relative to the repository root.
- Bed heights are metres relative to the snapshot’s common sea datum unless
  stated otherwise.
- “Physical” means the authoritative icosphere simulation. “Canonical” means a
  deterministic derived query shared by geometry, picking, collision and
  placement. “Display” means the currently published LOD mesh, which may lag.
- Timings and memory figures are agent-reported measurements, not independent
  benchmarks.
- These documents deliberately distinguish measured facts from planned or
  aspirational work.
