//! Deterministic flight, Max-window and publication-stress measurement drivers.
//!
//! Each `--flight-replay`, `--benchmark-window` or `--stress-publication` mode
//! installs [`drive`] as an `Update` system after `move_origin`. It owns the camera
//! pose and speed changes for the run, samples Bevy diagnostics, prints a report and
//! exits the app with success or error.
//!
//! # Measurement boundaries
//!
//! The three series answer different questions and must not be substituted:
//!
//! * **frame delta** — `Time<Real>` frame interval, i.e. display cadence including
//!   vsync and every main-thread cost. This is not GPU time.
//! * **opaque render pass CPU** — Bevy's
//!   `render/main_opaque_pass_3d/elapsed_cpu`, the time spent recording the opaque 3-D
//!   pass on the CPU.
//! * **opaque render pass GPU** — the same pass's `elapsed_gpu`. It requires timestamp
//!   query support; on the tested Metal device it is frequently absent, so an empty
//!   series is a normal result and is reported as "no samples", never as zero
//!   milliseconds.
//! * **displayed snapshot lag** — simulated time between the newest snapshot and the
//!   one the cut was built from, in Myr.
//! * **snapshot age** — wall-clock age of `TerrainView::published_at`, in ms.
//!
//! Lag and age are both "how far behind is the picture", but one is simulation time
//! and the other is wall time. Keep them separate.
//!
//! # Flight replay
//!
//! Starts from the highest suitable relief and flies 440 km out and back, eight
//! seconds each way, sampling only between 3 s and 19 s so start-up and shutdown are
//! excluded. Nadir patch changes count transitions; the first sample is not a change.
//!
//! # Max benchmark
//!
//! Runs Max and records only inside the 20–80 Myr window; it fails the run if 80 Myr
//! is not reached within 120 s.
//!
//! # Publication stress
//!
//! Cycles speeds, regenerates the world and requires the new cut to settle within 120 s,
//! where "settled" means the drawn world matches the published one, the speed is
//! paused and `TerrainView::busy()` is false.
//!
//! See `docs/05-rendering-app.md` §10–11.

use std::{path::PathBuf, time::Instant};

use bevy::{
    diagnostic::{DiagnosticPath, DiagnosticsStore},
    prelude::*,
};
use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, time::MILLIS_PER_YEAR};

use crate::{
    Atlas, CameraRig,
    invocation::Args,
    lab::{Mode, Pose},
    mountain_flight_start,
    photo::Photo,
    terrain_render::TerrainView,
    worker::{Command, Speed, Worker},
};

/// State of the active measurement run.
#[derive(Resource)]
pub struct Replay {
    run: Run,
    started: Option<Instant>,
    /// Wall-clock frame intervals in milliseconds (`Time<Real>`), not GPU time.
    frames_ms: Vec<f32>,
    opaque_cpu: RenderSamples,
    opaque_gpu: RenderSamples,
    /// Simulated-time distance between published and drawn snapshots, in Myr.
    lag_myr: Vec<f32>,
    /// Wall-clock age of the drawn cut's snapshot at sample time, in ms.
    lag_ms: Vec<f32>,
    start_direction: DVec3,
    east: DVec3,
    latitude_deg: f64,
    last_stop: usize,
    reached: [Option<Instant>; 2],
    covered: usize,
    nadir_changes: usize,
    last_patch: Option<terra_landscape::TileKey>,
    measured_frames: usize,
    stress_world: Option<uuid::Uuid>,
}

/// Which driver the process arguments selected.
enum Run {
    /// 440 km out-and-back flight, writing screenshots into the folder.
    Flight(PathBuf),
    /// Max-throughput window benchmark in the given camera mode.
    Max(Mode),
    /// Speed/world/publication stress with a settle requirement.
    Stress,
}

impl Replay {
    /// The first matching driver flag wins; arguments are scanned in order.
    pub fn parse(args: &Args) -> Option<Self> {
        let mut args = args.raw().iter();
        let run = loop {
            match args.next()?.as_str() {
                "--flight-replay" => {
                    let folder = PathBuf::from(args.next()?);
                    std::fs::create_dir_all(&folder).expect("create replay directory");
                    break Run::Flight(folder);
                }
                "--stress-publication" => break Run::Stress,
                "--benchmark-window" => {
                    let view = if args.next()?.as_str() == "flight" {
                        Mode::Flight
                    } else {
                        Mode::Orbit
                    };
                    break Run::Max(view);
                }
                _ => {}
            }
        };
        Some(Self {
            run,
            started: None,
            frames_ms: Vec::new(),
            opaque_cpu: RenderSamples::default(),
            opaque_gpu: RenderSamples::default(),
            lag_myr: Vec::new(),
            lag_ms: Vec::new(),
            start_direction: DVec3::ZERO,
            east: DVec3::ZERO,
            latitude_deg: 0.0,
            last_stop: usize::MAX,
            reached: [None, None],
            covered: 0,
            nadir_changes: 0,
            last_patch: None,
            measured_frames: 0,
            stress_world: None,
        })
    }
}

/// Resources the drivers read; bundled because `drive` exceeds the argument budget.
#[derive(bevy::ecs::system::SystemParam)]
pub struct ReplayInputs<'w, 's> {
    atlas: Res<'w, Atlas>,
    terrain: Res<'w, TerrainView>,
    worker: Res<'w, Worker>,
    clock: Res<'w, Time<Real>>,
    diagnostics: Res<'w, DiagnosticsStore>,
    window: Single<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
}

/// Advance one measurement run and exit when it finishes.
///
/// Returns until both a snapshot and at least one terrain tile exist, so a run never
/// measures an empty scene. The first iteration applies the starting camera mode,
/// starts the benchmark speed or records the stress world; later iterations drive
/// motion and sampling. All timing samples are appended on the main thread and
/// reported by [`report`].
pub fn drive(
    mut replay: ResMut<Replay>,
    mut rig: ResMut<CameraRig>,
    input: ReplayInputs,
    mut photos: MessageWriter<Photo>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(world) = &input.atlas.latest.snapshot else {
        return;
    };
    if input.terrain.tiles() == 0 {
        return;
    }
    if replay.started.is_none() {
        let mode = match replay.run {
            Run::Flight(_) => Mode::Flight,
            Run::Max(mode) => mode,
            Run::Stress => Mode::Flight,
        };
        if mode == Mode::Flight {
            let position = mountain_flight_start(world);
            replay.start_direction = position;
            replay.east = crate::camera::tangent(position).0;
            replay.latitude_deg = position.z.asin().to_degrees();
            rig.hold_pose(Pose::approach(position));
        } else {
            let pose = Pose::globe(rig.direction);
            rig.hold_pose(pose);
        }
        if matches!(replay.run, Run::Max(_)) {
            input
                .worker
                .send(Command::Pace(Speed::Max))
                .expect("start window benchmark");
        }
        if matches!(replay.run, Run::Stress) {
            replay.stress_world = Some(world.world_id);
        }
        replay.started = Some(Instant::now());
    }
    let elapsed = replay.started.unwrap().elapsed().as_secs_f64();
    let mut finished = false;
    let mode = match &replay.run {
        Run::Flight(folder) => {
            let folder = folder.clone();
            // Out for 8 s (t 0→1) then back (t 1→2), a triangle-wave distance profile.
            let out_seconds = 8.0;
            let t = ((elapsed - 3.0) / out_seconds).clamp(0.0, 2.0);
            let distance_m = (1.0 - (1.0 - t).abs()) * 220_000.0;
            let angle = distance_m / PLANET_RADIUS_M;
            let direction = replay.start_direction * angle.cos() + replay.east * angle.sin();
            rig.hold_pose(Pose {
                heading: 0.19,
                ..Pose::approach(direction)
            });
            // One PNG per quarter of the profile (five waypoints, 0..=2 → 0..=4).
            let checkpoint = (t * 2.0).floor() as usize;
            if checkpoint != replay.last_stop && (elapsed > 2.7 && elapsed < 20.0) {
                photos.write(Photo(folder.join(format!("flight-{checkpoint}.png"))));
                replay.last_stop = checkpoint;
            }
            // Sample inside the steady flight only; the boundaries are excluded.
            if (3.0..19.0).contains(&elapsed) {
                replay.frames_ms.push(input.clock.delta_secs() * 1000.0);
                replay.measured_frames += 1;
                replay.opaque_cpu.record(&input.diagnostics, &OPAQUE_CPU);
                replay.opaque_gpu.record(&input.diagnostics, &OPAQUE_GPU);
                let patch = input.terrain.patch_at(rig.direction);
                replay.nadir_changes +=
                    usize::from(replay.last_patch.is_some() && replay.last_patch != patch);
                replay.last_patch = patch;
                if input.terrain.ground_at(rig.direction, 0).is_some() {
                    replay.covered += 1;
                }
            }
            if elapsed >= 21.0 {
                finished = true;
            }
            "Flight replay"
        }
        Run::Stress => {
            let stage = (elapsed / 0.3) as usize;
            let actions = [
                Speed::Max,
                Speed::Paused,
                Speed::Years,
                Speed::Max,
                Speed::Realtime,
                Speed::Paused,
                Speed::Millennium,
                Speed::Max,
            ];
            if stage != replay.last_stop {
                if let Some(&speed) = actions.get(stage) {
                    input
                        .worker
                        .send(Command::Pace(speed))
                        .expect("switch stress pace");
                } else if stage == actions.len() {
                    let settings = terra_core::simulation::WorldSettings {
                        seed: -17,
                        ..world.settings
                    };
                    input
                        .worker
                        .send(Command::Generate(settings))
                        .expect("regenerate stress world");
                }
                println!(
                    "stress stage {stage} latest_world={} {}",
                    world.world_id,
                    input.terrain.diagnostic()
                );
                replay.last_stop = stage;
            }
            finished = replay.stress_world != Some(world.world_id)
                && input.atlas.latest.speed == Speed::Paused
                // Settled means published == drawn and no build/upload pending.
                && input
                    .terrain
                    .world()
                    .is_some_and(|shown| shown.world_id == world.world_id)
                && !input.terrain.busy()
                && elapsed > 3.0;
            // A regenerated air cut now needs the 120 s batch deadline: the settled
            // 10 km and 290 km cuts measure ~17 s and ~33–40 s, and a level-11
            // mid-orbit coast takes longer.
            if elapsed > 120.0 && !finished {
                error!(
                    "Publication stress did not settle. {}",
                    input.terrain.diagnostic()
                );
                exit.write(AppExit::error());
                return;
            }
            "Publication stress"
        }
        Run::Max(_) => {
            let year = world.time.years();
            // Ignore the warm-up and the final overrun: the reported window is 20–80 Myr.
            if year >= 20_000_000 {
                if replay.reached[0].is_none() {
                    replay.reached[0] = Some(Instant::now());
                }
                replay.opaque_cpu.record(&input.diagnostics, &OPAQUE_CPU);
                replay.opaque_gpu.record(&input.diagnostics, &OPAQUE_GPU);
                replay.frames_ms.push(input.clock.delta_secs() * 1000.0);
                if let Some(shown) = input.terrain.world() {
                    let lag = world
                        .time
                        .elapsed_millis()
                        .saturating_sub(shown.time.elapsed_millis());
                    replay
                        .lag_myr
                        .push((lag as f64 / (1e6 * MILLIS_PER_YEAR as f64)) as f32);
                }
                if let Some(published) = input.terrain.published_at() {
                    replay
                        .lag_ms
                        .push(1000.0 * published.elapsed().as_secs_f32());
                }
            }
            if year >= 80_000_000 || elapsed >= 120.0 {
                replay.reached[1] = Some(Instant::now());
                finished = true;
            }
            "Live Max"
        }
    };
    if finished {
        if matches!(replay.run, Run::Max(_)) {
            if let [Some(start), Some(end)] = replay.reached
                && world.time.years() >= 80_000_000
            {
                let years = world.time.years();
                println!(
                    "{mode}: {years} years reached; 20–80 Myr window {:.3} s, {:.4} Myr/s",
                    (end - start).as_secs_f64(),
                    60.0 / (end - start).as_secs_f64()
                );
            } else {
                println!("{mode}: timed out at year {}", world.time.years());
                exit.write(AppExit::error());
                return;
            }
        } else if matches!(replay.run, Run::Flight(_)) {
            println!(
                "{mode}: 440 km, 10 km altitude, start latitude {:.6}°, longitude {:.6}°, direction {:?}, coverage {}/{}, nadir patch changes {}",
                replay.latitude_deg,
                replay
                    .start_direction
                    .y
                    .atan2(replay.start_direction.x)
                    .to_degrees(),
                replay.start_direction.to_array(),
                replay.covered,
                replay.measured_frames,
                replay.nadir_changes
            );
        }
        println!(
            "{mode} viewport {}x{}",
            input.window.physical_width(),
            input.window.physical_height()
        );
        println!("{mode} final {}", input.terrain.diagnostic());
        report(mode, "frame delta", "ms", &mut replay.frames_ms);
        report(
            mode,
            "opaque render pass CPU",
            "ms",
            &mut replay.opaque_cpu.ms,
        );
        report(
            mode,
            "opaque render pass GPU",
            "ms",
            &mut replay.opaque_gpu.ms,
        );
        report(mode, "displayed snapshot lag", "Myr", &mut replay.lag_myr);
        report(
            mode,
            "displayed snapshot age since simulation publication",
            "ms",
            &mut replay.lag_ms,
        );
        exit.write(AppExit::Success);
    }
}

pub(super) const OPAQUE_CPU: DiagnosticPath =
    DiagnosticPath::const_new("render/main_opaque_pass_3d/elapsed_cpu");
/// GPU pass time. Frequently unavailable on Metal; callers must tolerate no samples.
pub(super) const OPAQUE_GPU: DiagnosticPath =
    DiagnosticPath::const_new("render/main_opaque_pass_3d/elapsed_gpu");

/// One diagnostic series with de-duplication.
///
/// A Bevy diagnostic keeps reporting the same measurement until it is replaced, so the
/// timestamp is tracked and each value is recorded once.
#[derive(Default)]
pub(super) struct RenderSamples {
    last: Option<Instant>,
    pub(super) ms: Vec<f32>,
}

impl RenderSamples {
    /// Append a new measurement, ignoring a value already seen.
    pub(super) fn record(&mut self, diagnostics: &DiagnosticsStore, path: &DiagnosticPath) {
        if let Some(value) = diagnostics
            .get(path)
            .and_then(|metric| metric.measurement())
            && self.last != Some(value.time)
        {
            self.last = Some(value.time);
            self.ms.push(value.value as f32);
        }
    }
}

/// Print p50/p95/p99 for one series, or nothing when no sample was collected.
///
/// An absent series (typically GPU time) is intentionally silent: printing zeros would
/// misreport a missing measurement as an instantaneous pass.
pub(super) fn report(label: &str, metric: &str, unit: &str, values: &mut [f32]) {
    if values.is_empty() {
        return;
    }
    values.sort_by(f32::total_cmp);
    let count = values.len();
    println!(
        "{label}: {count} {metric} samples, p50 {:.2} {unit}, p95 {:.2} {unit}, p99 {:.2} {unit}",
        values[count / 2],
        values[count * 95 / 100],
        values[count * 99 / 100],
    );
}
