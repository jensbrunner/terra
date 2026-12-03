use std::{path::PathBuf, time::Instant};

use bevy::{diagnostic::DiagnosticsStore, prelude::*};
use glam::DVec3;
use terra_core::PLANET_RADIUS_M;

use crate::{
    Atlas, CameraRig, Mode, mountain_flight_start,
    photo::Photo,
    terrain_render::TerrainView,
    worker::{Command, Speed, Worker},
};

#[derive(Resource)]
pub struct Replay {
    run: Run,
    started: Option<Instant>,
    frames_ms: Vec<f32>,
    gpu_ms: Vec<f32>,
    gpu_last_time: Option<Instant>,
    start_direction: DVec3,
    east: DVec3,
    latitude_deg: f64,
    last_stop: usize,
    reached: [Option<Instant>; 2],
    covered: usize,
    measured_frames: usize,
}

enum Run {
    Flight(PathBuf),
    Max(Mode),
}

impl Replay {
    pub fn parse() -> Option<Self> {
        let mut args = std::env::args().skip(1);
        let run = loop {
            match args.next()?.as_str() {
                "--flight-replay" => {
                    let folder = PathBuf::from(args.next()?);
                    std::fs::create_dir_all(&folder).expect("create replay directory");
                    break Run::Flight(folder);
                }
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
            gpu_ms: Vec::new(),
            gpu_last_time: None,
            start_direction: DVec3::ZERO,
            east: DVec3::ZERO,
            latitude_deg: 0.0,
            last_stop: usize::MAX,
            reached: [None, None],
            covered: 0,
            measured_frames: 0,
        })
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct ReplayInputs<'w> {
    atlas: Res<'w, Atlas>,
    terrain: Res<'w, TerrainView>,
    worker: Res<'w, Worker>,
    clock: Res<'w, Time<Real>>,
    diagnostics: Res<'w, DiagnosticsStore>,
}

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
        };
        rig.mode = mode;
        if mode == Mode::Flight {
            let position = mountain_flight_start(world);
            replay.start_direction = position;
            replay.east = crate::camera::tangent(position).0;
            replay.latitude_deg = position.z.asin().to_degrees();
            rig.direction = position;
        }
        if matches!(replay.run, Run::Max(_)) {
            input
                .worker
                .send(Command::Pace(Speed::Max))
                .expect("start window benchmark");
        }
        replay.started = Some(Instant::now());
    }
    let elapsed = replay.started.unwrap().elapsed().as_secs_f64();
    let mut finished = false;
    let mode = match &replay.run {
        Run::Flight(folder) => {
            let folder = folder.clone();
            let out_seconds = 8.0;
            let t = ((elapsed - 3.0) / out_seconds).clamp(0.0, 2.0);
            let distance_m = (1.0 - (1.0 - t).abs()) * 220_000.0;
            let angle = distance_m / PLANET_RADIUS_M;
            rig.direction = replay.start_direction * angle.cos() + replay.east * angle.sin();
            rig.heading = 0.19;
            let checkpoint = (t * 2.0).floor() as usize;
            if checkpoint != replay.last_stop && (elapsed > 2.7 && elapsed < 20.0) {
                photos.write(Photo(folder.join(format!("flight-{checkpoint}.png"))));
                replay.last_stop = checkpoint;
            }
            if (3.0..19.0).contains(&elapsed) {
                replay.frames_ms.push(input.clock.delta_secs() * 1000.0);
                replay.measured_frames += 1;
                if input.terrain.ground_at(rig.direction, 0).is_some() {
                    replay.covered += 1;
                }
            }
            if elapsed >= 21.0 {
                finished = true;
            }
            "Flight replay"
        }
        Run::Max(_) => {
            let year = world.time.years();
            if year >= 20_000_000 {
                if replay.reached[0].is_none() {
                    replay.reached[0] = Some(Instant::now());
                }
                record(&mut replay, &input.diagnostics);
                replay.frames_ms.push(input.clock.delta_secs() * 1000.0);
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
        } else {
            println!(
                "{mode}: 440 km, 10 km altitude, start {:.3}°, coverage {}/{}",
                replay.latitude_deg, replay.covered, replay.measured_frames
            );
        }
        report(mode, "frame delta", &mut replay.frames_ms);
        report(mode, "recorded GPU frame", &mut replay.gpu_ms);
        exit.write(AppExit::Success);
    }
}

fn record(replay: &mut Replay, diagnostics: &DiagnosticsStore) {
    for metric in diagnostics.iter() {
        if metric.path().as_str().ends_with("frame/gpu_elapsed")
            && let Some(value) = metric.measurement()
            && replay.gpu_last_time != Some(value.time)
        {
            replay.gpu_last_time = Some(value.time);
            replay.gpu_ms.push(value.value as f32);
        }
    }
}

fn report(label: &str, metric: &str, values: &mut [f32]) {
    if values.is_empty() {
        return;
    }
    values.sort_by(f32::total_cmp);
    let count = values.len();
    println!(
        "{label}: {count} {metric} samples, p50 {:.2} ms, p95 {:.2} ms",
        values[count / 2],
        values[count * 95 / 100]
    );
}
