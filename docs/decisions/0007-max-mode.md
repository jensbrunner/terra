# 0007 — Max mode is a first-class degraded representation

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `terra-app` terrain streaming, atlas, atmosphere, shadows, clouds,
vegetation, UI and replay; `terra-landscape` cut selection and atlas sampling;
`terra-core` Representative climate fidelity

## Context

Max is a throughput mode: it lets the user fast-forward geological time while
keeping a coherent planet on screen. It is not an error state, a benchmark-only
path or a licence to show nothing. The cheapest way to add a feature is often to
make it unconditional, which quietly makes Max slower or unusable; the cheapest
way to keep Max fast is to disable rendering, which makes the mode useless.

The current budget — six level-zero roots, a coarse atlas, no plants, no clouds
and no flight shadow anchoring — is visible in several modules. Because each
module gates independently, an agent can add a feature and forget its fallback.
This record makes the degraded representation a standing requirement.

## Decision

Max is a supported, deliberately degraded representation with a coherent cheap
fallback:

1. The terrain cut collapses to the six level-zero roots; no LOD selection is
   requested. The coarse 64-texel atlas is used
   ([`crates/terra-app/src/terrain_render.rs`](../../crates/terra-app/src/terrain_render.rs),
   [`crates/terra-app/src/orbital.rs`](../../crates/terra-app/src/orbital.rs)).
2. The previous compatible cut stays visible while the root batch is prepared. A
   missing or expired batch falls back to roots through `coarse_recovery`; it must
   not leave blank or half-textured patches.
3. Vegetation entities are absent, clouds are suspended, and aircraft shadow
   cascades are not re-anchored; the atmosphere uses the lookup path with a fixed
   aerial range ([`crates/terra-app/src/vegetation.rs`](../../crates/terra-app/src/vegetation.rs),
   [`crates/terra-app/src/clouds.rs`](../../crates/terra-app/src/clouds.rs),
   [`crates/terra-app/src/lighting.rs`](../../crates/terra-app/src/lighting.rs)).
4. Ground refinement is suspended, and the UI says so rather than offering a
   control that silently does nothing.
5. Simulation fidelity is `Representative`, not `Weather`
   ([`crates/terra-app/src/worker.rs`](../../crates/terra-app/src/worker.rs)).
   Max is measured by simulated years per second, with display and GPU cost
   reported separately.

The standing rule: **no feature may make Max unusable without an explicit
decision.** A high-resolution feature needs either a cheap coherent fallback or a
documented suspension, visible in the UI and recorded here or in a superseding
ADR. “Turn it off at all speeds” is not a fallback.

## Rejected alternatives

- **Keep the refined cut at Max.** It defeats the throughput purpose and starves
  the worker with tile builds the user cannot see.
- **Hide or black out the planet while catching up.** It makes the mode look
  broken and removes the visual confirmation that the world is still evolving.
- **Render a new feature unconditionally.** Vegetation, clouds or per-frame
  shadows at Max can dominate the frame and make the mode unusable.
- **Silently ignore camera or selection input.** Controls that appear active but
  do nothing are worse than an explicit “suspended at Max” message.
- **Treat Max as a test-only path.** It is a user-facing mode; a fallback that
  only works in benchmarks is not a fallback.
- **Measure only the refined path.** Performance claims at Max must use the Max
  fixture and report display time separately from simulated throughput.

## Consequences

- Every new visual feature has two paths: full detail and a Max fallback or an
  explicit suspension. This is ongoing design cost.
- Max fidelity is visibly coarse: root geometry, a small atlas and missing
  vegetation/clouds are expected, not regressions.
- The UI must communicate suspension state so the mode remains trustworthy.
- The Max benchmark becomes part of the evidence for any feature that touches
  streaming, shading or placement.

## Verification or follow-up

- `cargo run --locked --release -p terra-app -- --benchmark-window flight`
  runs the Max window and references the expected throughput in
  [`docs/09-history-and-results.md`](../09-history-and-results.md). Record the
  command and the simulated-rate/display split in the session result.
- Gating is reviewed per module; there is no test that proves every future
  feature has a Max path. The UI’s suspension message and the replay run are the
  current checks.
- Revisit if a feature cannot meet the rule. Write a superseding ADR that states
  the new Max budget; do not quietly raise the cost.

## Links

- [`docs/02-architecture.md`](../02-architecture.md) — what changes at each
  fidelity and the Max description.
- [`docs/05-rendering-app.md`](../05-rendering-app.md) — streaming, atmosphere,
  clouds, vegetation and UI gates.
- [`docs/09-history-and-results.md`](../09-history-and-results.md) — Max
  measurements and their limits.
- [`crates/terra-app/src/terrain_render.rs`](../../crates/terra-app/src/terrain_render.rs)
  — root cut, coarse recovery and display lag.
- [`crates/terra-app/src/replay.rs`](../../crates/terra-app/src/replay.rs) — Max
  benchmark driver.
- [ADR 0004](0004-physical-canonical-display.md) — why the drawn cut can lag.
