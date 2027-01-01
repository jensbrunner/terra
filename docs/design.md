# Design

## The decision (29 December 2026)

The first Rust version drew the planet with Bevy, from tiles reconstructed on the CPU.
Three paths were compared after running it on Windows (RTX 5070, 4K).

| | Evolve | Rebuild above the simulation | Start over |
| --- | --- | --- | --- |
| Simulation core | keep | keep | rewrite |
| Landscape and renderer | improve | replace | replace |
| Main problem | CPU tiles took 5–30 s to settle a view; every feature fought the engine's scene model | must rebuild streaming, sky and controls | throws away the best part |

**Chosen: rebuild everything above the simulation.** (The core was replaced later the same day, see below.) The simulation was fast (2.4 million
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

## Shape

    planet ──moments──▶ globe ──height, climate──▶ land ──maps──▶ tiles ──▶ frame
    deep time           any instant                rivers, ice    ground    passes

State lives on the left. Everything to the right is worked out from it and can be thrown away.

| Crate | Holds | Knows nothing of |
| --- | --- | --- |
| `terra-world` | the sphere, the laws both scales obey, the planet, the land, their files | graphics, windows |
| `terra-render` | the card, the shaders, the globe, tiles, plants, sea, sky, the frame | windows, sound, who watches |
| `terra` | clock, journey, pilot, ear, sound, panel, window; and `look`, for pictures and measurements | |

- **The land has a state of its own** (`Land`: bed, ice, rubble, wear, warmth, rain, rock, cover).
  Carving and ice change it; `Land::maps()` draws it up for the card. The file on disk is the land,
  so what ice did while one watched is still there on the next visit, and lakes, which are found last,
  never turn into ground.
- **One sphere.** `sphere.rs` and `sphere.wgsl` alone know how cells lie on the cube.
- **One place for shared numbers.** Constants that shaders and Rust both need are written into the
  shaders from Rust. Maps have named fields on both sides, bindings are matched by name, and tests
  compare the layout of every shared struct.

## Pipeline

```
terra-world/planet  a planet's life: plates, crust, climate, ice, plants (simulation.md)
   │ moments, one every 4 million years
life.rs             lives a little ahead of the watcher, and saves the planet on closing
   │ two neighbouring moments
epoch.wgsl          any instant between them as 6 × 1024² maps (10 km), about 1 ms (painter.rs)
   │        └────── globe.wgsl: the planet while time moves; plates.wgsl: plates laid over it
carve.rs            when time stops: rain-fed rivers cut the same land. About 7 s with the ice, kept.
ice.rs              glaciers over that land: the last ice age, and those that pass while one watches
rivers.rs           the drainage network as smooth curves, binned per map cell
massif.rs           one 49 km mountain landscape, eroded once and tileable
   │
wear.wgsl           land below 10 km worn down by water, a tile at a time (worn.md)
   │
terrain.wgsl        the ground: worn land with rivers, ice, sand and roughness on it
   │
tile.wgsl           256² samples per tile into texture arrays, plus height ranges
   │                for the quadtree (tree.rs)
geometry.wgsl       tile grid that morphs continuously between levels
   │
cull → shadow → ground → clouds → waves → mirror → light → expose → taa → post
```

The renderer's `lib.rs` is the frame: it binds the parts to one another and lists the passes. Each
part (`tiles`, `shadows`, `sky`, `light`, `post`, `globe`, and `flora` and `ocean`) owns its layouts,
pipelines, images and drawing.

- **Cube sphere, equal angles.** Texels are nearly the same size everywhere.
- **Moving time.** Fading between two moments makes continents dissolve and reappear. Instead each
  texel asks which terranes lie around it, turns back to where that rock was at both moments, and
  blends what it finds there. So continents slide, at any speed. The finer
  landscape is noise in the rock's own frame (`home.wgsl`, painted once), and moves along.
- **The globe while time moves** is one sphere shaded from those maps into the same buffers as
  the ground, so light, sea and air are shared. Making the tiles again every frame would cost far
  more and show nothing extra from that high. Clouds are thinned to a veil: weather has no meaning
  at twenty million years a second, and it hid the continents.
- **One definition of the land.** Landing reads the land back from the maps on screen, so
  the world one lands on is the one that was being watched.
- **Rivers of the globe.** `living.wgsl` works out, for each moment of the planet, what rivers have taken from the
  land and added to it, on the card ([living.md](living.md)). Landing only opens the river beds and adds the ice.
- **Ice.** Glaciers use the grid and the downhill routing of the rivers. In each step snow falls and
  melts by `climate::snow_left`, the rule the simulated ice sheets follow too; the thickness at which
  ice yields is worked out from the margin inward; then ice moves from the top down, mass conserved. It
  wears its bed by how fast it slides, hardly at all where it is frozen to it, and drops rubble where
  it melts. Ice comes out of the sea, whose level follows. Then water runs over what is left: hollows
  become lakes (rivers drawn wide and level), valleys below the sea become fjords, and rivers start at
  the snouts. Below 10 km `terrain.wgsl` widens valleys by how much ice has worn them, and fills them
  with today's ice from the floor up, so peaks stand out of it. Worn crust rises again over 700,000
  years, so old marks fade and ice never grinds a land flat.
- **Living land.** At a pace of ice ages the landed world grows older on a thread of its own (`Ages` in
  `journey.rs`). Each new state brings new maps; tiles and plants are made again a few each frame.
  With it river loops wander down their valleys (`rivers.rs`), and woods burn, grow again, and give way to
  grass in the cold (`Land::grow_woods`).
- **Dunes** wander at a pace of months. Each tile is told how far its dunes have got (`TileTree::blow`), and sandy
  tiles are drawn anew a few each frame, one state after the other so that neighbours match.
- **Seasons** (`season.wgsl`) are laid over the picture: snow, autumn, bare trees, sea ice. Planting
  goes by the yearly mean alone.
- **Worn land.** What one sees from the air and on foot is worn down on the card while flying ([worn.md](worn.md)).
  The massif below gives it its ranges, and is still the whole ground of the first levels and along the cube's edges.
- **Massif.** Below 10 km, noise never looks drained. `massif.rs` grows a landscape whose
  channel slopes follow drained area and whose hillsides stop at the angle of rest. That angle varies by place and direction;
  a constant one gave eight-sided facets with dead-level crests. The
  shader lays turned copies around jittered points and keeps the lowest, so valleys stay
  open and the seams become divides. It only ever adds height to the valley floor.
  There are four kinds: young and icy, old and worn, dry tables, drenched ribs. `kinds_at` chooses by ice, rain, warmth and
  relief. All grow around the same trunk valleys, so a mean of two kinds is a landscape as well, and one passes into the next.
- **Rivers.** Each reach sets a ceiling over the land, which climbs away from the water as a valley side does, and a floor,
  which falls away as a gentle skirt; the land is held between the lowest ceiling and the highest floor. The least and the
  greatest of slopes are never steeper than those slopes, so no wall can come of it. Picking "the nearest river" made
  cliffs, and so did a mean of river levels weighted by closeness: it is continuous, but between two rivers at
  different heights it flips from one to the other within a few metres. Levels are read where a river really runs, after its bends.
  Large rivers on level ground take their bends from a simulated one (`meander.rs`, [living.md](living.md)), and side
  streams meet them where they really run. The others `river_at` swings into loops about 13 widths long, less in rugged land, then measures
  the distance to the bent line again; without that second step rivers break into pools.
- **Torn ground.** `look walls` searches for sudden steps and looks closer at each: a tear keeps its height at any scale,
  what is only steep loses it. Two rules keep ground whole. Limit how steep a blend can get, not only
  that it is continuous. And whatever steers the gullies needs a slope without jumps, for they turn with it.
- **Maps.** `nature_at` reads climate, soil and height with a cubic filter, and noise bends the edge of
  the ice. Read linearly, the cells of the maps showed as facets on ice sheets.
- **Lowlands.** Where the land is neither mountain nor ice, folded noise from 8 km to 1 km makes
  rounded hills between narrow hollows, in patches. Hollows stay shallow near the sea.
  Downs are country of smaller knolls, 250 m to 1 km across, open on top and wooded in the hollows.
- **Detail.** Below 250 m an erosion filter cuts gullies down the slope left by the octave
  before, and bare rock gets ledges.
- **Rock.** Hard and soft beds, tilted and folded, stand out from a face by turns, and joints break it into blocks,
  each tilted its own way. A block's height is a mean in which the nearest counts nearly alone; choosing the nearest
  outright left combs of teeth. Colour follows the same beds. Lichen and moss grow where it rains.
- **Dunes.** In the driest warm lowlands three sizes of dune ride on each other. Each is a train of waves with bent crests, a
  long side to the wind and a lee side at the angle at which sand slides. The brink is only as sharp as a tile can show.
  Whatever one size does to the next must be nothing at the foot of a lee side, where the next wave begins, or a wall stands there.
- **Glaciers.** Lines of equal depth run along a valley glacier as its ice does, so rubble lies in bands along them, at
  the rim and further in. Crevasses cross stretched ice.
- **What the ground is** travels in one number, `Surface.crease`: -1 to 1 from gully to crest, -2 to -3 sand from the foot of a
  dune to its crest, 3 to 4 ice from clean to covered in rubble.
- **Materials.** `materials.wgsl` paints nine tileable textures of 2048 texels at startup,
  among them drawn blades of grass, leaf litter and bark. The ground
  shader mixes them by slope, temperature, rain, ice and drainage, and repeats each at
  4, 32 and 256 m so detail never runs out.
- **Plants and stones.** Tiles of three fixed levels own groves of 4096 candidate spots.
  `plant.wgsl` fills each once, on the drawn surface, using `cover.wgsl`, the same rules that
  colour the ground, so a wood and its floor always agree. `cull.wgsl` sorts them every
  frame into indirect draws: fine meshes to some 40 m, plain ones to 170 m, then cards showing one of 64
  captured views, then `crowns.wgsl` paints the same trees
  on the ground by running the same planting rule per pixel, and past some 8 km only canopy colour is left.
  Both take what makes a tree from `planting.wgsl`. From 1.5 km on `geometry.wgsl` lifts wooded ground to
  treetop height with the same cover rules, so the trees sink into the wood and no edge shows.
  The lift is drawn only: walking, planting and shadows use the bare ground. Models are grown in `plants.rs`:
  limbs carry masses of leaves, and each spray is darkened by how little sky those masses leave it. One
  detail gives way to the next, and everything to nothing, by a dithered share of pixels, never at once.
  Bark is a height map followed by the ray (`foliage.wgsl`); its contrast comes from light, not paint.
  Tufts keep the flower they bear in the low bits of their turn. Six kinds of tree: oaks and beeches, spruces
  in the cold, thorn trees in the dry, pines on dry ground, birches in groups toward the cold and at the edge of woods.
  Tall grass in seed stands in drifts of its own. Great angular blocks lie below mountains and along the water, and stones stand in the shallows.
  Below the trees ferns stand in drifts, and fallen trunks and branches lie, across the slope where there is one.
- **Shadows.** Six cascades, each about four times as wide as the last. With four, trees a few hundred
  metres off were smaller than a texel and cast none. What lies wholly in a finer cascade is left out of
  the coarser ones. Near trees cast from their mesh, others from a card set behind the crown, or half of
  every crown would be dark.
- **Depth first.** Below 400 m the ground's depth is drawn before anything else and its colour last:
  leaves and hills hide much of it, and it is the costliest thing to paint. Higher up that does not pay.
- **Levels.** A tile splits when closer than three of its edges. Each vertex carries its
  height and its parent's, and slides between them with distance, so there are no seams or pops.
- **Triangles.** Tiles 300 m wide or more are drawn with every second vertex, in the picture and in near shadows alike;
  far shadows use every fourth. With all of them most triangles were smaller than a pixel, and the card shades
  four pixels for each: the ground took up to 5 ms instead of 3. Detail comes from the normal maps, which keep every sample.
- **Frame times.** `look flight` reports preparing and drawing apart. In the window they overlap, so the longer of the two counts.
- **Precision.** The CPU works in `f64`. Tiles store their centre relative to the camera
  and the exact noise cell of every octave, so detail is the same at any distance from
  the planet's centre.
- **Sky.** One ray march through a multiple-scattering atmosphere serves every altitude. Stars show
  where the air before them is dark. The cloud pass also samples how much of the air in front the sun
  reaches between clouds, which draws beams.
- **Sea.** `ocean.rs` keeps three tiling wave maps (`waves.wgsl`) and three charts around the
  camera with depth, distance to the shore and open water nearby (`shore.wgsl`, a jump flood).
  `sea.wgsl` adds breakers whose phase is that distance, and finds the surface by marching a
  thin slab around sea level, so there is no water mesh. Beyond 9 km or above 6 km it is the
  still sphere. Waves smaller than a pixel become roughness instead of noise. Reflections come
  from a small picture of the sky with its clouds (`mirror.wgsl`), then a short search on screen.
  The two sides of a crest must use the same wave number, or a crack of dark specks appears.
- **Clouds.** `air.rs` keeps the weather going: two flat layers of air and the moisture in them, driven by the climate maps. It
  never feeds back into the planet's life. `weather.wgsl` paints a planet map of cover, height and ice cloud from that
  and the lie of the land, plus tileable 3D noise; `cloud.wgsl` arranges it in rows and cells. Up to 190 km
  away and 120 km up, single clouds stand by it: bodies grown once (`library.rs`), kept with their light in four boxes
  round the eye (`volumes.rs`, `fill.wgsl`, `glow.wgsl`) and drawn by `billows.wgsl`. View, mirror, beams and the shade on
  the land all read those. [clouds.md](clouds.md) has the reasons. Beyond, `march.wgsl` marches the field itself, at half
  size for the view and very small for reflections, with long strides through clear air. Where a pixel is wider than the noise, density becomes a veil
  whose opacity equals the cover, so orbit and ground agree. `cloud_shadow` shades the land there.
  Puffs of three sizes bite into the outline, the first steps toward the sun see them too, and bases
  and folds get less sky, which is what makes heaps look solid. Two thin sheets lie above: dappled
  rolls at 5 km and combed ice at 9 km. The rolls are drawn from any height below orbit and gather where the weather is moist;
  when only those within 260 km of the eye were drawn, clouds appeared out of nothing on the way down.
  Every size at which cloud noise is tiled must divide `CLOUD_PERIOD`, where the drift starts over, or all clouds change at once.
  Noise is sampled along turned axes (`askew`): on its own grid it looked woven from orbit.
  The noise repeats every 9 and 37 km; a slow shift of each copy keeps that from showing as a
  weave. The shift must be slow, or it smears clouds into curls, and computed, or it
  shows the 256 steps of texture filtering as blocks.
- **Upscaling.** About 1440 lines are shaded with sub-pixel jitter and accumulated at
  output resolution.
- **Stopping and landing.** A `Journey` (`journey.rs`) is in one of five states: watching the globe;
  carving the moment on it; arriving, the globe still up while tiles of the land come in behind it;
  landed; or lost, if the moment could not be carved. From slowing down to arriving takes some 9.5 s, most of it ice
  and the filing of river reaches. One renderer lives all along and only its maps are
  exchanged, so nothing fades to black. Its maps go to the card in slices of 2 MB, and its weather settles in
  small portions: at once, they held up one frame by 90 ms and then every other one. Below 280 km the globe is too coarse, so descent waits there
  until the ground is ready. A `Clock` (`clock.rs`) turns the slider into hours, season, ice age and
  million years, and both it and the journey are tested without a window.
- **The pace of time.** `pace.rs` maps one slider to seconds per second, from 1 to 20 million years, on
  an uneven logarithmic scale. The sun follows it to a few hours a second, the weather to 20 minutes, from high up 90. Beyond that days would
  flicker, so the sun settles on a clear morning wherever one looks; the seasons swing its height until
  years would flicker. Above 5,000 years a second the globe is drawn as a globe and the camera is
  lifted to orbit; below, the carved world stays, because land moves less than one can see.
- **No way back.** Time only moves forward, so nothing is recorded: ten moments ahead of the watcher are
  held in memory. The save file is those moments and the planet at their end, about 7 MB. The first
  version filmed a planet's whole history from lava on, 300 MB each, with a timeline to scrub. That
  was a misunderstanding of what the project is for, and went.
- **River courses.** `rivers.rs` lays meanders along each river: turns are counted from the mouth, so
  they run on from curve to curve, and calm down before the sea or a larger river. Points that
  hardly change the line are left out. At most 1.1 million cells hold a river.
- **Solid things.** `near.wgsl` reads the groves around the camera and returns trunks and boulders
  within 24 m, so what blocks is what is drawn. `pilot.rs` pushes the walker out of them, and lets them step
  over what is lower than a knee. A fallen trunk is a row of short posts.
- **Exposure** aims at the mean of the picture, then lifts it if its brightest tenth is bright daylight and
  still grey. Without that, snow and clouds were never white.
- **Sound.** `ear.rs` works out what is around the listener: the climate maps give trees and weather,
  and three spots a frame are sounded for sea and rivers within 600 m. `sound.rs` makes it all from
  noise and tones while it plays. No recordings, so nothing loops and nothing needs a licence.
- **Walking.** The GPU evaluates the ground under the camera each frame and the answer comes
  back a frame or two later with its slope, so the CPU needs no copy of the terrain.
