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
