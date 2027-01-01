# Terra — working rules

Terra is one living, Earth-like planet. A slider sets the speed of time, from real time, where you
walk on it, to continents drifting. It has no history and no script, and must never degenerate
or stop being interesting.
What it looks and feels like to explore wins over scientific fidelity.

- [docs/design.md](docs/design.md): how it works and why it is built this way.
- [docs/simulation.md](docs/simulation.md): how the planet lives, and how to judge it.
- [docs/worn.md](docs/worn.md): the land below 10 km, worn down by water tile by tile as one flies.
- [docs/clouds.md](docs/clouds.md): the clouds: why they are built so, and the stages still to come.

## Loop

1. Pick the change that most improves what is on screen.
2. Build it. Shaders are read from `crates/terra-render/shaders` at run time, so shader
   edits need no compile; press F5 in the window to reload them.
3. Look, always, at full size as well as on the contact sheet:

   ```sh
   cargo run --release --bin look -- shots                                           # 34 fixed views → build/look/now
   cargo run --release --bin look -- shots --only coast,peak                         # a few of them
   cargo run --release --bin look -- shots --at beach,0,0,3,50,-8,30,-50,101.3       # any view, at any second; --clear hides clouds; "a;b" for several
   cargo run --release --bin look -- sheet build/look/before/x.png build/look/now/x.png
   cargo run --release --bin look -- film --seed 7 --ages 0,100,400 --from 60,10 --plates # moving time
   cargo run --release -- --frames 3000 --pace 1 --toggle 1500                       # the window itself: drift, slow down, land
   cargo run --release -p terra-world --example life -- 7 48 10000 2500              # does it stay healthy for ever?
   cargo run --release --bin look -- ages --years 0,55000,82000,100000               # one place as an ice age passes
   cargo run --release --bin look -- walls                                           # is the ground torn anywhere? the worst sudden steps
   cargo run --release --bin look -- walk                                            # from trunk to trunk: does what is drawn block?
   cargo run --release --bin look -- clouds                                          # the clouds from all sides, with their cost (docs/clouds.md)
   cargo run --release --bin look -- weather --seed 7 --days 60 --every 10            # the planet's air as maps and numbers: awake, and not wild?
   cargo run --release --bin look -- land --seed 7 --until 1000 --every 25           # the living land: cost, health, do rivers stay?
   cargo run --release --bin look -- hours --pace 1200                               # time passing over one place
   cargo run --release --bin look -- worn --site -77.1/16.6                           # worn tiles: cost, do neighbours agree, the steepest step; a named site or degrees
   cargo run --release --bin look -- sound                                           # what it sounds like, as WAV files with levels
   cargo run --release --bin look -- flight --size 3840x2160 --scale 0.667           # motion and frame times
   ```

4. Compare with the previous version. Keep, fix or revert. Commit.

After two failed attempts at the same thing, change the approach.

## Layout

- `crates/terra-world`: the sphere, the laws, the planet's life, carved land and its files. No graphics.
- `crates/terra-render`: everything drawn, and the shaders. No windows, sound or watcher.
- `crates/terra`: the window, the clock, the journey, walking, sound and panel; `look` (`src/bin/look`)
  makes pictures and measurements. `look check --keep` before a change that must not alter anything,
  `look check` after it.

## Rules

- The app runs at every commit. `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings` pass.
- Budget: 8.3 ms a frame at 4K output on the RTX 5070 (120 Hz), 11 ms worst case.
- `terrain.wgsl` is the only definition of the ground. Drawing, walking and planting
  all go through it. Never write a second one on the CPU.
- Below 10 km, positions are offsets from a tile centre. Planet-sized `f32`
  coordinates and GPU `sin` of tiny angles have both already caused visible bugs.
- `epoch.wgsl` is the only definition of the land above 10 km; carving reads it back.
- Changing the simulation, `record.rs` or any `tape` means bumping `VERSION` in `life.rs`. The same
  planet number must always live the same life, or carved worlds on disk would not fit it.
- After changing the simulation, run six planets for 10,000 million years (docs/simulation.md).
- Changing `epoch.wgsl` or `carve.rs` or `ice.rs` output means bumping `CACHE_VERSION` in `store.rs`.
- Generated files go in `build/`, which is ignored.
