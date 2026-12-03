# Terra rebuild results

## M0 · Reference

Main began at `25da118` (“Backup before rebuild”), with scientific and rendering
sources identical to `f79fc43`. The Plan 6 results are available at that earlier
revision. Its final 440 km OpenGL replay found a raster GPU p95 of 16.5 ms for
seed 31742 and 13.9 ms for seed 60821. Mixed-density edge joins, silhouette
errors and residency changes remained open.

Gradle passed its native initialization when run outside the sandbox. It then
failed to resolve several published KorGE 7.0.0-SNAPSHOT modules online and
offline. The unmodified physics sources compile directly with Kotlin/JVM
2.4.21 and run with OpenJDK 26.0.2. The warmed synchronous simulation over
20–80 Myr at frequency 35 and seed 31742 achieved 4.172, 4.151 and 4.189 Myr/s
on the 15-core Apple M5 Pro with 24 GB memory. This is a baseline for the
same headless workload. The legacy interactive baseline currently relies
on the measurements recorded in Plan 6.

The reference exporter produced initial and evolved topology, crust, water
and climate datasets for frequencies 1, 2, 8 and 35, including seed 31742,
60821 and −17. The small CSV fixtures are in `tests/fixtures/legacy`.
The exporter reproduces larger arrays and version 7 checkpoints.

## M1 · Native Metal feasibility

Bevy 0.20 and bevy_egui 0.43.1 built with Rust 1.99.0. The debug
application opened on macOS 27.2.1 with the native Apple M5 Pro Metal
adapter. The adapter reported timestamp query support and support for
`R32Float` sampling. A one-time dispatch used `textureLoad` to produce
four values exactly matching the CPU. It used Bevy's existing device
and queue. The desktop run resized from 1080 × 760 to 960 × 640 and
exited via Bevy. The software sandbox did not expose a graphics adapter.

The orbit, ground and rebased views are in `build/plan7-native/`. The
original embedded survey-marker glTF is animated and casts a shadow on
the curved terrain in the standard PBR pass. A 64 m origin shift uses
double-precision positions before converting to render-local floats.
Measured frame deltas were 8.85 ms p50 and 10.39 ms p95 over 661 frames
across the prototype's orbit and ground sequence. These are display
frame deltas including presentation pacing. GPU durations, quantitative
rebase image comparison, standalone UI focus and other platforms remain
unverified.

The headless crate already passes the calendar and mesh invariants and
two Kotlin fixtures for topology, initial terrain and drainage routing.
The new plate-local solver still requires coupled parity validation.
