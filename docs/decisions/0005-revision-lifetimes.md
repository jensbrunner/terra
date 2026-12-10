# 0005 — Revision keys define independent one-way resource lifetimes

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `terra-landscape` revision, surface, regional and appearance modules;
`terra-app` build cache, terrain streaming and orbital atlas

## Context

A snapshot changes for many reasons: a geological step, grounded ice growth, a
lake level, seasonal snow, a palette edit. Rebuilding all derived resources on
every publication is simple but makes weather repaint bedrock and makes Max
unusable. Keying everything on the snapshot pointer is equally wrong: a
field-only refresh would throw away valid geometry.

The revision hierarchy exists so each resource has a narrow, explicit set of
causes. It is easy to widen accidentally by adding a field to one hash, or to
bypass by comparing snapshots or clearing a cache by hand. Because that would
not fail a compile, it needs a decision record.

## Decision

Derived resources are keyed by the four identities in
[`crates/terra-landscape/src/revision.rs`](../../crates/terra-landscape/src/revision.rs),
with a one-way containment hierarchy:

```text
BedKey → SolidKey → WaterKey
                 └→ AppearanceKey
```

| Key | Contains | May invalidate |
| --- | --- | --- |
| `BedKey` | world UUID, `geography_revision`, sea-datum bits, `GENERATOR_VERSION` | Macro terrain, regional morphology, solid geometry |
| `SolidKey` | `BedKey`, grounded-ice hash, binned-runoff regional climate hash | Solid meshes, normals, collision |
| `WaterKey` | `SolidKey`, lake-depth and stream-eligibility hash | Water meshes and water queries |
| `AppearanceKey` | `SolidKey`, quantized field hash, `PALETTE_VERSION` | Vertex colours, orbital atlas, material detail |

The rules are:

1. A downstream key always embeds its upstream key. A change at one level
   invalidates everything built from it; a change confined to a later level
   cannot invalidate an earlier one.
2. Climate alone does not invalidate bedrock. Snow, sea ice, temperature and wind
   do not move solid geometry; grounded ice and the binned runoff that drives
   regional morphology do. Lakes and stream eligibility affect water, not solid.
   Lake depth is deliberately absent from the appearance hash; liquid lakes
   repaint through the water pass.
3. The quantized field list in `Revisions::of` is part of the appearance
   contract. Adding, removing or re-binning a field changes when appearance
   invalidates, so bump `PALETTE_VERSION` in
   [`crates/terra-landscape/src/appearance.rs`](../../crates/terra-landscape/src/appearance.rs)
   with it. Change reconstruction behaviour by bumping `GENERATOR_VERSION` in
   [`crates/terra-landscape/src/surface.rs`](../../crates/terra-landscape/src/surface.rs).
4. Consumers select the narrowest key that actually covers their inputs. The
   renderer must not clear a cache, compare `Arc` pointers or inspect snapshot
   age to force a rebuild.
5. Revision keys are in-process cache identity only. `DefaultHasher` is not
   stable across Rust versions and `world_id` is a random UUID. A feature that
   must survive a save needs an explicit stable record in the snapshot or
   checkpoint, never a revision hash.

## Rejected alternatives

- **One global revision for everything.** Any snow change repaints and rebuilds
  bedrock, destroying the Max budget and making seasonal weather cost geological
  work.
- **Key on the snapshot pointer or publication time.** A field-only refresh
  rebuilds solid meshes, and the result depends on worker scheduling rather than
  content.
- **Hash unquantized floating-point values.** Numerical noise repaints every
  frame and defeats cache reuse while adding no visible change.
- **Use a revision hash as a durable feature or save ID.** It is not stable across
  builds or runs, and reloaded worlds would lose identity.
- **Derive appearance from the water key.** Lake changes would repaint land
  colour, and the dependency graph would no longer be one-way.
- **Clear or evict caches to “fix” a stale look.** It hides a missing key input
  and converts a deterministic contract into timing-dependent behaviour.

## Consequences

- Every new derived resource must be assigned to a key, and every new visual input
  must be classified before it is hashed.
- Palette and reconstruction changes require version bumps; forgetting one
  produces stale caches within a session, not a compile error.
- The narrow keys allow weather, lakes and palette to update independently, at
  the cost of maintaining four identities and their tests.
- Eviction or cache pressure can still change performance and which resources are
  resident. It must never change sampled world content.

## Verification or follow-up

- The hierarchy and quantization are stated in the module docs and in
  [`docs/07-data-formats.md`](../07-data-formats.md) §5; the tests around
  `crates/terra-landscape/src/surface.rs` and `revision.rs` exercise fixed-key
  reuse and shared geometry. Run the revision tests with
  `cargo test --locked -p terra-landscape revision::`.
- No test proves that every future field was assigned to the right key. That part
  is reviewed, and reviewers audit for drift.
- Revisit if a fifth resource lifetime is proposed, or if a cache bug is found
  that cannot be explained by a missing key input.

## Links

- [`docs/02-architecture.md`](../02-architecture.md) — revision-scoped lifetimes.
- [`docs/04-landscape.md`](../04-landscape.md) — where the keys are consumed.
- [`docs/07-data-formats.md`](../07-data-formats.md) — key fields, quantization
  and the in-process caveat.
- [`crates/terra-landscape/src/revision.rs`](../../crates/terra-landscape/src/revision.rs)
  — key definitions and `Revisions::of`.
- [ADR 0004](0004-physical-canonical-display.md) — why the three states exist.
