# Clouds: research and a plan to rebuild them

Status: stages 1 to 4 are built, and are the sky of the window. Rule for every choice here: **beautiful and fast before realistic.**
Simulation goes in only where it is nearly free and shows. Figures marked *est.* are my estimates and
have to be measured; the others come from the sources at the end or from this repository.

## What is wrong with ours

1. **Clouds have no bodies.** `cloud.wgsl` cuts noise off at a level set by a flat map of cover and a height
   curve. That gives lumps of noise, never a cauliflower tower with overhangs, folds and a flat base. More
   octaves cannot fix it.
2. **Light does not know the cloud.** Each sample takes five steps toward the sun, some 2.3 km. Nothing
   knows how deep inside the cloud it is, so cores do not glow, folds are not dark, and one cloud hardly
   shades the next.
3. **The same density is worked out again** for the view, the ground's shade, the beams and the mirror.
4. **The sky never changes.** `weather.wgsl` paints one map per world, with 26 storms placed by chance,
   and one constant wind slides everything along. No cloud is born or dies. Nothing lines up in rows, gathers
   on mountains or breaks into cells over the sea.

## What the best do

**Guerrilla's Nubis³** (Horizon, 2023) is the reference for clouds one can fly through.

- A cloud is a coarse solid, not noise: 512×512×64 voxels of about 8 m, 25 MB in all. They hold the depth inside the
  cloud (0 at the skin, 1 in the core), whether detail is wispy or billowy, a density, and the
  distance to the nearest cloud.
- Fine noise only *erodes* that solid while drawing, down to about half a metre. Storing it all cost over
  30 ms a frame, this way 10 ms, before the two steps below.
- The distance lets rays leap through clear air. A second grid, 256×256×32, holds how much cloud lies toward
  the sun; it is refreshed over 8 frames for 0.1–0.2 ms.
- With both, 10–12 ms became 2.2 ms from the ground and 4.0 ms inside a cloud, on a PS5 at 960×540.
- Light in the depth of the cloud follows from that stored depth. This is what makes it look solid.

**Others.** pmndrs/clouds, an open rebuild of it for WebGPU, reports 0.45–1.5 ms for its views at 2560×1440 on
an Apple GPU, light grid not counted. sf624/sky tried grids around the eye: at 125 m clouds
are "putty with facets", 62 m is marginal, at 31 m lobes and overhangs survive. Hillaire's work and
Jendersie & d'Eon's cover the light: several orders of scattering, and a better function for droplets.

**Simulated air.** Stormscapes, Weatherscapes and Cyclogenesis grow real clouds from heat and moisture in
3D, beautifully, but at interactive rates only for some 10–20 km. From a hill one sees 200 km.
Weather for a whole planet is another matter: it is flat, coarse and slow, so it is cheap. It needs two
layers of air, because one alone cannot make the lows and fronts of middle latitudes.

## The design: one definition of the clouds

Like `terrain.wgsl` for the ground. Everything that needs clouds reads the same volumes.

```
weather   wind, moisture, lift: a flat simulation of the planet    6 × 256², one step per few minutes of its time
   ↓
order     where each cloud stands, how big, how old                rules, no storage
   ↓
bodies    a library of clouds, grown once and kept                 about 100 MB (est.)
   ↓
volumes   three nested boxes around the eye: depth, kind, distance  64 / 256 / 1024 m, 512×512×64 each
   ↓
light     cloud toward the sun and toward the sky, per box         256×256×32, a slice a frame
   ↓
view · shade on the ground · beams · mirror · orbit
```

**1. Bodies: grown, not drawn.** `massif.rs` erodes one landscape at startup and tiles it. The same idea:
let warm air rise in a small box, once, on the GPU, and keep some 16 clouds at 4 ages each, from a
puff to a tower with an anvil. This is where simulating air pays: all of its beauty, none of its cost per
frame. Spheres budding on spheres were tried beside it and lost.

**2. Order: what makes a sky look real.** Clouds are individuals on a jittered grid that drifts with the wind; each is born, grows and
dissolves. Few are large, many small. All bases of one air mass lie at one height. Then:
- rows along a moderate wind, about three times as far apart as the moist layer is deep;
- cells of 10–40 km over the sea: closed over cold water, open over warm;
- heaps over warm land by day, over islands and on slopes that face the wind; clear air behind;
- sheets at fronts, towers where the weather lifts most.

This is the long lines of cloud in the Cuba photo, and it costs only what filling the volumes costs.

**3. Volumes.** Boxes 33, 131 and 524 km wide follow the eye; only the edge that comes into view and clouds that change are
refilled. Three boxes of two bytes take 100 MB. 64 m is too coarse alone, so mid-sized lobes come from a tiled noise of real cloud
detail when drawing, or a fourth box of 32 m goes round the eye. Stage 2 decides.
From orbit a cloud is smaller than a pixel: the shell is drawn from weather and order directly, with
the same mean cover, as today.

**4. Light.**
- *Sun:* two short steps, then the light grid. Clouds shade each other over any distance.
- *Depth:* scattered light from the stored depth: bright cores, dark seams, glowing rims.
- *Sky:* what is open above, from the same grid.
- *Ground:* bases take the colour of what lies below: bright over snow, dark over sea, red at dusk. Cheap, and rarely done.
- *Shade and beams:* one look-up each instead of sampling noise four times.

**5. Weather.** Two shallow layers of air on the cube sphere, driven by the climate maps, turned by the planet, slowed by
mountains. Moisture rides on the wind at 10 km, so fronts wind up into spirals by themselves. A step covers
some minutes of planet time: at real speed that is one step every few minutes, nothing at all; at hours a second
some 30 steps a second. On arrival it runs two weeks ahead, *est.* under a second. It never feeds
back into the planet's life, so `VERSION` stays. Its danger is blowing up or falling asleep, so it is held to the climate and
tested like the planet, for years. *Fallback:* jets and wandering lows placed by rule, with the
moisture still carried by their wind. Nothing after it would change.

**6. High cloud.** Ice stays a thin sheet, but its fibres follow the weather's wind, and it streams from the tops of
towers.

## What it may cost

The clouds pass takes 0.3–1.6 ms now at 1080p. At 4K the GPU needs up to 7.6 ms a frame, and the whole
frame 9.5 ms, over the 8.3 ms we want. So the rebuild must pay for itself:

| Part, at 4K output | Aim |
|---|---|
| view, half size | 1.5 ms, 2.5 ms inside a cloud |
| filling volumes | 0.3 ms |
| light grids | 0.2 ms |
| weather | under 0.05 ms on average |
| saved in shade, beams and mirror | to be measured |

All *est.* From Nubis³'s PS5 figures, taking our card as about 2.5 times as fast, one gets 1.6 ms from
the ground and 2.8 ms inside at our half size. If inside is too slow: a quarter of the size for what is
nearer than 200 m, where everything is soft anyway, as Guerrilla did.

## Left out on purpose

- Simulating clouds in 3D as one watches: all of the frame for 20 km of sky.
- True light transport, haloes and rainbows in cloud; neural clouds.
- Weather that changes the land or the planet's life.
- Guerrilla's published cloud pack: its licence is unclear. We grow our own.

## Stages

Each ends in pictures at full size beside the photos, and a measurement.

1. **One cloud.** Done, and clearly better than today; see below.
2. **Volumes and light grids** round the eye, filled from today's field first, then with bodies. Done; see below.
3. **Order:** rows, cells, mountains, births and deaths. Shade, beams, mirror and orbit move over. Done; see below.
4. **Weather** that moves and changes. Done; see below.
5. **Storms:** anvils, rain under them, lightning inside; ice fibres on the wind.

Stages 1–3 bring most of the beauty, 4 brings life to it.

## What stage 1 found

One cloud was grown (`grow.wgsl`), measured (`mould.wgsl`), lit and drawn alone. Stage 2 replaced the drawing.

- **Growing beats budding.** Grown clouds have towers, holes, overhangs and torn scraps, and every number gives
  another one. Budded ones look like snowmen, however many spheres.
- **What makes a grown cloud look right:** warm air must well up over the whole of a ragged patch, in blobs. Single
  thermals give chimneys, an even patch gives a dome. And it must stop in time: at about 950 s of its life
  it is a heap with towers, by 1200 s all of it has gone into an anvil over a thin stem.
- **Voxels of 21 m** (192³ over 4 km) with noise of 211 m and 870 m on top. Growing takes 3.6 s, so a library
  of 64 would take minutes: it has to be kept on disk like carved land, or grown coarser.
- **Light:** scattering in the depth of the cloud is solved as light that wanders between the cells of a 64³ grid. With three
  steps toward the sun, spread over some 150 m, lumps shade each other, and that is what makes them look solid.

Measured on the RTX 5070, one cloud, the window's 1440p before it is scaled up to 4K:

| | Measured | Aim |
|---|---|---|
| view, cloud 5 km off | 0.5–0.7 ms | 1.5 ms, for a whole sky |
| view, flying past at 2.3 km from its middle | 3.4 ms | 2.5 ms inside |
| light grid, all of it each frame | 0.75 ms | 0.2 ms, a slice a frame |

## What stage 2 found

Three skies were compared: painted (the old one), stored (the same field kept in volumes) and grown (bodies from the library).
`look clouds` shows a sky from six places with its cost.

- `library.rs`: 6 sorts of cloud at 3 ages, 128³ cells of 32 m each, 86 MB with smaller copies. Growing them takes some 25 s,
  once; they are kept in `build/worlds`.
- `volumes.rs`, `volume.wgsl`: boxes 16, 65 and 262 km wide, 512² voxels of 32, 128 and 512 m. 64 m was not needed.
- `fill.wgsl` fills them in tiles, new ones first, then the oldest. Clouds stand where points strewn through the air pass the
  height of the bases, so they already swell and dissolve. Closed sheets and storms still come from the old field.
- `glow.wgsl`: sun, open sky and wandering light in 256×256×32 cells per box, and how far rays may leap.
- `billows.wgsl` draws them. Past the last box the old field goes on.

What was learnt:
- **The old field does not gain from being stored.** It gets cheaper, but smoother and thinner: its beauty was all in fine noise,
  which 32 m cannot hold. Bodies do gain, since their shape is large.
- **Rays spend their time beside clouds, not in them.** They crept through the smooth hull that noise always eats away.
  Aiming a little below it saved 40 %.
- **Squashed bodies look best**, 0.4–0.75 as tall as they grew, and caught young, at 620–920 s. At full height a sky is a wood of pillars.
- Light worked out all at once cost a frame of 26 ms on the way down from orbit; spread over 120 frames nobody sees it.

Measured on the RTX 5070, at the window's 1440p before it is scaled up to 4K, six views:

| | painted | stored | grown | Aim |
|---|---|---|---|---|
| view | 1.0–2.7 ms | 0.5–1.2 ms | 0.9–2.1 ms | 1.5 ms, 2.5 ms inside |
| filling | – | 0.08 ms | 0.16–0.19 ms | 0.3 ms |
| light | – | 0.2–0.3 ms | 0.2–0.3 ms | 0.2 ms |

`look flight` at 4K output: median frame 9.5 ms painted, 9.1 ms grown; worst 11.5 and 10.9 ms.

## What stage 3 found

- **Order** (`arranged` in `cloud.wgsl`): rows along the wind, honeycombs over the open sea, closed over cold water and open over
  warm. `weather.wgsl` reads the land: more cloud on slopes that face the wind, less behind. From some 1000 km up the pattern
  is smaller than can be seen and only its mean is drawn; before that, orbit looked strewn with rice.
- **Lives** (`gather` in `fill.wgsl`): a cloud has 13 to 40 minutes, by size. It swells, ages lump by lump from one grown shape
  into the next, frays, and another comes up elsewhere. When time runs fast lives run at most 12 times as fast.
- **One sky for all:** view, mirror, beams and shade read the volumes through `stored.wgsl`. The shade is a map of its own,
  from the voxels, and holds light and not cloud: between two cells cloud leaps from none to plenty, which gave shadows edges
  like knives.
- **Hand-over.** Single clouds and the far sky agree in cover and order, but not cloud for cloud. Changing over between
  38 and 56 km up, and 100 km away, made clouds seem to switch places. A fourth box, 524 km wide, moves that to
  120–220 km up and 190 km away. It is also cheaper: 0.25 ms instead of 0.8 from 50 km up.
- **The far sky must not be warped faster than its noise.** An attempt to hide repeats that way drew it out into smooth folds.
- **Storms** and closed sheets are still noise, now with less cover at their rim instead of a cut. Their towers look like rocks: stage 5.
- **First start:** the library grows beside the window, in portions of a few ms, and the far sky stands in until then.
  A window can only change its size while the GPU rests, so both take the lock `Gpu::busy`; without it a first start could crash.

Measured on the RTX 5070, at the window's 1440p before it is scaled up to 4K, six views: view 0.6–1.2 ms (old sky 1.0–2.7), filling 0.3–0.5,
light 0.33–0.36. From within a layer of cloud (`14-river`, 1080p) the view takes 2.0 ms.
`look flight` at 4K output, same hour: median frame 9.1–9.2 ms, old sky 9.6; worst 11.7–12.9 ms, old sky 11.4. The worst is over the 11 ms we allow
with either; it falls where the land streams in.

## What stage 4 found

- **The air** (`air.rs`, `air.wgsl`): a cold layer below and a warm one above, 6 × 128² cells of some 80 km, ten steps of 120 s at
  a time. The climate maps pull the slope between them steep in middle latitudes; there it breaks into storms by itself, which
  wind up, travel and fade. Mountains and land slow the wind. Moisture (`moist.wgsl`, 6 × 1024², some 10 km) rides on it, rises
  where winds meet, and rains out.
- **The painting** (`weather.wgsl`) turns wind and moisture into cover, height and ice cloud. The sky blends two paintings while a
  third is painted in slices. Fine noise in it is carried by the wind too. Rows follow the wind of the place (`way_at` in
  `cloud.wgsl`): lumps averaged along it. The one constant wind is gone.
- **Awake but not wild** was the work. Too gentle a slope, and all storms die within weeks. Too thin a layer anywhere, and
  noise as small as a cell grows there and stays: it never blows up, it only crackles. Raising `DRIVE` did that over the cold seas of one planet
  in three, unseen on the one looked at; a higher `TOP` cured it. So test several planets. `look weather` tells it by winds over 60 m/s.
- **Pace.** Weather follows the clock up to 20 minutes a second near the ground, where faster clouds only smear, and 90 minutes a
  second from high up. Beyond that it drifts on at that pace.
- **Clouds that move need their own history.** The upscaler took their past from where the ground had been, which left
  stippled edges. The frame now says how far the wind moved them, and pixels of cloud are marked by a distance below zero.
- **Arrival:** 12 days are run ahead in some 2 s, on the thread that carves, so nothing waits. A carved moment gets other
  weather each time; the pictures of `look` always the same. The globe has air of its own, over a planet without land.
- **Not reached:** single clouds near the eye still all move with one wind, that of the place one stands at. Storm towers still
  look like rocks, and nothing falls from them: stage 5.

Health, `look weather`: one planet for 400 days, four others for 100 to 150. Cover stays between 23 and 33 % from day 25 on, the strongest
wind between 21 and 36 m/s, and warmth at a place changes by 2.5–6.5 °C from one look to the next, with no trend.

Measured on the RTX 5070: nothing at real speed, 0.1–0.2 ms a frame at 20 minutes a second, 0.4 ms at 90. `look flight` at 4K output,
same hour: median frame 9.1 ms, stage 3 9.0; worst 13.5–13.7 ms, stage 3 12.4–25. How much cloud the way leads through
matters more: under a cloudier sky the median was 9.5 ms. That is still over the 8.3 ms we want.
In the window the new land cost one frame of some 95 ms as it arrived; since its maps are uploaded in slices (31 December) the
worst is some 12 ms, and arriving takes about 2 s longer. Twice a frame took 0.3 and 0.7 s while
the globe was up; 14 more runs did not show it again, and its cause is not known.

## Sources

Read directly (of the first, the pages on sampling cost, voxel sizes, memory and the split at 200 m):
- [Schneider, Nubis Cubed, SIGGRAPH 2023](https://advances.realtimerendering.com/s2023/Nubis%20Cubed%20(Advances%202023).pdf); its light, stepping and
  final timings are taken from [pmndrs' notes on the slides](https://github.com/pmndrs/clouds/blob/main/docs/research/nubis-sources.md)
- [pmndrs/clouds, quality and performance](https://github.com/pmndrs/clouds/blob/main/docs/guide/quality-and-performance.mdx)
- [sf624/sky issue 76, grids around the eye](https://github.com/sf624/sky/issues/76)
- [Webnado, Cyclogenesis on WebGPU](https://github.com/farisyahz/Webnado)
- [Rotating shallow water in the browser, one and two layers](https://github.com/zhazorken/rotating-shallow-water-simulation)
- [Horizontal convective rolls](https://en.wikipedia.org/wiki/Horizontal_convective_rolls)

Abstracts, summaries or search results only:
- [Stormscapes](https://research.google/pubs/stormscapes-simulating-cloud-dynamics-in-the-now/), [Weatherscapes](https://computationalsciences.org/publications/amador-herrera-2021-weatherscapes.html), [Cyclogenesis](https://computationalsciences.org/publications/amador-herrera-2024-cyclogenesis.html)
- [Hillaire, sky and clouds in Frostbite, 2016](https://media.contentapi.ea.com/content/dam/eacom/frostbite/files/s2016_pbs_frostbite_sky_clouds.pdf)
- [Jendersie & d'Eon, approximate Mie](https://research.nvidia.com/labs/rtr/approximate-mie)
- [Vorticity asymmetry in one and two layers](https://arxiv.org/html/2411.02291v1): one layer makes no fronts
- [McCoy et al., cells over the sea](https://atmos.washington.edu/~robwood/papers/MCAO_MCC_Paper_Final_Submission.pdf), [ACP 2013, open and closed cells](https://acp.copernicus.org/preprints/13/1717/2013/acpd-13-1717-2013.pdf)
