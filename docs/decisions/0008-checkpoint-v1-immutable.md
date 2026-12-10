# 0008 — Checkpoint version 1 is immutable without a migration

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `terra-core` checkpoint and simulation save/load; desktop and CLI load
paths; checkpoint tests and fixture expectations

## Context

A checkpoint is a complete saved world: settings, exact time, water inventory,
bed, plate state, climate and water stores. It is the only durable artefact a
user can resume, and it is deliberately a compact binary rather than a
self-describing document. Bincode encodes the payload by position; it does not
carry field names. That makes the struct layout the format, even though the
layout looks ordinary Rust.

The current format is version 1 with no migrations. Adding a field, reordering
structs or relying on serde defaults can therefore appear harmless while making
old saves unreadable or silently misaligned. This record makes compatibility an
explicit obligation.

## Decision

Checkpoint version 1 is frozen. Its container and payload are:

- magic `TERRA3D\0`, then a little-endian `u16` version `1`, then a bincode 2
  standard-config payload with a 512 MiB limit;
- the private `Checkpoint` field order and every nested struct field order and
  type, as defined in
  [`crates/terra-core/src/checkpoint.rs`](../../crates/terra-core/src/checkpoint.rs).

The rules are:

1. Changing payload field order, field type, nesting, units or meaning requires a
   new version plus an explicit migration or refusal path. Never reinterpret a
   version-1 file under new code.
2. Do not add `#[serde(default)]`, optional fields or “compatible” enum variants
   and keep version 1. Bincode is not self-describing; an old file has no slot
   for the new value.
3. Saving remains atomic: write a `create_new` temporary in the destination
   directory, flush and `sync_all`, rename over the destination, fsync the parent
   on Unix, and remove the temporary on failure. Never write the destination
   first.
4. Loading validates before constructing a `Simulation`: size, magic, version,
   absence of trailing bytes, settings, exact time, water volume, marker, bed
   length and finiteness, frequency, plate set, quaternions, crust and column
   lengths, climate array lengths/bounds, completed steps and the representative
   base.
5. A docs task may describe the format; it may not change save semantics, add a
   migration or “fix” a field without a version bump and tests.

## Rejected alternatives

- **Add a field and rely on serde defaults.** Bincode has no field names or
  defaults to fall back on; old files would fail or decode into the wrong shape.
- **Reorder fields for a tidier struct.** The byte layout changes and every
  existing save becomes unreadable.
- **Bump the version and reject old saves without a migration.** Acceptable only
  as an explicit decision with a clear user-facing refusal; it must not happen as
  a side effect of an unrelated refactor.
- **Keep an unversioned debug or JSON format alongside v1.** It creates a second
  save path with different semantics and no compatibility guarantee.
- **Write directly to the destination.** A crash or full disk leaves a truncated
  world, and the old file is already gone.
- **Change checkpoint units quietly** (for example grounded ice stored in mm but
  exposed in m). Old files would load into plausible but wrong worlds.
- **Treat save/load as a documentation concern only.** Compatibility is a code
  and test obligation; docs describe it after the fact.

## Consequences

- Save compatibility is a permanent maintenance obligation, including for
  fields that look internal.
- A schema change is a versioned event with migration code, refusal behaviour and
  tests, not a quick struct edit.
- Old saves remain readable only by the version that wrote them; users cannot
  resume across a format change without a migration.
- Round-trip and validation tests become load-bearing; weakening them hides
  corruption.

## Verification or follow-up

- `save_and_resume_weather_and_deep_time` in
  `crates/terra-core/src/checkpoint.rs` advances both the original and the loaded
  world through weather and deep time and compares beds, carbon and climate
  stores. Run it with `cargo test --locked -p terra-core checkpoint::`.
- Load validation is exercised by the checkpoint tests; add a case for every new
  rejection rule rather than relying on manual inspection.
- There is no migration harness because version 1 has no migrations. If version 2
  is proposed, write a new ADR, implement migration or refusal, and test both old
  and new files before changing `VERSION`.
- Revisit only with an explicit format decision; do not edit version 1 in place.

## Links

- [`docs/03-simulation-core.md`](../03-simulation-core.md) — what a checkpoint
  round-trips.
- [`docs/07-data-formats.md`](../07-data-formats.md) — container, payload,
  validation and compatibility rules.
- [`crates/terra-core/src/checkpoint.rs`](../../crates/terra-core/src/checkpoint.rs)
  — format, atomic save and validation.
- [`crates/terra-core/src/simulation.rs`](../../crates/terra-core/src/simulation.rs)
  — `Simulation::save` and `Simulation::load`.
- [ADR 0006](0006-seeded-determinism.md) — why reloaded worlds must remain
  reproducible.
