# Design

## The decision (29 December 2026)

The first Rust version drew the planet with Bevy, from tiles reconstructed on the CPU.
Three paths were compared after running it on Windows (RTX 5070, 4K).

| | Evolve | Rebuild above the simulation | Start over |
| --- | --- | --- | --- |
| Simulation core | keep | keep | rewrite |
| Landscape and renderer | improve | replace | replace |
| Main problem | CPU tiles took 5–30 s to settle a view; every feature fought the engine's scene model | must rebuild streaming, sky and controls | throws away the best part |

**Chosen: rebuild everything above `terra-core`.** The simulation was fast (2.4 million
years a second), tested, and already produced plates, climate and drainage worth
looking at. The renderer was the opposite: flat colour from orbit, blurred hills and
low-poly trees close up, after a long wait.

The riskiest assumption was that a GPU could generate *all* terrain on demand, from
planet to pebble, with no seams and no wait. A prototype settled it: 1,600 tiles,
a complete orbit-to-ground view, generate in about 0.15 s and draw in 1–3 ms.

Why no engine: planet-scale precision, on-demand geometry, one sky from orbit to ground
and headless capture are the whole project, and a general engine helps with none of them.
`wgpu` and `winit` are enough. The release build takes seconds, which keeps the loop short.

## Pipeline

```
terra-core          24,500 cells: plates, crust, climate, ice, rivers
   │ snapshot
bake.rs             6 × 1024² cube-sphere maps (~10 km): ranges along plate boundaries,
   │                rain-fed rivers cutting valleys. 10–15 s once, cached on disk.
rivers.rs           the drainage network as smooth curves, binned per map cell
massif.rs           one 49 km mountain landscape, eroded once and tileable
   │
terrain.wgsl        everything below 10 km: river valleys, massif, gullies, roughness
   │
tile.wgsl           256² samples per tile into texture arrays, plus height ranges
   │                for the CPU quadtree (planet.rs)
geometry.wgsl       tile grid that morphs continuously between levels
   │
cull → shadow → ground → clouds → waves → mirror → light → expose → taa → post      (render.rs)
```

- **Cube sphere, equal angles.** Texels are nearly the same size everywhere.
- **Bake.** Land is pulled toward an uplift target (simulated bed plus ranges where plates
  converge) while an implicit stream-power solver cuts it toward each river's outlet, from
  coarse to fine. Rivers are weighted by simulated rainfall.
- **Massif.** Below 10 km, noise never looks drained. `massif.rs` grows a landscape whose
  channel slopes follow drained area and whose hillsides stop at the angle of rest. That angle varies by place and direction;
  a constant one gave eight-sided facets with dead-level crests. The
  shader lays turned copies around jittered points and keeps the lowest, so valleys stay
  open and the seams become divides. It only ever adds height to the baked valley floor.
- **Rivers.** Each reach cuts, or raises, the land around it. The terms are combined with
  min and max so they are continuous; picking "the nearest river" once made cliffs.
  `river_at` swings a reach into loops about 13 widths long, less in rugged land, then measures
  the distance to the bent line again; without that second step rivers break into pools.
- **Detail.** Below 250 m an erosion filter cuts gullies down the slope left by the octave
  before, and bare rock gets ledges.
- **Materials.** `materials.wgsl` paints seven tileable textures at startup. The ground
  shader mixes them by slope, temperature, rain, ice and drainage, and repeats each at
  4, 32 and 256 m so detail never runs out.
- **Plants and stones.** Tiles of three fixed levels own groves of 4096 candidate spots.
  `plant.wgsl` fills each once, on the drawn surface, using `cover.wgsl`, the same rules that
  colour the ground, so a wood and its floor always agree. `cull.wgsl` sorts them every
  frame into indirect draws: meshes to 240 m, then cards showing one of 64 captured views,
  then `crowns.wgsl` paints the same trees
  on the ground by running the planting rule per pixel, and past some 8 km only canopy colour is left.
  `plant.wgsl` and `crowns.wgsl` hold the same rule and must change together. From 1.5 km on `geometry.wgsl` lifts wooded ground to
  treetop height with the same cover rules, so the trees sink into the wood and no edge shows.
  The lift is drawn only: walking, planting and shadows use the bare ground. Models are grown in `plants.rs`.
- **Levels.** A tile splits when closer than three of its edges. Each vertex carries its
  height and its parent's, and slides between them with distance, so there are no seams or pops.
- **Precision.** The CPU works in `f64`. Tiles store their centre relative to the camera
  and the exact noise cell of every octave, so detail is the same at any distance from
  the planet's centre.
- **Sky.** One ray march through a multiple-scattering atmosphere serves every altitude.
- **Sea.** `ocean.rs` keeps three tiling wave maps (`waves.wgsl`) and three charts around the
  camera with depth, distance to the shore and open water nearby (`shore.wgsl`, a jump flood).
  `sea.wgsl` adds breakers whose phase is that distance, and finds the surface by marching a
  thin slab around sea level, so there is no water mesh. Beyond 9 km or above 6 km it is the
  still sphere. Waves smaller than a pixel become roughness instead of noise. Reflections come
  from a small picture of the sky with its clouds (`mirror.wgsl`), then a short search on screen.
  The two sides of a crest must use the same wave number, or a crack of dark specks appears.
- **Clouds.** `weather.wgsl` paints a planet map of cover, height and ice cloud from
  simulated rain, plus tileable 3D noise. `march.wgsl` marches it, at half
  size for the view and very small for reflections, with long strides through clear air. Where a pixel is wider than the noise, density becomes a veil
  whose opacity equals the cover, so orbit and ground agree. `cloud_shadow` shades the land.
  The noise repeats every 8 and 32 km; a slow shift of each copy keeps that from showing as a
  weave. The shift must be slow, or it smears clouds into curls, and computed, or it
  shows the 256 steps of texture filtering as blocks.
- **Upscaling.** About 1440 lines are shaded with sub-pixel jitter and accumulated at
  output resolution.
- **Changing worlds.** `app.rs` builds a second `Renderer` on its own thread, from simulation
  to settled tiles, and swaps it in behind a short fade. `ui.rs` draws the interface with egui.
- **Walking.** The GPU evaluates the ground under the camera each frame and the answer comes
  back a frame or two later with its slope, so the CPU needs no copy of the terrain.
