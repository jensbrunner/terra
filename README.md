# Terra

Watch a planet live: from an ocean of lava through the first seas, drifting continents and ice
ages to forests. Stop time anywhere, fly down and walk there. Plates, climate, plants and
rivers are simulated, and everything you see is derived from them.

```sh
cargo run --release
```

Needs [Rust](https://rustup.rs) and a GPU with Vulkan, DirectX 12 or Metal. A planet
met for the first time is simulated while you watch; it is kept in `build/worlds`, and the
next start opens on its present day.

| Action | Control |
| --- | --- |
| Look | Click to capture the mouse, click again to release |
| Fly or walk | W A S D |
| Rise, descend | E or Space, Q |
| Faster, slower | Shift, Ctrl; scroll changes cruising speed |
| Move the sun | [ and ] |
| Stop or start the ages | P, or the timeline; drag its hand to any time |
| Plates, their edges and speeds | M |
| Let the day pass | T |
| Sound on or off | N |
| Time of day, another planet | Tab |
| Photo, fullscreen, quit | F12, F11, Esc |

Speed follows height, so hold Q to land from anywhere. Near the ground you settle to
walking height. To lift off, hold E or Space, or look up and move forward.

Another planet: press Tab, or `cargo run --release -- --seed 60821`. Add `--age 4300` to open it at
an age in millions of years; today is 4567.

[ROADMAP.md](ROADMAP.md) says where this is going, [docs/design.md](docs/design.md)
how it works, [AGENTS.md](AGENTS.md) how it is developed.
