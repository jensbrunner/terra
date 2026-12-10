# 0006 — Seeded determinism and legacy parity are compatibility contracts

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `terra-core` random, terrain, tectonics and climate; `terra-landscape`
addressing and derived seeds; `terra-app` deterministic placement;
`tests/fixtures/legacy/` and the reference CLI

## Context

Terra's content is defined by a seed, a grid frequency and terrain settings, not
by wall-clock time or thread scheduling. That is what makes headless runs,
captures, checkpoints and the Kotlin comparison reproducible. It is also what
makes a small “harmless” change dangerous: inserting one random draw or changing
one shared sample silently changes every generated world and every legacy
fixture, without necessarily failing a visual review.

The archived Kotlin physics is the regression anchor, and the fixture CSVs are
deliberately small enough to compare cell-for-cell. This record makes the
determinism and parity rules explicit so a future cleanup does not trade them for
local tidiness.

## Decision

World content is a deterministic function of its declared inputs:

- `terra-core` content is determined by `seed`, `frequency` and
  `TerrainSettings`, advanced by the documented step order. It must not depend on
  the current time, thread interleaving, GPU, camera, cache residency or
  `world_id`.
- `world_id` is an in-session UUID for cache isolation and marker identity. It is
  not a seed and does not define content.

The following are compatibility contracts:

1. **Random draw order.** `Random` follows Kotlin's Xorwow seeding, 64-word
   warm-up, mixing and 53-bit sampling convention
   ([`crates/terra-core/src/random.rs`](../../crates/terra-core/src/random.rs)).
   Inserting, removing, reordering or conditionally skipping a draw changes every
   generated world. New randomness must be a new, named stream (or a versioned
   generator change), not an insertion into an existing sequence.
2. **Shared samples.** Adjacent cube tiles and icosphere cells must agree
   bit-for-bit at shared positions. Addressing normalizes integer lattice
   coordinates before unit conversion
   ([`crates/terra-landscape/src/address.rs`](../../crates/terra-landscape/src/address.rs));
   core interpolation blends through shared corner averages
   ([`crates/terra-core/src/mesh.rs`](../../crates/terra-core/src/mesh.rs)). Do
   not introduce a second sampling rule for one subsystem.
3. **Physical ordering.** Cell and vertex IDs intentionally match the legacy
   generator so fixture rows compare cell-for-cell. Do not renumber them for
   convenience.
4. **Fixture schemas.** The six CSVs under `tests/fixtures/legacy/` and their
   29-column schema, metadata lines, units and cell order are inputs to tests and
   the reference command. Do not reorder, drop or reinterpret columns to match new
   output, and do not widen tolerances to hide drift.
5. **Versioned derived detail.** A change to reconstruction or palette that is
   meant to change output bumps `GENERATOR_VERSION` or `PALETTE_VERSION` so caches
   and reviews see it. A change that must preserve legacy worlds does not touch
   the draw sequence or shared samples.

When determinism and a local improvement conflict, preserve the sequence and add
a new stream, a new setting or a versioned path.

## Rejected alternatives

- **Reseed a global or use a thread-local/time-seeded RNG.** It makes captures,
  tests and fixtures irreproducible and breaks headless/desktop agreement.
- **Insert one draw where a new feature needs it.** It changes all later draws,
  invalidating worlds and legacy comparisons with no visible cause.
- **Regenerate the fixtures from the new code.** It destroys the regression
  anchor: the tests would then agree with whatever the code currently does.
- **Change the CSV schema or tolerance to make a comparison pass.** It hides a
  physics or ordering change under a format edit.
- **Give one subsystem its own interpolation or lattice convention.** Values
  disagree at seams, and the disagreement appears as geometry cracks or climate
  discontinuities.
- **Use `world_id` as the seed.** It is random per session, so the same settings
  would produce a different planet on every load.

## Consequences

- Feature work is less free to tune existing noise: a new draw or changed sample
  is a compatibility event, not a local edit.
- Every new stochastic feature must allocate a stream or a version, and derived
  display features must hash stable inputs rather than consume shared sequences.
- The legacy fixtures remain a maintenance cost and cover only tiny grids; they
  do not prove that frequency-35 visual output is unchanged.
- Reproducible captures, checkpoints and CLI summaries stay meaningful across
  sessions.

## Verification or follow-up

- Legacy parity is checked by tests that include the CSV fixtures, for example
  `reference_crust_initial_and_first_step` in
  `crates/terra-core/src/tectonics/mod.rs` and the fixture tests in
  `crates/terra-core/src/simulation.rs` and `terrain.rs`. Run the core anchor
  with `cargo test --locked -p terra-core`.
- Seam continuity is checked by tests such as
  `ramp_is_continuous_across_icosahedron_edges_and_cube_seams` and
  `parent_is_deterministic_at_shared_and_nested_cube_edges`.
- Determinism is not fully mechanised: no test pins every frequency-35 world or
  every plant block. Review the draw order and hashed inputs when changing them,
  and record the comparison in the session result.
- Revisit only with a new ADR if the seed or parity contract itself is being
  replaced.

## Links

- [`docs/03-simulation-core.md`](../03-simulation-core.md) — step order, terrain
  generation and reference parity.
- [`docs/07-data-formats.md`](../07-data-formats.md) — fixture schema, units and
  deterministic IDs.
- [`docs/09-history-and-results.md`](../09-history-and-results.md) — the Kotlin
  baseline and its limits.
- [`crates/terra-core/src/random.rs`](../../crates/terra-core/src/random.rs) —
  Kotlin-compatible draw order.
- [`tests/fixtures/legacy/`](../../tests/fixtures/legacy/) — scientific reference
  CSVs.
- [ADR 0005](0005-revision-lifetimes.md) — version fields that make derived
  changes visible to caches.
