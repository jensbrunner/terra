# Refactoring plan (29 December 2026)

Goal: a codebase in which each idea exists once, under one name, in the place one would look for it.
Nothing that looks or works well today may get worse. This file goes away when the work is done; what
lasts moves to design.md.

## Assessment

About 17,700 lines: simulation 2,800, program 11,100, shaders 3,700. The parts are mostly sound. What has
grown without a plan is the middle: how they are joined.

**Sound, keep the ideas:** the simulation and its `Tape`; one definition of the ground; painting any
instant from two moments; the massif; river courses; sea, clouds, plants, sound; the pilot; the loop of
building and looking.

**Wrong at the root:**

1. *The land has no state of its own.* `Bake` is at once the picture for the graphics card, the file on
   disk and the land that ice goes on changing. `Country::of` guesses the land back from its picture:
   - Lakes are stored as ground filled to the brim, so they are gone once the land is taken up again.
     Measured on planet 31: 7,629 lake cells when carved, 0 when taken up, 1,678 after 1,000 years.
   - Rubble, and the height worn crust rises back to, are lost too (read from the code).
   - What ice did while one watched is forgotten on leaving; landing again loads the old file (same).
2. *The grid on the sphere is written again and again.* Cell to direction, direction to cell, neighbours
   and gutters are worked out by hand in `grid`, `bake`, `film`, `life`, `image`, `shots` and `planet`,
   and in `scene`, `terrain`, `epoch` and `home` among the shaders.
3. *Meaning sits in positions.* Maps are `[f32; 4]`, read as `ground[i][2]` or `life.z`. Bindings are
   matched by counting. A dozen structs are mirrored by hand between Rust and WGSL, and nothing checks them.
   The lapse rate is a constant in one place and a bare 0.0062 in three.
4. *`Renderer` knows everything.* 1,512 lines; `new` has 271 and `render` 245. A pass is spread over five
   places: layouts, pipelines, targets, bindings, drawing.
5. *`App` is a state machine that does not say so.* 33 fields; `pass_time` and `draw` steer by
   combinations of `stage`, `builder`, `ages`, `rising`, `still` and `begun`. Three kinds of background
   work are each built by hand.
6. *Layers point both ways.* The renderer imports the ear and the pilot, the tile tree imports the
   plants, the painter imports the thread that runs the simulation.
7. *Names tell old stories.* "Film", "reel" and "expose" come from recordings that are gone. Carved land
   is `Bake`, `world`, `Country` and `Prepared`. `Planet` is both the simulation and the tile tree.
8. *Checks miss the middle.* 19 tests, none for carving, routing, lakes, river courses, the file of a
   carved world, or the steps from watching to landing.

**Not worth doing:** a general engine or render graph (there are some 14 fixed passes); one simulation for
both scales (a million years a step and ten-kilometre glaciers cannot share a grid, only their laws);
rewriting plates, clouds, sea or plants, whose value is in their tuning.

## Shape

    planet ──moments──▶ globe ──height, climate──▶ land ──maps──▶ tiles ──▶ frame
    deep time           any instant                rivers, ice    ground    passes

State lives on the left. Everything to the right is worked out from it and can be thrown away.

| Crate | Holds | Knows nothing of |
| --- | --- | --- |
| `terra-world` | `sphere` (cube, grid, fields), `laws` (what both scales obey), `planet`, `land`, `store` | graphics, windows |
| `terra-render` | `gpu`, shaders, `globe`, `tiles`, `plants`, `sea`, `sky`, `frame` | windows, sound, who watches |
| `terra` | `clock`, `journey`, `pilot`, `ear`, `sound`, `ui`, window; and `look`, a second program for pictures and measurements | |

- **`Land`** has named fields (bed, rest, ice, till, worn, rain, warmth, hardness, cover). Processes change
  it: `rivers::carve`, `ice::step`. `Land::maps()` draws it up. The file on disk is the `Land`.
- **`Grid` and `Field`** are the only code that knows how cells lie on the sphere.
- **Shaders** get their constants from Rust, include one `sphere.wgsl`, and read maps through named
  functions. A test compares the layout of every shared struct on both sides.
- **A pass** is one type that owns its pipeline, its targets and its drawing. `frame` is the list of them.
- **`Clock`** turns the slider into hours, season, ice age and million years. Pure, and tested.
- **`Journey`** is an enum whose states carry what they need: watching, carving, arriving, landed, lost.
- **`Worker`** is the one way to do something in the background.

## Steps

Each ends with a program that runs, all checks passing, and a commit.

0. **Net.** `check` compares a life, a carved land and the 22 views with those of the last commit, byte by
   byte. This works: eight views and a carved land came out identical twice. Add tests for routing, lakes,
   courses and files, and for shared structs.
1. **Sphere.** One grid, one field type. Everything moves onto them.
2. **Land.** State apart from maps. Then, as a change of its own, lakes last, and a changed land is still
   changed when one returns to it.
3. **Shaders.** Shared constants and sphere, named maps, named bindings.
4. **Frame.** Passes as units; tiles, plants and sea behind the same small interface.
5. **Journey.** Clock, states, one worker.
6. **Crates and names.** Split, rename, move the tools out, remove leftovers, rewrite design.md.

**Rule:** a commit either moves code or changes what it does, never both. Moving means byte-identical
pictures and maps. If floating-point order makes that impossible, the views are compared by eye and the
commit says so. Frame times may not get worse, and neither may the time to land.

After that: hills for the lowlands (step 2 and 3 make that one place to change), then speed.
