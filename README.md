# Terra

Watch an Earth-like planet live. One slider sets the speed of time: in real time you walk through its
forests and along its beaches; push it up and days race by, then continents drift, gather into one,
and break apart again, for as long as you care to watch. Plates, climate, plants and rivers are
simulated, and everything you see is derived from them.

```sh
cargo run --release
```

Needs [Rust](https://rustup.rs) and a GPU with Vulkan, DirectX 12 or Metal. A new planet
takes some seconds to take shape. It is saved in `build/worlds` when you close the window, and goes on
from there next time.

| Action | Control |
| --- | --- |
| Look | Click to capture the mouse, click again to release |
| Fly or walk | W A S D |
| Rise, descend | E or Space, Q |
| From orbit: turn the planet, come closer or go away | A, D, E, Q; W, S |
| Faster, slower | Shift, Ctrl; scroll changes cruising speed |
| Move the sun | [ and ] |
| Speed of time | The slider, or , and . |
| Real time and back to drifting continents | P |
| Plates, their edges and speeds | M |
| Sound on or off | N |
| Time of day, another planet | Tab |
| Photo, fullscreen, quit | F12, F11, Esc |

Speed follows height, so hold W to come down from orbit, looking at the planet, and Q to land from there. Near the ground you settle to
walking height. To lift off, hold E or Space, or look up and move forward. Continents only move while
you are high up: flying down slows time to real time, and speeding it up lifts you into orbit.

Another planet: press Tab, or `cargo run --release -- --seed 60821`.

[docs/design.md](docs/design.md) says how it works, [AGENTS.md](AGENTS.md) how it is developed.
