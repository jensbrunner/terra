# Terra — working rules

Terra simulates the whole life of a planet, lets you watch it from orbit, stop anywhere in
time, fly to the ground and walk on it.
What it looks and feels like to explore wins over scientific fidelity.

- [ROADMAP.md](ROADMAP.md): visual direction, what is next, what is weak, milestone log.
- [docs/design.md](docs/design.md): how it works and why it is built this way.
- [docs/simulation.md](docs/simulation.md): how a planet's life is simulated, and how to judge it.

## Loop

1. Pick the change that most improves what is on screen.
2. Build it. Shaders are read from `crates/terra/shaders` at run time, so shader
   edits need no compile; press F5 in the window to reload them.
3. Look, always, at full size as well as on the contact sheet:

   ```sh
   cargo run --release -- shots                      # 22 fixed views → build/look/now
   cargo run --release -- shots --only coast,peak    # a few of them
   cargo run --release -- shots --at beach,0,0,3,50,-8,30,-50,101.3   # any view, at any second; --clear hides clouds
   cargo run --release -- sheet build/look/before/x.png build/look/now/x.png
   cargo run --release -- film --seed 7 --ages 70,1200,4300 --from 60,10 --plates   # moving time
   cargo run --release -- walk                       # from trunk to trunk: does what is drawn block?
   cargo run --release -- sound                      # what it sounds like, as WAV files with levels
   cargo run --release -- flight --size 3840x2160 --scale 0.667   # motion and frame times
   ```

4. Compare with the previous version. Keep, fix or revert. Commit. Update ROADMAP.md.

After two failed attempts at the same thing, change the approach.

## Rules

- The app runs at every commit. `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings` pass.
- Budget: 8.3 ms a frame at 4K output on the RTX 5070 (120 Hz), 11 ms worst case.
- `terrain.wgsl` is the only definition of the ground. Drawing, walking and planting
  all go through it. Never write a second one on the CPU.
- Below 10 km, positions are offsets from a tile centre. Planet-sized `f32`
  coordinates and GPU `sin` of tiny angles have both already caused visible bugs.
- `epoch.wgsl` is the only definition of the land above 10 km; the bake reads it back.
- Changing the simulation or `record.rs` means bumping `VERSION` in `chronicle.rs`. It must live
  the same life for the same seed, or a film cut short could not be continued.
- Changing `epoch.wgsl` or `bake.rs` output means bumping `CACHE_VERSION` in `world.rs`.
- Generated files go in `build/`, which is ignored.
