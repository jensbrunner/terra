# Terra — agent map

Terra simulates a planet headlessly in Rust and renders it in a Bevy desktop app.
This file is the short map; `docs/` is the deep reference.

## Read first

1. [`docs/README.md`](docs/README.md) — handbook index and current state.
2. Your area: [architecture](docs/02-architecture.md),
   [simulation core](docs/03-simulation-core.md), [landscape](docs/04-landscape.md),
   [rendering app](docs/05-rendering-app.md), [CLI and tools](docs/06-cli-and-tools.md),
   [data formats](docs/07-data-formats.md), [development](docs/08-development.md),
   [glossary](docs/10-glossary.md).
3. Why a surprising choice exists: [decision records](docs/decisions/README.md).

## Commands

Run from the repository root. Rust 1.99.0 is pinned in
[`rust-toolchain.toml`](rust-toolchain.toml), so use `--locked`. The macOS
sandbox may hide Metal; if the desktop reports no GPU, rerun it outside.

```sh
# Full verification
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings

# One crate, or one test
cargo test --locked -p terra-core
cargo test --locked -p terra-landscape macro_terrain -- --nocapture

# Docs
cargo test --doc --locked --workspace
cargo doc --locked --workspace --no-deps
python3 scripts/check_docs.py
python3 scripts/test_check_docs.py
```

### Captures and benchmarks

```sh
cargo run --locked --release -p terra-app -- --check-gpu --capture build/terra-captures --audit
cargo run --locked --release -p terra-app -- --seed 60821 --age 45000000 --site glacier --capture build/terra-glacier
cargo run --locked --release -p terra-app -- --flight-replay build/terra-flight
cargo run --locked --release -p terra-app -- --benchmark-window flight
```

The desktop starts paused; Shift-click inspects a surface, F12 captures the
scene, F11 toggles fullscreen. Fixtures and flags are in [`README.md`](README.md)
and the [development guide](docs/08-development.md); scientific fixtures live in
`tests/fixtures/legacy/`.

## Workspace map

| Crate | Role | Directories |
| --- | --- | --- |
| [`terra-core`](crates/terra-core) | Authoritative headless simulation: mesh, time, terrain, tectonics, climate, hydrology, snapshots, checkpoints | `src/`, `tests/` |
| [`terra-landscape`](crates/terra-landscape) | Derived geography: cube-sphere addressing, macro/regional terrain, canonical surface and water queries, ecology, appearance, revisions, LOD cuts | `src/`, `tests/` |
| [`terra-app`](crates/terra-app) | Bevy client: worker, camera, streaming, materials, lighting, clouds, vegetation, UI, capture, replay, visual lab | `src/`, `src/*.wesl`, `src/*.wgsl` |
| [`terra-cli`](crates/terra-cli) | Headless simulate/terrain/reference commands | `src/`, `examples/` |

Dependencies point one way: `terra-app` → `terra-landscape` → `terra-core`, and
`terra-cli` → `terra-landscape` → `terra-core`. Only `terra-app` uses Bevy.

## Invariants

1. **One planet.** Physical `terra-core` state is authoritative; derived detail
   must not change geological history.
2. **Canonical queries are shared.** Geometry, water, picking, collision and
   plant placement use the same reconstructed `Landscape` surface.
3. **Display may lag.** The LOD mesh may trail the simulation; never relabel old
   geometry with a newer time.
4. **Revision lifetimes are one-way.** Bed → solid → water/appearance; a weather
   change must not rebuild bedrock.
5. **Grounded ice changes solid height**; snow and sea ice affect appearance and water.
6. **Shoreline sign is preserved.** Bounded relief cannot invent a continent.
7. **Determinism is a contract.** Seeded RNG draw order, shared cube-edge samples
   and quantized revision hashes change worlds and fixtures if altered.
8. **Checkpoint v1 has no migrations.** Field order or type changes break saves.
9. **Max is first-class.** High-resolution features need a cheap fallback or a
   documented suspension.
10. **Measure what you claim.** Report display and GPU time separately; keep
    captures and benchmarks reproducible.

## Documentation

- Correct, extend or delete a doc the change makes wrong or incomplete. A
  superseded page is deleted; dead beats misleading. One owner per fact: link,
  do not copy.
- A change updates its owner: rendering → `docs/05`, flags/CLI → `docs/06`/`08`,
  formats → `docs/07`, contracts → an ADR.
- Track high-value facts only: architecture, invariants, public behaviour,
  formats, seeds, commands, decisions. Routine changes need no note.
- ADRs are history: keep them, and mark a replaced ADR **Superseded by NNNN**.
- `python3 scripts/check_docs.py` must pass.

## Boundaries

### Always

- Read the task and the relevant code before editing.
- Preserve behaviour, public APIs, seeds, fixture formats and output.
- Run the checks that cover your change and record the evidence.

### Ask first

- Adding a dependency or tool.
- Changing CI, a public API, the checkpoint format, revision keys or seeds.
- Moving, renaming or splitting modules or crates.
- Touching `build/` or generated artifacts outside your task.

### Never

- Revert, clean, stash or overwrite unrelated uncommitted work.
- Mass-delete `docs/`, fixtures, legacy tooling or the visual lab;
  delete a single wrong or superseded page when that is the fix.
- Disable a failing check, commit secrets or generated binaries, rewrite history,
  or claim verification you did not run.

## Definition of done

The change does what the task asked, inside its scope; workspace and doc checks
pass; no unrelated file or behaviour changed. Visual or performance claims cite
a reproducible fixture and the exact commands run.

## Working

- One bounded task per session.
- Record what you verified, reviewed or did not run in the active plan's results
  file: `PLAN.md` with `PLAN-RESULTS.md`, or the session result.
- Update this file when a fact it carries changes.

## Current state

The Phase 01–10 implementation is committed in `b082b50`. The sharpness and
terrain visual passes are committed in `9a32374`. The working tree contains
the walking terrain and continuous-navigation passes. The active [planet roadmap](PLAN.md)
includes the planning session result. Earlier rendering evidence is in
`9a32374:PLAN-RESULTS.md`. Treat uncommitted changes as
intentional. `build/`, `target/` and other generated directories are ignored.
