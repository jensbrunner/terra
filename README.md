# Terra

Terra is a desktop simulation for exploring a generated, evolving planet. Fly down from orbit, land, and walk the same terrain. Seeded worlds model plate tectonics, climate, and drainage. The desktop atlas shows those fields alongside terrain and surface materials that respond to land cover, soil moisture, snow, and ice. At low altitude and on foot, suitable ground supports seeded stands of trees and meadow plants.

## Run the desktop app

Install Rust with `rustup` and run from the repository root. The repository pins Rust 1.99.0 in [rust-toolchain.toml](rust-toolchain.toml).

```sh
cargo run --locked --release -p terra-app
```

The desktop app has been verified on macOS with Metal. If the launch reports that it cannot find a GPU inside a sandbox, run it from a native macOS terminal.

Terra opens maximized and starts paused above the planet. Press F11 for fullscreen. Fly and land with the same controls at every altitude. Use **Time speed** to advance the simulation and **Map layer** to inspect fields such as elevation, rainfall, runoff, or seasonal snow. **World settings** generates a new seeded planet, and **Checkpoint** saves or opens a world.

The atlas shows **Visible terrain** when the displayed terrain and simulation are in different years or worlds.

| Action | Control |
| --- | --- |
| Fly or walk | WASD |
| Look | Right-click to capture the mouse, then move it |
| Rise or descend | E / Q |
| Adjust travel speed | Scroll |
| Boost or make precise movements | Hold Shift / Control |
| Look straight at the planet | Home |
| Release the mouse | Esc or right-click |
| Inspect a surface | F with the mouse captured, Shift-click with it free |
| Pause or resume | Space |
| Toggle the atlas | Tab |
| Toggle fullscreen | F11 |
| Capture a screenshot | F12 |

Hold Q to approach the surface. Terra waits above the terrain while the local landing area refines, then lets you descend to walking height. E lifts you off again. Inspecting a surface reports the displayed terrain. A wet hit shows water type, level, depth, and available basin or reach IDs. Levels are relative to the current sea datum. Grounded ice contributes to terrain height. Seasonal snow and floating sea ice affect surface appearance.

Enable **Day/night lighting** in the atlas to follow the simulated sun. It starts off. The **Clouds** checkbox controls the weather layer in Natural views from orbit and higher aircraft altitudes. Clouds are suspended at Max. Use `--no-clouds` to start without them. Choose **Paused** for close ground inspection. **Max** prioritizes simulation throughput and uses aggregate canopy colour. Trees and ground refinement return when you pause.

Choose **Scenic views → Highest relief** for a low approach to the world's highest land cell. To fly the default world's mountain fixture directly, run:

```sh
cargo run --locked --release -p terra-app -- --start-at mountains
```

Open the north-bank clearing in the shared valley and explore it on foot with WASD. Trunks block movement once the nearby plants load. To visit another location, inspect it and choose **Scenic views → Approach inspected site**, then descend.

```sh
cargo run --locked --release -p terra-app -- --start-at forest-ground
```

## Run without a window

```sh
cargo run --locked --release -p terra-cli -- simulate --seed 31742 --frequency 35 --years 1000000
```

The CLI prints a scientific summary. Use `--save PATH` and `--load PATH` to continue a world across runs. Use the `terrain` subcommand to export survey grids and hillshades.

```sh
cargo run --locked --release -p terra-cli -- --help
```

## Capture a reproducible view

Run the desktop visual lab with the shared valley fixture. The app saves PNGs, camera settings, and terrain and water ray samples under the output directory. The maximized diagnostic window uses the display’s native scale.

```sh
cargo run --locked --release -p terra-app -- --check-gpu \
  --diagnostic-maximized --lab build/terra-valley --fixture valley-low --physical-light
```

Try `valley-flythrough` for the river sequence, `valley-mouth` for the outlet, and `valley-shore` for the shoreline on foot. The forest route uses `forest-orbit`, `forest-10km`, `forest-1km`, `forest-100m`, and `forest-ground`. Use `forest-edge` for the moving forest sequence and `--no-vegetation` for the material-only comparison. Add `--lab-low-sun` for a fixed low-angle sun, `--solar-time` for the simulated calendar sun, or `--clouds` for a matched cloud-on capture.

Add `--lab-no-motion-photos` to time the forest-edge route with in-motion captures disabled.

## Workspace

| Crate | Role |
| --- | --- |
| [`terra-core`](crates/terra-core) | Headless planetary simulation and checkpoint format |
| [`terra-landscape`](crates/terra-landscape) | Geographic fields, canonical terrain and water queries, ecological materials, and terrain detail levels |
| [`terra-app`](crates/terra-app) | Bevy desktop renderer, atlas, camera controls, and visual lab |
| [`terra-cli`](crates/terra-cli) | Headless simulation, terrain surveys, and scientific reference comparisons |

## Documentation

The [Terra handbook](docs/README.md) is a code-grounded guide to the project:
architecture, simulation model, landscape reconstruction, renderer, CLI, data
formats, development workflow, phase history and glossary.

## Development and project status

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The [scientific reference fixtures](tests/fixtures/legacy/README.md) document the headless baseline.
