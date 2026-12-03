# Build

- Compile with `cargo check --locked --workspace`.
- Run the desktop game with `cargo run --locked --release -p terra-app`.
- Run the headless tests with `cargo test --locked --workspace`.
- Check formatting with `cargo fmt --all --check` and lint with `cargo clippy --locked --workspace --all-targets -- -D warnings`.
- The macOS graphics sandbox may hide the Metal adapter. If the desktop launch reports that it could not find a GPU, rerun outside the sandbox.

# Simulation and captures

```sh
cargo run --locked --release -p terra-cli -- simulate --seed 31742 --frequency 35 --years 100000000
cargo run --locked --release -p terra-app -- --check-gpu --capture build/terra-captures --audit
cargo run --locked --release -p terra-app -- --seed 60821 --age 45000000 --site glacier --capture build/terra-glacier
cargo run --locked --release -p terra-app -- --flight-replay build/terra-flight
cargo run --locked --release -p terra-app -- --benchmark-window flight
```

The desktop starts paused. Use the atlas to choose a time speed, switch layers,
generate a world or open a native checkpoint. Shift-click inspects a surface.
F12 captures the scene, and F11 toggles fullscreen.

Scientific baseline fixtures and regeneration instructions are in
`tests/fixtures/legacy/`. See `REBUILD-RESULTS.md` for measurements.
