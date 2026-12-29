# Terra

A simulated planet you can fly down to and walk on. Plates, climate and rivers are
simulated first; everything you see is derived from them, from orbit to eye height,
without a loading screen.

```sh
cargo run --release
```

Needs [Rust](https://rustup.rs) and a GPU with Vulkan, DirectX 12 or Metal. The first
start simulates the world for about 20 seconds; later starts read it from `build/worlds`.

| Action | Control |
| --- | --- |
| Look | Click to capture the mouse, click again to release |
| Fly or walk | W A S D |
| Rise, descend | E or Space, Q |
| Faster, slower | Shift, Ctrl; scroll changes cruising speed |
| Move the sun | [ and ] |
| Let time pass | T |
| Time of day, seed and age | Tab |
| Photo, fullscreen, quit | F12, F11, Esc |

Speed follows height, so hold Q to land from anywhere. Near the ground you settle to
walking height. To lift off, hold E or Space, or look up and move forward.

Another world: press Tab, or `cargo run --release -- --seed 60821 --age 80` (age in millions of years).

[ROADMAP.md](ROADMAP.md) says where this is going, [docs/design.md](docs/design.md)
how it works, [AGENTS.md](AGENTS.md) how it is developed.
