# A country worn by water: a trial

The question: if landing may take minutes, does real erosion make better land than formulas do?

`look region --site desert` wears down 98 km of country at 12 m a cell, and its middle 16 km at 2 m.
It is kept in `build/worlds`, about 1 GB. Then:

```sh
cargo run --release --bin look -- region --site desert                 # minutes; --draft 2048 for a map in seconds
cargo run --release --bin look -- shots --region desert --at …         # any view with it; without --region, as before
cargo run --release -- --region desert                                 # fly and walk there
```

## Why formulas fall short

A formula works out each point alone. It cannot know that a slope drains to a brook, the brook to a river, or
that a hard bed holds up everything above it. So lowlands had almost nothing between 5 and 250 m across.

## How it works (`terra-world/src/region.rs`)

1. The planet's maps give height, relief, rain and hardness. Their rivers say where water enters and leaves;
   the rest of the edge is a wall, or the land drains outward everywhere like a comb.
2. Rock rises, in hard and soft beds, folded. Swells and folds lie a few kilometres apart, closer than on Earth.
3. Every round finds where all water runs (priority flood), then cuts: more where more water comes by, less in
   hard beds. What stands too steep falls. Dry country starts as a high plain and stays young.
4. Most rounds run on coarse cells. Each doubling bends the land a little, for water on a grid follows its axes.
5. Rivers plane off floors, with banks and a terrace. Soil creeps. Brooks get beds.
6. The middle is done again at 2 m, fed by every stream that crosses its edge.

`worn` in `terrain.wgsl` draws it, so walking, planting and drawing agree. Below the size of a cell the ground
goes on with the same rock and soil as elsewhere. Over the last 6 km it passes into the ordinary land.

## What it does not do yet

- One region at a time, for the moment it was made; it does not change as years pass.
- Rivers break where the region ends: both lands have their own.
- No ice age, no dunes, no lakes, no loops of large rivers.

## What it showed

- Desert: clearly better. Ledges, clefts, buttes and washes stand where one smooth plain was, at every size
  from the horizon to the walker's feet.
- Forest: mixed. Valleys, brooks and rivers join up as they should. But the bare cliffs of the old mountains are
  gone, the hills are much alike, and from among the trees one hardly sees a difference.
- Cost: 5 to 7 minutes and up to 12 GB of memory to make, about 1.25 GB on the card, no more time per frame
  (4K flights over both stay below 11.4 ms, median 6.5 and 7.7 ms).
