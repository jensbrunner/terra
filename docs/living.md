# The living land

The plan of 31 December 2026: the land is never made, it is always there and always changing. Four rules:

1. **One lasting land.** Uplift, rivers, ice and sediment change the same rock. Nothing is carved afresh on arrival.
2. **Matter is conserved.** What a river takes from a range fills a plain or a delta.
3. **Every process has its clock.** At a given pace it is frozen, simulated, or in balance.
4. **Compute only what can be seen changing.**

## Steps, and what each must show before the next

| | Step | Passes when |
| --- | --- | --- |
| 1 | 10 km land on the graphics card: uplift, rivers, sediment (`living.wgsl`) | a step costs about 2 ms a frame when spread out; rivers stay put; the land is sound after 1,000 million years |
| 2 | Plates carry the land, landing starts from it, and it tells the plates what was worn | landing takes less than half as long; `life` stays healthy |
| 3 | Rivers belong to the land; hills are shaped around them | no worse in `look walls` |
| 4 | Dunes, bends, shores and forests move with time | seen in pictures at several paces; frame times hold |
| 5 | Mountains differ by rock, rain, ice and age | pictures |
| 6 | One river plain simulated locally, as a trial | kept only if it looks better than the formula |

## Where it stands

- **1 is done.** 33-39 ms a moment, in 24 slices ahead of the clock. Over 1,000 million years 82-90 % of rivers stay in
  their bed from one moment to the next, as many as when carved afresh, and land stays at 29-33 %.
- **2 is done in part.** Landing starts from the living land, but takes 5.8 s instead of 6.4: ice and the filing of
  reaches take most of it. The planet is *not* told what the finer land lost. Answers from the card come late and
  differ between cards, and the same planet number must always live the same life. Instead the planet now carries its
  own debris down whole rivers to the sea, so that both build the same coasts.
- **3 is done.** The sides of valleys rise from the rivers of the living land, and the bends are those of 6.
- **4 is done** but for shores, which move with the sea of the ice ages only.
- **5 is done.** Four kinds of mountains, views 05 and 31 to 34. Relief stands in for age, which the maps do not hold.
- **6 is kept.** Simulated bends look far better than the sine waves they replace, which left stubs, corners and pools. To
  simulate every river took minutes, so one river lives once, in widths of itself, with sixty pictures over 120,000 years (`meander.rs`), and pieces of it
  are laid along every large river on level ground (`rivers.rs`). They move with the years, are cut off, and leave lakes
  that silt up from their ends. Its valley widens and narrows, or every bend would look like the last (`look meander` draws it). A piece
  starts over after 120,000 years, which shows as a sudden change of course. Landing takes some 2 s longer for it.
- **Matter is not strictly conserved yet:** filling a hollow raises land that no river has paid for.

A planet must give the same land on every run. `look check --keep` and then `look check` show whether it does: places in the
list of land change from run to run, so nothing in `living.wgsl` may choose by them.

## How a step works

The globe is shown by carrying two moments of the planet along with their rock and blending them (`epoch.wgsl`).
The land does the same: it is worked out once for each moment, 4 million years apart, and kept as what
rivers have taken from, or added to, the land the crust would make (`worn`). So it slides with its plate without
being resampled every frame.

A river bed is cut by a rule in which its new height is a straight function of the new height downstream. Straight functions chain:
the rule of a cell and that of the cell below make one rule for two cells, then four, then eight. Twelve doublings solve
every river on the planet at once, exactly, on any number of threads. Rain and sediment are summed the same way.
Hollows find the lowest pass out of them, all at once, and join their neighbours until everything drains.
