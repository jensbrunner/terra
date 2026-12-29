# The planet's life (`terra-core`)

One planet from molten rock to forests and a little beyond, 5,000 million years in steps of one
million. No drawing, no GPU. `planet::Planet` steps; `planet::Planet::moment` returns a
`record::Moment`, and that is all the rest of the program ever sees.

The first core simulated 200 million years in minutes, kept every quantity in balance and could be
compared cell by cell with an older Kotlin version. It had no beginning, wore its continents away,
and was a hundred times too slow to watch. This one keeps what shows from orbit and drops the rest.

| | First core | This one |
| --- | --- | --- |
| Speed | about 3 million years a second | about 50 |
| A whole life | not possible | about 90 s, on half the processor |
| Code | 6,700 lines | 2,300 |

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

Thick light crust floats high; sea floor sinks as it cools. A fixed amount of water is poured in,
less what ice has locked up, and the sea finds its level. Before the first rain the zero lies at
the deepest point. Rain and ice wear land down, the debris travels downhill and builds shelves,
and crust that is too thick creeps outward, which is what makes plateaus and limits peaks.

Inside a continent, broad swells, basins and rifts that failed to open travel with the rock. The sea
enters the low ones as gulfs or fills them as inland seas.

## Air, ice and life (`climate.rs`)

A step is a million years, so there is no weather, only what the planet settles into.

- **Warmth** follows a sun that starts a quarter fainter, carbon dioxide, methane until there is
  oxygen (about 2,300 million), and how white the globe is.
- **Carbon** is the only slow memory. Volcanoes give it and rain on warm, high land takes it. That
  holds the planet near mild temperatures and also causes ice ages when young ranges rise in the
  wet tropics.
- **Rain** comes from air carried in from the sea by three belts of wind. It dries with distance
  and at each range; forest gives some of it back.
- **Life** reaches land at about 4,060 million and becomes forest by 4,240 million.

## The film (`record.rs`)

A moment is 12 bytes a cell plus the turn and name of each terrane. Packed it takes some 280 KB.
The simulation cannot run backwards, so `chronicle.rs` in the program records one every four
million years, plays from the record, and appends it to `build/worlds/<planet>.v<n>.life`. A film cut short is
continued by living the same life again up to where it broke off.

## Judging it

```sh
cargo run --release -p terra-core --example life -- 7 64 4560 380 build/look/life
```

prints a line per moment and writes flat maps with plates below: ridges yellow, trenches blue,
collisions red. What to look for, with today's Earth in brackets: land 25–33 % of the globe (29),
more than 2 km high 6–15 % (about 6), plates 10–16 moving 4–9 cm a year (5), rain on land
0.4–0.8 m (0.75), mean 10–25 °C (15), ice 3–20 % (10).

Known to be wrong: too much high ground, too little rain and forest inland, no rivers or lakes
in the simulation itself, no asteroid impacts, no moon and no tides.
