# Roadmap

## Visual direction

A photograph from a place that happens not to exist. Clear air with real depth, so
distance reads as blue haze over layered ridges. Strong, low sun. Restrained colour:
dark forest, tawny grass, wet rock, one bright beach. Structure at every scale, because
water and plates put it there: from orbit you can point at the range that casts the
rain shadow, then stand in the valley its river cut.

Not: saturated greens, uniform noise, floating detail, fog that hides missing content.

## Milestones

| | What | State |
| --- | --- | --- |
| 0 | New renderer: orbit to eye height, shadows, sky, sea, headless captures | done |
| 1 | Land worth flying over: real mountains, visible rivers and lakes, believable materials | done |
| 2 | Weather and light: volumetric clouds with shadows, better light | done |
| 3 | Ground worth walking on: forests, grass, rocks, close-up materials | done |
| 4 | A living world: interface, water, clouds from every height | done |
| 5 | Watch a planet live: its whole life on a timeline, stop and land anywhere in it | replaced by 6 |
| 6 | One Earth-like planet that never stops changing, and one slider for the speed of time | begun |

## Log

**1 · Land (29 December 2026).** Noise plus a gully filter was tried twice and always gave
mounds or walls. Replaced by an eroded massif: one 49 km landscape grown with real
drainage, laid over the planet in turned copies. Rivers are smooth curves cut into the
same surface. Seven painted materials are chosen by slope, climate and drainage.
4K flight: median 6.6 ms, p99 8.1 ms, one worst frame of 11.0 ms.

**2 · Weather and light (29 December 2026).** A weather map follows simulated rainfall and
winds storms around their centres; a half-size ray march turns it into cumulus, fronts and
ice cloud that shade themselves and the land. Haze is thinned from space, exposure favours
the ground. Bloom was dropped: the sky already glows without it. Clouds cost about 1 ms at
4K. Tile generation became 2.5 times faster. 4K flight: median 6.6 ms, p99 7.7 ms.

**3 · Ground worth walking on (29 December 2026).** Spruce, three broad-leaved trees, bushes,
stones and grass, all grown in code and planted and culled by the GPU with the same rules
that colour the ground. Shade under trees, light through leaves, wind. Flat summits are
gone: they were facets of a constant angle of rest. Flights now save to `build/look/flight`;
they used to land among the shots, and stale pictures were mistaken for a bug.
Standing in dense forest costs 7.6 ms of GPU time at 4K. 4K flight, three runs:
median 7.02 ms · p95 7.85 · p99 8.15 · worst 10.46;
median 7.04 ms · p95 7.98 · p99 8.64 · worst 11.47;
median 7.00 ms · p95 7.83 · p99 8.29 · worst 10.52.

**4 · A living world, first part (29 December 2026).** A line of facts (place, height,
position, climate, time) and a panel for time of day, seed and age, drawn with egui because
text input and sliders are not worth writing. A new world is simulated and baked on a quarter
of the processor while the old one stays flyable, then fades in at the same spot and height:
about 40 s for 45 million years, minutes for 200. The picture holds 120 Hz meanwhile, except
for single hitches of 30 to 160 ms when the new world is loaded. Baked worlds are 570 MB
each, so only the latest five stay on disk.
Next here: watch deep time as a sequence, sound, collision with trees.

**4 · A living world, second part (29 December 2026).** Five complaints from looking at it.
- *Water.* Replaced the painted sea by a moving surface: three tiling wave maps for the open
  sea, and breakers steered by a map of distance to the shore, so waves line up with the beach,
  rise, topple, leave lace and wash up the sand. The bed shows through, bent and lit by a net
  of sunlight; the sky with its clouds and the near shore are mirrored.
- *The tree circle.* The ground beyond 1.5 km rises to treetop height, so planted trees sink
  into a wood as tall as they are.
- *Clouds.* One model from orbit to the ground. Small clouds thin with distance but never
  vanish, and tall ones stand up when seen from space.
- *Rivers.* They swing in loops scaled to their width and start as trickles.
- *Taking off.* Look up and press W, or hold E or Space.
- *Seen from orbit, afterwards.* The new sea lost its sunlight outside a circle, because "up" at
  the water was worked out as if the camera stood at sea level. Rivers had pale double outlines,
  and cloud noise repeated in a weave. All three are fixed, and two orbit views now watch for them.
- *Scattered trees far away.* Lone trees ended at 3 km, because only closed woods had a distant
  form. The ground now runs the planting rule itself and paints the same trees in the same places
  out to about 8 km. That showed that groves stood in rows, 512 m apart; a pattern that never
  repeats now decides where they grow. Cloud tops no longer break into specks at eye level.
- *Blue land from orbit.* Climbing past 300 km switches shadows off, but every point then read one
  leftover spot of the last shadow map, and the planet could lose its sun. An old bug; fixed.
  4K flight after this: median 8.88 ms · p95 10.16 · p99 10.72 · worst 12.75, so speed comes next.

4K flight, two runs: median 8.20 ms · p95 9.76 · p99 11.69 · worst 12.22;
median 8.45 ms · p95 9.87 · p99 10.38 · worst 11.92. The worst frame is over the 11 ms limit
and the median is 1.4 ms above milestone 3. These times are processor and graphics card one
after the other; the card alone stayed below 7 ms at every sampled frame of the flight, and
reached 7.8 ms in the sea views.

**5 · Watch a planet live, first part (29 December 2026).** The plan was to publish the old
simulation's steps and fade between them. It was too slow, started in the middle of a life and
wore its continents away, so it was replaced (docs/simulation.md): 5,000 million years now take
about 90 seconds. Time plays at 5 to 150 million years a second, forwards, or by dragging the
timeline to anywhere. Continents slide with their mountains and bays instead of dissolving.
Stopping carves rivers in about 4 seconds, then you can land. The planet is drawn in about
1.6 ms of GPU time while time moves (900 lines). Lava, steam, iron-green sea, orange haze, red
land and forests follow the age. Plates, edges and speeds can be laid over the globe.
Moving from one recorded moment to the next changes the picture no more than any other step.
4K flight on planet 7: median 7.05 ms · p95 8.16 · p99 9.07 · worst 10.49, inside the budget; it is
another landscape than before, so not a like for like comparison.

**5 · Watch a planet live, second part (29 December 2026).**
- *Rivers.* A shift of the map could not bend them far without folding over itself, so each river
  now swings along its own length, with loops sized by its width. Small streams keep to the
  shader's loops: giving all of them a fine course took 1.3 GB.
- *Continents.* Swells and failed rifts open gulfs and inland seas; rain reaches further inland;
  rock comes in provinces of its own colour; grassland lies between forest and desert.
- *Solid trees.* The graphics card lists trunks and boulders within 24 m, a walker slides around them.
- *Sound.* Wind, leaves, surf, rivers, birds, crickets, steps and lava, all synthesised. Checked by
  level and spectrum only; nobody has judged it by ear yet.
- *Clouds.* Small ones vanished on the way down while their shadows stayed, because fine detail only
  ever bit into them. It now adds as much as it removes.
- *Fixed.* Stopping before the first rain asked for more memory than the graphics card allows.

The flight now starts at a real coast and crosses forest, a harder route than before. 4K, two runs:
median 8.78 ms · p95 10.35 · p99 11.11 · worst 15.34; median 8.80 ms · p95 10.49 · p99 11.71 ·
worst 13.74. That is over the budget; the old rivers took as long on such a route.

**6 · A planet that never runs down, first part (29 December 2026).** Milestone 5 answered the wrong
question: what is wanted is not a planet's history but to watch a green one change. Lava, steam,
green sea, orange haze, red land, eras, timeline and recordings are gone.
- *The planet.* It starts Earth-like and holds itself there (docs/simulation.md). Six planets lived
  10,000 million years each on a coarse grid and one at full size: none drowned, froze or stood still,
  and continents kept gathering and breaking up.
- *The slider.* From real time to 20 million years a second, with sun, clouds and the sun's yearly swing in between.
  120 Hz holds at the fastest pace. The planet is saved on closing, 7 MB, and goes on from there.
- *Landing.* Rivers take 4.3 s to carve in the window instead of 6 to 8, with the same result to the byte.

**6 · Second part: beautiful change (29 December 2026).**
- *Ranges run along their belts.* Crust remembers which way it was squeezed, and the painter draws
  crests out along that line. Arcs of islands grow over sinking sea floor, and a continent tears for
  26 million years, valley first, then sea, before its halves part.
- *Saw-tooth coasts are gone.* The painter bent its lookups by up to four cells but only knew the
  terranes in the nearest four, so coasts followed the grid. This spoiled carved worlds too.
- *Green shores.* Plants were only worked out where the coarse ground was dry, which left every shore
  and small island bare.
- *Clean snow, less high ground.* A middle value of about 3 % above 2 km instead of 4.5 %. Highlands
  near the equator carry snow but no ice sheet. The climate is about two degrees warmer.
- *Seasons.* Snow, autumn colours, bare trees and sea ice follow the sun. They are laid over the
  picture, so nothing is planted anew, and cost nothing measurable.
- *Ice ages.* Up to about 12,000 years a second the cold comes and goes every 100,000 years. So far it
  only whitens the land; ice that flows and carves comes next.
- *Space.* From above 80 km the exposure is that for sunlit land; dark seas no longer turn to milk.

Six planets lived 10,000 million years again: land 23 to 34 %, middle values of 15 to 16 °C and 4 to
6 % ice, continents still gathering and parting. Window: 120 Hz at a month and at 10,000 years a second.
4K flight, planet 31: median 8.99 ms · p95 10.51 · p99 11.84 · worst 16.93, over budget, on another
landscape than before; the graphics card alone stays below 7.7 ms at the sampled frames.

**6 · Third part: ice (29 December 2026).** Glaciers are a process, not a colour (docs/design.md). Every
landed world has been through an ice age, and more pass while time runs at a thousand years a second:
ice comes down the valleys, joins, ponds lakes, and draws back from land it has changed. First lakes.
- Measured on planets 31 and 7: sheets 1.5 to 2.7 km thick; at the margin they cover 47 % of the land in a
  mild age, 75 % at the coldest and 54 % soon after. The sea falls 15 to 45 m (Earth: 120), because these
  two keep much of their polar ice in mild ages. One ice age moves the ground by over 5 m on 4 to 12 % of
  the land and by over 60 m on 1 to 2 %. A hundred in a row do not grind it away (test).
- Tried and dropped: letting hollows take all the ice that flows in (towers of ice), thickness worked out
  from the last step (domes never grew), and wear by speed alone (up to 2 km in one ice age).
- Window at 1,000 years a second: 120 Hz, worst frame 11 ms while new maps come in. Carving takes about
  7 s instead of 4. 4K flight: median 8.81 ms · p95 10.39 · p99 11.15 · worst 12.91, still over budget.

Weak: new maps take 4 s, so at fast paces the land changes in visible steps; drawing 10 million pieces of
river is most of that. Large lakes are drawn as wide rivers. Moraines are only broad mounds. Snow
edges show a faint grid from orbit. Crust does not sink under ice. Fjords have not been looked at closely.

**Refactoring, lowlands and speed (29 December 2026).** The code is three crates (the world, the
renderer, the program) with its own program for pictures and measurements; up to the lowlands work
the pictures stayed as they were. A landed world now keeps the land itself, so the lakes and marks
the ice leaves are still there afterwards. Lowlands that are neither mountain nor ice now roll in
patches, with rounded hills 8 to 1 km across, narrow wooded draws and flat country between.
- 4K flight: median 7.71 ms · p95 9.11 · p99 10.63 · worst 11.04, from 8.96 and 13.7. The median is
  inside the budget and the worst at it. Saved by integrating the air over near ground in fewer
  steps, longer strides through empty cloud layer, and building at most six tiles a frame.
- The cost of six: in a very fast descent 45 of 1,200 frames wait for tiles, instead of 2.
- The hills brought out an old seam, mended now: thin pale lines where a river's valley changed
  width at once.

Weak: lowland near the sea is still flat, hollows there being kept shallow so as not to drown it; dry
flat country in the desert looks much as before.

Still weak in moving time: where plates collide, terrain changes by fading.

Still weak on the ground: small streams still run rather straight between their loops; low over the coast is the most expensive place and has little time to spare; dry
sand is plain at eye height and has no shells, weed or rocks in the surf; breakers are a height
field, so they cannot curl over; tree shapes repeat, only four; no
ferns, flowers or fallen wood; weather does not develop; plains covered in one
kind of wood look even from high up; arriving in a carved world usually stalls one frame, by up to 140 ms.

**Tidying (29 December 2026).** The code was gone through for things said twice. One set of
helpers for textures, buffers and compute passes; one rule for what makes a tree, read by
planted and painted trees alike; one description of the maps file; `look` reads its arguments
in one place; the window's long frame is split into steering, streaming, showing and
reporting. Pictures, sound, walking and saved files are as they were.
