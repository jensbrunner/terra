# The planet (`terra-world`)

One Earth-like planet that keeps changing, in steps of a million years. No drawing, no GPU.
`planet::Planet` steps; `planet::Planet::moment` returns a `record::Moment`, and that is all the rest
of the program ever sees. At the size the program uses, a step takes some 20 ms.

## Never running down

Every planet starts with its own continents, drawn from its number on 38 % of the globe and already
broken into 14 plates. It lives 300 million years before anyone sees it, so that ranges, shelves
and climate belong together. From then on nothing depends on its age. Each quantity that could run
away is pulled back gently, slow enough that it still swings:

| | Held near | By |
| --- | --- | --- |
| Continental crust | 37 % of the globe | arcs make less of it the more there is |
| Dry land | 29 % | the mantle slowly takes up or gives back sea water |
| Warmth | about 15 °C | warm wet land binds carbon; volcanoes reach the air more under ice |
| Plates | 8 to 16 | crowded planets split less, small and welded plates join |
| Pieces of crust with their own landscape | 150 | the smallest merge into their plate |

Large continents tear because heat builds up below them. That alone makes megacontinents gather and
break apart, irregularly and without a script.

## Grid (`grid.rs`)

Six cube faces of equal angles, 112 cells along an edge in the program, about 90 km each. The
same mapping as the maps, tiles and shaders.

## Plates (`plates.rs`)

- Every plate carries its own copy of the grid with the crust that belongs to it: thickness of
  light rock in km, time of birth, folding, lava. It turns as a rigid whole; the world is what lies
  on top at each place.
- **Motion** balances torques each step: drag of slow swells in the mantle, the pull of old sea
  floor sinking at trenches, the push of ridges, and the resistance of colliding continents.
- **Edges.** Where plates part, new sea floor forms. Where one dives, an arc of light rock grows on
  the other. Where two continents meet, crust piles up into ranges and the plates soon join.
- **Breaking up.** Large or old plates split along a ragged line, continents rift, and sea floor
  tears off a continent it has been stuck to for too long.
- **Hot spots** stay in place under the moving plates and leave chains of islands.
- **Terranes.** A piece of crust keeps its name through mergers and rifts, together with how far it
  has turned since it formed. The fine landscape is noise fixed to that frame, so a range or bay
  keeps its shape for as long as its rock exists. Scraps of a few cells take the name of the plate
  around them; without that there were 900 terranes.

## Land and sea (`planet.rs`)

Thick light crust floats high; sea floor sinks as it cools. Water is poured in,
less what ice has locked up, and the sea finds its level. Rain and ice wear land down. Rivers carry the debris to the sea, leaving a
little on the way; at the mouth it builds shelves,
and crust that is too thick creeps outward, which is what makes plateaus and limits peaks.

Inside a continent, broad swells, basins and rifts that failed to open travel with the rock. The sea
enters the low ones as gulfs or fills them as inland seas.

## Air, ice and life (`climate.rs`)

A step is a million years, so there is no weather, only what the planet settles into.

- **Warmth** follows carbon dioxide and how white the globe is.
- **Carbon** is the only slow memory. Volcanoes give it and rain on warm, high land takes it. That
  holds the planet near mild temperatures and also causes ice ages when young ranges rise in the
  wet tropics.
- **Rain** comes from air carried in from the sea by three belts of wind. It dries with distance
  and at each range; forest gives some of it back.
- **Ice** lies where more snow falls in a year than melts (`snow_left`). The same rule moves the
  glaciers of a landed world (`crates/terra-world/src/ice.rs`), where ice ages of 100,000 years pass.
- **Plants** grow where it is warm and wet enough: forest, grassland, bare ground.

## Moments and saving (`record.rs`, `tape.rs`)

A moment is 16 bytes a cell plus the turn and name of each terrane. `tape.rs` lets one description of
the planet both write and read it, so the two cannot drift apart; a planet read back lives on exactly
as it would have, which a test checks.

## Judging it

```sh
cargo run --release -p terra-world --example life -- 7 48 10000 1250 build/look/life
```

lives planet 7 for 10,000 million years on a coarse grid, prints the lowest, middle and highest value of
all that matters, and writes flat maps with plates below: ridges yellow, trenches blue, collisions
red. Run several numbers at once. Lowest and highest of six planets over that time (31 December 2026),
with today's Earth in brackets: land 23-33 % (29), above 2 km 1-16 %, in the middle 3.2-3.6 % (3), largest
continent 15-100 % of all (57), plates 6-16 (15), mean 7-30 °C (15), ice 0-20 %, in the middle 2-7 % (10),
2.2-8.2 cm a year (5), forest 25-99 % of land, in the middle 52-56 % (31), desert 3-68 %, in the middle
24-27 % (33).

Known to be wrong: mild ages have less ice than Earth has today, no rivers or lakes in the simulation itself, no asteroid impacts, no moon and no tides.
