# 0004 — Physical, canonical and display states are distinct

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `terra-core` simulation and snapshots; `terra-landscape` reconstruction
and canonical queries; `terra-app` streaming, picking, collision and UI;
`terra-cli` output

## Context

Terra keeps three representations of the same planet, and they change at
different rates. Collapsing them is tempting: the physical mesh already has a
bed, the canonical surface already has a query for every point, and the
renderer already has a mesh for every visible tile. But each solves a different
problem, and a “cleanup” that makes one authoritative silently changes worlds,
palettes or what the user is looking at.

The distinction is already implicit in the layering and in the invariants in
[`docs/02-architecture.md`](../02-architecture.md) and
[`docs/04-landscape.md`](../04-landscape.md). This record makes it a rule for
future changes, because it is the most likely invariant to be undone by a
convenience refactor.

## Decision

The three states exist and are not interchangeable:

| State | Owner | What it is |
| --- | --- | --- |
| **Physical** | `terra-core` | The mutable `Simulation` and its immutable `WorldSnapshot`: mesh, bed, geology, drainage, climate, sea datum and water inventory |
| **Canonical** | `terra-landscape` | Deterministic reconstructed geography queried from one snapshot: `bed_m`, `solid_m`, `ground_at`, `water_at`, normals and ecology/rooting |
| **Display** | `terra-app` | The committed LOD cut, its textures, its revision keys and the snapshot and time it was built from |

The rules are:

1. Only `terra-core` advances physical state. Derived reconstruction and display
   never write back into geology, climate or the bed.
2. Canonical queries are a pure function of the snapshot and reconstruction
   versions. They use the one shared interpolation rule and do not depend on
   worker scheduling, camera pose or cache residency. Geometry, water, collision
   and plant placement use them as the common surface
   ([`crates/terra-landscape/src/surface.rs`](../../crates/terra-landscape/src/surface.rs)).
3. A committed cut keeps its own snapshot and time. `TerrainView::world()` and
   `TerrainView::published_at()` are the only honest answers to “what is drawn”;
   never pair the newest `Atlas` snapshot with older geometry
   ([`crates/terra-app/src/terrain_render.rs`](../../crates/terra-app/src/terrain_render.rs)).
   The UI must show the displayed time separately from the simulation time
   ([`crates/terra-app/src/ui.rs`](../../crates/terra-app/src/ui.rs)).
4. Picking may hit the drawn cut for what is actually visible, but it must not
   treat a tile-local flat normal as the canonical surface. Use the canonical
   query for stable placement and collision, and the tile hit for the drawn
   surface.
5. Presentation-only inputs (seasonal snow, sea ice, palette) may change
   appearance or water classification. They must not change the physical bed or
   solid height.

## Rejected alternatives

- **Render directly from the physical mesh.** It removes the cube-sphere
  reconstruction, forces coastlines and materials to follow icosphere triangles,
  and gives up the LOD and landform vocabulary the renderer depends on.
- **Let reconstruction or display correct the physical bed.** It breaks “one
  planet”: geology would depend on camera detail and cache state, and `terra-cli`
  and the desktop would diverge.
- **Treat the newest published snapshot as the drawn one.** It relabels old
  geometry with a newer time, making picks, heights and the UI lie during lag.
- **Use one surface type everywhere, including tile hits.** Tile normals are flat
  per triangle and depend on LOD, so placement and collision would move when the
  camera moves.
- **Add a renderer-only elevation tweak outside the reconstruction.** It makes the
  drawn surface disagree with canonical queries and collision.

## Consequences

- Three representations must be kept consistent through snapshot and revision
  keys rather than through shared mutable state.
- Display may legitimately lag; the UI and capture code pay for carrying two
  times and must never merge them.
- Canonical queries become a load-bearing contract: changing them changes
  picking, collision, plant placement and visual output together.
- Some duplication is accepted on purpose: the same reconstruction is expressed
  as queries and as meshes.

## Verification or follow-up

- Canonical/tile agreement and shared-edge tests live beside the code, for
  example `shared_positions_and_collision_at_fixed_revision` and
  `every_cube_seam_shares_mixed_resolution_positions_and_ice_normals` in
  `crates/terra-landscape/src/surface.rs`. Run them with
  `cargo test --locked -p terra-landscape surface::`.
- Display lag and the two-time UI are enforced by review, not by a single test.
  Any change that reads an `Atlas` snapshot for drawn geometry needs review
  against `TerrainView::world()`.
- Revisit if a new derived product (for example a future edit or structure
  system) needs to be authoritative; that requires a new state category and an
  ADR, not a silent promotion.

## Links

- [`docs/02-architecture.md`](../02-architecture.md) — layering, publication
  pipeline and revision scopes.
- [`docs/04-landscape.md`](../04-landscape.md) — macro/regional reconstruction and
  canonical queries.
- [`docs/05-rendering-app.md`](../05-rendering-app.md) — streaming, committed cut
  and picking.
- [`crates/terra-core/src/simulation.rs`](../../crates/terra-core/src/simulation.rs)
  — physical orchestration and snapshot publication.
- [`crates/terra-landscape/src/surface.rs`](../../crates/terra-landscape/src/surface.rs)
  — canonical façade.
- [`crates/terra-app/src/terrain_render.rs`](../../crates/terra-app/src/terrain_render.rs)
  — displayed cut, staging and commit.
- [ADR 0005](0005-revision-lifetimes.md) — how the three states stay in sync
  without rebuilding everything.
