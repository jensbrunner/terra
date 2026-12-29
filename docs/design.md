# Design

## The decision (29 December 2026)

The first Rust version drew the planet with Bevy, from tiles reconstructed on the CPU.
Three paths were compared after running it on Windows (RTX 5070, 4K).

| | Evolve | Rebuild above the simulation | Start over |
| --- | --- | --- | --- |
| Simulation core | keep | keep | rewrite |
| Landscape and renderer | improve | replace | replace |
| Main problem | CPU tiles took 5–30 s to settle a view; every feature fought the engine's scene model | must rebuild streaming, sky and controls | throws away the best part |

**Chosen: rebuild everything above `terra-core`.** (The core was replaced later the same day, see below.) The simulation was fast (2.4 million
years a second), tested, and already produced plates, climate and drainage worth
looking at. The renderer was the opposite: flat colour from orbit, blurred hills and
low-poly trees close up, after a long wait.

The riskiest assumption was that a GPU could generate *all* terrain on demand, from
planet to pebble, with no seams and no wait. A prototype settled it: 1,600 tiles,
a complete orbit-to-ground view, generate in about 0.15 s and draw in 1–3 ms.

Why no engine: planet-scale precision, on-demand geometry, one sky from orbit to ground
and headless capture are the whole project, and a general engine helps with none of them.
`wgpu` and `winit` are enough. The release build takes seconds, which keeps the loop short.

Then the goal became to watch a planet change, and the old core could not do that: it needed
minutes for 200 million years and slowly lost its continents. It was replaced by one more than
ten times faster that can live for ever. Its bit-exact parity with an older version went too:
nobody looking at the planet could tell.

## Pipeline

```
terra-core          a planet's life: plates, crust, climate, ice, plants (simulation.md)
   │ moments, one every 4 million years
life.rs             lives a little ahead of the watcher, and saves the planet on closing
   │ two neighbouring moments
epoch.wgsl          any instant between them as 6 × 1024² maps (10 km), about 1 ms (film.rs)
   │        └────── globe.wgsl: the planet while time moves; plates.wgsl: plates laid over it
bake.rs             when time stops: rain-fed rivers cut the same land. About 7 s with the ice, cached.
ice.rs              glaciers over that land: the last ice age, and those that pass while one watches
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
- **Moving time.** Fading between two moments makes continents dissolve and reappear. Instead each
  texel asks which terranes lie around it, turns back to where that rock was at both moments, and
  blends what it finds there. So continents slide, at any speed. The finer
  landscape is noise in the rock's own frame (`home.wgsl`, painted once), and moves along.
- **The globe while time moves** is one sphere shaded from those maps into the same buffers as
  the ground, so light, sea and air are shared. Making the tiles again every frame would cost far
  more and show nothing extra from that high. Clouds are thinned to a veil: weather has no meaning
  at twenty million years a second, and it hid the continents.
- **One definition of the land.** The bake reads its uplift target back from the maps on screen, so
  the carved world is the one that was being watched.
- **Bake.** Land is pulled toward that target while an implicit stream-power solver cuts it toward
  each river's outlet, from coarse to fine. Rivers are weighted by simulated rainfall.
- **Ice.** Glaciers use the grid and the downhill routing of the rivers. In each step snow falls and
  melts by `climate::snow_left`, the rule the simulated ice sheets follow too; the thickness at which
  ice yields is worked out from the margin inward; then ice moves from the top down, mass conserved. It
  wears its bed by how fast it slides, hardly at all where it is frozen to it, and drops rubble where
  it melts. Ice comes out of the sea, whose level follows. Then water runs over what is left: hollows
  become lakes (rivers drawn wide and level), valleys below the sea become fjords, and rivers start at
  the snouts. Below 10 km `terrain.wgsl` widens valleys by how much ice has worn them, and fills them
  with today's ice from the floor up, so peaks stand out of it. Worn crust rises again over 700,000
  years, so old marks fade and ice never grinds a land flat.
- **Living land.** At a pace of ice ages the landed world grows older on threads of its own (`Ages` in
  `app.rs`). Each new state brings new maps; tiles and plants are made again a few each frame.
- **Seasons** (`season.wgsl`) are laid over the picture: snow, autumn, bare trees, sea ice. Planting
  goes by the yearly mean alone.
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
- **Stopping and landing.** `app.rs` has three stages: the film; the film while tiles of the
  carved world arrive behind it; the carved world. Rivers are carved on most of the processor in some 4 s; only the first pass floods hollows, because
  after it the land has none and sorting by height gives the same answer on all threads. One
  renderer lives all along and only its maps are exchanged, so nothing fades to black. Below
  280 km the film is too coarse, so descent waits there until the ground is ready.
- **The pace of time.** `pace.rs` maps one slider to seconds per second, from 1 to 20 million years, on
  an uneven logarithmic scale. Sun and clouds follow it to a few hours a second. Beyond that days would
  flicker, so the sun settles on a clear morning wherever one looks; the seasons swing its height until
  years would flicker. Above 5,000 years a second the globe is drawn from the film and the camera is
  lifted to orbit; below, the carved world stays, because land moves less than one can see.
- **No way back.** Time only moves forward, so nothing is recorded: ten moments ahead of the watcher are
  held in memory. The save file is those moments and the planet at their end, about 7 MB. The first
  version filmed a planet's whole history from lava on, 300 MB each, with a timeline to scrub. That
  was a misunderstanding of what the project is for, and went.
- **River courses.** `rivers.rs` lays meanders along each river: turns are counted from the mouth, so
  they run on from curve to curve, and calm down before the sea or a larger river. Points that
  hardly change the line are left out. At most 1.1 million cells hold a river.
- **Solid things.** `near.wgsl` reads the groves around the camera and returns trunks and boulders
  within 24 m, so what blocks is what is drawn. `pilot.rs` pushes the walker out of them.
- **Sound.** `ear.rs` works out what is around the listener: the climate maps give trees and weather,
  and three spots a frame are sounded for sea and rivers within 600 m. `sound.rs` makes it all from
  noise and tones while it plays. No recordings, so nothing loops and nothing needs a licence.
- **Walking.** The GPU evaluates the ground under the camera each frame and the answer comes
  back a frame or two later with its slope, so the CPU needs no copy of the terrain.
