# Worn land

Below 10 km the land is worn down by water on the card, tile by tile, as one flies. Nothing is built ahead
for the whole planet, and there is no wait for a country to load. It took the place of a trial that wore down
one country of 98 km in 5 to 7 minutes.

## How

- **Tiles.** The same quadtree as the drawn ground: 512 cells to a side, from 4.9 km a cell (level 2) to
  2.4 m (level 13). Each starts from the tile above it, adds what ground of its size shows (uneven rock, and
  `ranges()`), and is worn for 24 rounds (`wear.wgsl`): water runs to the lowest neighbour, cuts by drained area
  and rock, steep rock falls, soil creeps, hollows fill until they spill.
- **Neighbours agree to the bit.** Each tile is worn with a margin wider than anything can travel in its
  rounds, and every cell is worked out from its own place on the sphere. `look worn` compares them.
- **Cost.** About 1.8 ms a tile. While moving at most one a frame; the large ones, which also raise whole ranges,
  take two frames. 500 are kept.
- **Drawing.** `hewn` in `terrain.wgsl` shows a worn tile one level coarser than the drawn one, and adds grain, ice
  and sand. `vast`, the older ground, remains for the globe's first levels, the deep sea, and a strip of up to 8 km
  along the edges of the cube, where tiles of two faces do not share a grid.

## Rivers

One set of lines for the whole planet (`rivers.rs`) carries the water that comes from far away, with lakes, loops
and widths. Erosion makes everything else: valleys, side streams, gullies. Handing rivers on from tile to tile was
tried first; they doubled and broke.

**A line says how high a river may lie, not how high it does.** Lines come from 10 km maps, where two that nearly
touch can differ by hundreds of metres, and erosion may take the land below either. While their cells were fixed they
stood as dams, one 385 m high. Now they sink with their banks, though never below the sea. Lowering the
lines beforehand was tried too: it made carving 40 s longer, and one of the two worst dams still stood.

## What falls, falls under ice too

Water does not run under ice, so nothing is cut there. But steep ground still has to fall, or columns hundreds of
metres high are left where ice meets rock.

## Still open

- Worn land is made for the moment of landing. Dunes, ice and woods go on changing; the worn ground under them does not.
- Forested mountains are smoother than the old massif, and dry tables less flat.
- Small gullies on gentle meadows look like worms from about 60 m up.
- The strip along cube edges has not been looked at closely.
