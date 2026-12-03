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

## M2 · Native scientific core

The Rust implementation preserves the Kotlin icosphere ordering, seeded
initial terrain, material-frame tectonics, conserved sediment transfer,
sea-level solve, Priority-Flood routing, connected lakes, seasonal heat and
vapor transport, soil and snow, vegetation, grounded ice, slower CO₂
feedback, and geological event order. Heat still uses a multigrid
preconditioner for its annual mean and harmonic balance. The Rust heat
solver evaluates dot products in cell order, and surface water uses cubic
metres for transfers. These can change numerical rounding. Native saves
use versioned atomic checkpoints with a separate magic and slot.

| Verification | Result |
| --- | --- |
| Frequency 35, seed 31742, initial and one geological event | 100% agreement in plate assignments and drainage receivers. Bed, air temperature, runoff and ice errors round to zero at six decimal places. |
| Frequency 35, seed 31742, first erosion event | 100% agreement in plates and drainage receivers. Largest precipitation error below 0.00001 mm/yr. |
| Frequency 35, seed 60821, first erosion event | 100% agreement in plates and drainage receivers. Bed RMSE 0.000214 m, maximum 0.021568 m. Precipitation RMSE 0.042525 mm/yr and maximum 3.964139 mm/yr. |
| Frequency 8, seed −17, 100 Myr | Plate and receiver assignments agree in every cell. Bed and annual temperature errors round to zero at six decimals. |
| Frequency 8, seed −17, 1 Gyr | Plate and receiver assignments agree in every cell. Bed RMSE 0.462 m, maximum 13.9 m. Temperature RMSE 0.00105 °C. Land fraction 37.27% in both. |
| Save and continue | Weather and representative stepping reproduced bed, soil, CO₂ and temperature after reload on the tested world. Corrupt input was rejected. A stowed survey marker kept its identity and location. |
| Geographic independence | Generating and recoloring terrain before evolution produced the same headless bed and CO₂ as evolving without terrain. |

The matched warmed headless run at frequency 35 and seed 31742 advanced
from 20 to 80 Myr in 12.055 s, or 4.977 Myr/s, with a Rust release build.
The legacy synchronous median was 4.172 Myr/s on the same machine. The
comparison used the same integration horizon and fidelity. Frozen
frequency-35 fixtures and the frequency-8 long run checked the underlying
workload. Reproduce the headless CLI benchmark with the following command.

```sh
cargo run --release -p terra-cli -- simulate --seed 31742 --frequency 35 --warmup-years 20000000 --years 60000000
```

## M3 · Interactive native planet

The Bevy application reads immutable snapshots owned by a dedicated
simulation thread. The bounded command channel carries pacing, regeneration,
save, load and survey marker actions. Geography and geology arrays are
shared across snapshots at the same geological revision. Orbit and aircraft
navigation, pause/realtime/paced/Max time, seed and terrain settings, nine map
layers, inspection against rendered triangles, fullscreen and screenshots
are available in the desktop build.

On the M5 Pro at 1080 × 760, live Max over the 20–80 Myr publication
window reached 3.896 Myr/s in orbit and 3.806 Myr/s in the aircraft
view. Frame-delta p95 was 22.72 and 23.09 ms respectively. These
are the integrated native build's measurements with the debug Bevy
profile and optimized scientific kernels. Plan 6's interactive Max
measurements are the historical comparison. Publication granularity
and desktop scheduling affect both measurements.

## M4 · Landscape and graphics

The cube-sphere selects a balanced cut of standard depth-tested meshes.
Siblings share dyadic samples. A fine edge follows the coarser edge's
triangles. New cuts publish only after GPU mesh preparation and each
cut covers the sphere. Six roots provide initial and Max coverage.
An immutable regional heightfield uses a bounded cache, fixed halos,
drainage-weighted incision, downhill sediment movement, talus transport,
and finer terrain-conditioned detail. Sea and inferred inland water
are explicit surfaces clipped against the same bed used by picking.
Grounded ice contributes to solid terrain height.

The 440 km out-and-back Mountain route at 10 km altitude had terrain
under the nadir on all 889 sampled frames. Display frame deltas were
16.55 ms p50 and 22.68 ms p95, including scheduling and presentation.
This run exercised stationary captures and continuous motion with the
native async terrain worker. The Plan 6 OpenGL timings are GPU elapsed
queries from replay and have a different measurement boundary. Metal
device timestamps were available, but Bevy did not supply per-pass GPU
timings for this Metal run.

A cut swap is atomic. Newly refined dry interiors can morph from
the resident parent triangles using Bevy mesh morph weights. The shared
edge stays sewn while those interiors move. Coarsening, wet leaves
and coarse-horizon changes publish as coherent cuts. CPU tests check
stitched edges, rendered-triangle queries and reconstruction identity.
A general 1–2 pixel bound at the horizon remains unverified. The solid
material uses rebase-stable, filtered normal and color variation.
Regional water is inferred from the reconstructed terrain. Continuous
fine river crossings and lake outlines across every page still need
validation.

Matched 64 km hillshades at 250 m spacing are in
`build/plan7-dem/alpine-comparison.png`. The Copernicus Alpine crop has
3,795 m relief, with p50 and p90 slopes of 26.13° and 38.73°. The
initial seed-31742 mountain survey has 1,765 m relief and 8.01° / 16.58°
slopes. Seed 60821 at 45 Myr reaches 3,065 m relief and 9.37° / 19.74°
slopes in its mountain crop. The reconstructed ranges remain smoother
than the Swiss Alps, with particularly subdued lowland and arid relief.
Coastal, humid hills, arid, floodplain and glaciated raw terrain samples
are also in the survey output. [Copernicus DEM](https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM)

Regional reconstruction draws on the published approaches for fluvial,
thermal and depositional refinement and the quadtree LOD literature.
The implementation and the glTF survey marker were authored in this
repository. [Schott et al.](https://h-schott.github.io/p/mserosion/) ·
[Tzathas et al.](https://www-sop.inria.fr/reves/Basilic/2024/TGSC24/) ·
[CDLOD](https://github.com/fstrugar/CDLOD)

## M5 · Ground integration

The ground fixture uses the same solid mesh as the walking camera and
ray picking. The view reaches a standing height of 1.68 m above that
mesh. An original animated glTF survey marker and a shelter share its
lighting, shadows, depth and planet-fixed positions. The marker's
deployment state belongs to the world save. The walking camera collides
with both the terrain and shelter. Rebased, orbit, aircraft and ground
captures are under `build/plan7-release-preview` and
`build/plan7-release-60821`. Native runtime screenshots
use a dedicated offscreen target and async texture readback. On this model
of Mac the Bevy window screenshot path sometimes returned only black
pixels despite a correct live image.

Rust formatting, workspace tests, Clippy and native macOS runs passed.
The Kotlin/KorGE entrypoint, Gradle files, and old OpenGL probes are
preserved in Git at `f79fc43`. The legacy exporter reproduced the
archived fixtures after their removal from the active tree.
The Linux and Windows graphics runtime, GPU frame timestamps on Metal and
the visual acceptance bar for all requested biomes remain unverified.

The optimized desktop build verified Metal compute and captured the
mountain view at 10 km altitude. Its 105 sampled solid hits within 45 km
had p50 reprojection error of 0.376 px and p95 of 1.638 px against the
canonical surface. The maximum was 4.468 px. The audit excludes water and
does not bound grazing-horizon error. The optimized orbit-to-ground
capture sequence measured 16.60 ms p50 and 18.28 ms p95 in display frame
deltas. After an origin shift, 99.04% of 574,450 non-marker ground pixels
were identical, with p95 maximum-channel difference of 0/255.

At seed 60821 and 45 Myr, the glacier capture's 111 foreground solid
samples measured 0.433 px p50, 2.233 px p95 and 3.042 px maximum.
The optimized native sequence measured 18.06 ms p95. The release
mountain and glacier captures are in `build/plan7-native-final/`.

The headless release build also completed a full frequency-35 run
to 1 Gyr, including 2,560 geological steps. The final world had 30.71%
land, a −608.805 m sea datum, a 15.91 °C area-weighted mean temperature,
and 215.1 ppm CO₂. It took 337.5 s while other verification work was
running. The 20–80 Myr isolated window above is the paired throughput
measurement.

Final release replays repeated the 440 km out-and-back at 10 km on both
reference seeds. The seed-31742 run covered 955/955 sampled nadirs and
measured 17.80 ms p95 frame delta. Seed 60821 covered 960/960 with
18.12 ms p95. Both sets of fixed captures are in
`build/plan7-native-final/route-31742/` and
`build/plan7-native-final/route-60821/`.
