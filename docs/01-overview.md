# 01 — Overview

## What Terra is

Terra is a single-player desktop planet simulator. A seed produces a world with
continents, ocean basins, tectonic plates, a climate system, drainage networks,
ice, soil and vegetation. The same world can be inspected from orbit, flown
through at aircraft altitude, or walked on foot.

The project is deliberately not a game yet. There is no economy, civilization,
or narrative layer. The long-term direction is a persistent inhabited world
whose cities, people and routines can eventually be placed on a stable,
queryable physical planet. Today the work is building the physical and visual
foundation for that future.

## What it does

- **Seeded planet generation.** A signed seed and grid frequency define a world.
  Initial continents, shelves, island chains and mountain relief are generated
  from layered value noise and eroded before tectonics begins.
- **Plate tectonics over deep time.** Plates rotate under mantle forcing,
  collide, spread, subduct and transform. Continental crust, oceanic crust,
  sediments, arcs and relief are stored as material columns.
- **Climate.** A four-season energy-balance model with insolation, albedo,
  greenhouse forcing, ocean heat transport, winds, moisture transport,
  orographic rainfall, snow, sea ice, lakes and vegetation.
- **Drainage.** Priority-flood depression filling produces an acyclic receiver
  graph. Basins, spillways, named reaches and outlets feed lakes, rivers and
  coastal discharge.
- **Multi-scale landscape.** A geology-conditioned macro surface, a nested
  regional erosion reconstruction, and canonical queries shared by terrain
  meshes, water, picking, collision and plant placement.
- **Appearance.** Independent orbital atlas, ecological land cover, physical
  material reflectance, seasonal snow and grounded ice.
- **Desktop exploration.** Orbit/aircraft/ground cameras, an atlas of 21 map
  layers, surface inspection, checkpoints, screenshots, reproducible visual
  fixtures, flight replays and Max-throughput benchmarks.
- **Headless tools.** The CLI advances worlds, saves/loads them, compares against
  archived scientific fixtures, and exports terrain surveys.

## What it is not

The project explicitly excludes, for now: full general-circulation ocean or
atmosphere dynamics, evolutionary biology, nations, economies, settlement
history, individual lives, a voxel cave world, reconstruction of real Earth
data, ray-traced global illumination, and a general-purpose game engine. The
immediate goal is an uninhabited planet that is physically coherent and
interesting to explore at every scale.

## The two ways to use it

### Desktop atlas

```sh
cargo run --locked --release -p terra-app
```

The app starts paused at a 12,000 km orbit. The atlas on the left controls time
speed, map layer, illumination, clouds, world generation and checkpoints. Camera
modes are **Orbit**, **Aircraft** and **Ground**. The displayed terrain may trail
the simulation; the atlas labels it as “Visible terrain” with its own time.

Key controls:

| Action | Control |
| --- | --- |
| Move (flight/ground) | `WASD` |
| Look (aircraft) | Mouse |
| Look (orbit/ground) | Right-drag |
| Pan globe | Left-drag in Orbit |
| Zoom | Scroll in Orbit/Aircraft |
| Return aircraft → orbit | `Esc` |
| Inspect surface | `Shift` + left-click |
| Pause/resume | `Space` |
| Toggle atlas | `Tab` |
| Fullscreen | `F11` |
| Screenshot | `F12` |

### Headless simulation

```sh
cargo run --locked --release -p terra-cli -- simulate \
  --seed 31742 --frequency 35 --years 1000000
```

The CLI prints the world time, cell count, geological steps, land fraction, sea
datum, mean temperature and CO₂. It can warm up, save, load, select weather
fidelity and compare against a legacy Kotlin CSV fixture. The `terrain`
subcommand exports 64 km survey grids and hillshades.

## Design principles

These are the invariants that explain most implementation choices.

1. **One planet.** Geometry, water, collision, navigation, picking and future
   structures are projections of one geographic state. Changing the observer’s
   representation must not change physical history.
2. **Separate scales.** Physical discretization, landscape reconstruction,
   mesh resolution, material resolution and object LOD are independent. The
   icosphere’s triangles must never define natural-colour boundaries.
3. **Separate lifetimes.** Bedrock, ice, water, soil, vegetation, seasonal
   appearance and weather have distinct dependencies. A climate change should
   not rebuild bedrock; a water change should not rebuild solid meshes.
4. **Canonical geography.** Positions are planet-fixed metres in `f64`.
   Rendering is camera-relative. Seeded worlds are deterministic and do not
   depend on job order or camera distance.
5. **Max is first-class.** Fast-forward must not rebuild a high-resolution world
   every step. Cheap coherent geometry/appearance remains available, and
   refinement resumes when the user pauses or slows down.
6. **Measure, don’t assume.** Visual work is accepted with fixed seeds, ages,
   camera poses, resolutions and captured images, alongside correctness and
   throughput measurements.

## Technology

| Layer | Choice |
| --- | --- |
| Language | Rust 2024 edition, pinned toolchain 1.99.0 |
| Math | `glam` 0.33, `DVec3` for geography, `Vec3` for rendering |
| Serialization | `serde` + `bincode` 2 |
| Desktop | Bevy 0.20 (wgpu backend), `bevy_egui` 0.43 |
| Shading | Bevy PBR + WESL material extensions |
| IDs | `uuid` v4 per generated world; `u64` revisions |
| CI | GitHub Actions: Linux headless check/test/clippy; macOS/Windows app check |

The renderer has been verified on macOS with Metal. Linux and Windows desktop
launches are compile-checked but are not the primary visual validation target.

## Where to go next

- New to the code: read [Architecture](02-architecture.md), then
  [Simulation core](03-simulation-core.md) and [Landscape layer](04-landscape.md).
- Working on visuals: start with [Desktop application](05-rendering-app.md) and
  the visual lab flag table in [CLI and tools](06-cli-and-tools.md).
- Working on physics: read [Simulation core](03-simulation-core.md) and the
  relevant results in [Project history](09-history-and-results.md).
- Looking for current limitations and the next workstream: see
  [Project history § Current limitations](09-history-and-results.md#5-current-limitations).
