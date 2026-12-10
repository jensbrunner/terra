//! The desktop simulation worker: one thread owns the mutable `Simulation`.
//!
//! ```text
//! UI ──Command──▶ "Terra simulation" thread ──Latest──▶ main world
//! ```
//!
//! Commands travel through a bounded `sync_channel(16)`; state comes back as a
//! cloned [`Latest`] behind a mutex. The Bevy main world never touches
//! `Simulation`, so no ECS system can advance or mutate physical state directly.
//!
//! # Command semantics
//!
//! * [`Worker::send`] uses `try_send`. A full queue returns a user-facing status
//!   string instead of blocking the UI, and a rejected command is not retried.
//! * At most one command is applied per loop iteration, before that iteration's
//!   pacing advance. Every accepted command forces a republication, so its effect
//!   is visible even when the simulated clock did not move.
//! * `Generate` and `Load` replace the model, increment `generation`, pause the
//!   clock, clear accumulated pacing and force a publication. `Load` keeps the
//!   checkpoint's `world_id`, so `generation` — not `world_id` — distinguishes a
//!   reload for downstream caches.
//! * `Marker` is rejected with a status message when the id names another world.
//!
//! # Pacing and fidelity
//!
//! [`Speed`] maps to simulated milliseconds per wall second *and* to a climate
//! `Fidelity`; they are one setting, not two. `Max` ignores wall time and takes
//! exactly one geological step per iteration. Weather fidelity caps a single
//! advance at one simulated month so rain and pressure stay within one season;
//! Representative has no such cap and may cross several steps.
//!
//! # Publication cadence
//!
//! A publication clones the snapshot, computes `Revisions::of` and stores both.
//! It happens immediately after a command, otherwise only when the simulated time
//! changed *and* at least 150 ms passed since the previous publication. That
//! decoupling is the first half of the "display may lag" contract: the terrain
//! worker decides separately when the drawn cut follows. `achieved_years_s` is
//! measured across publications and is zero while paused.
//!
//! See `docs/05-rendering-app.md` §2 and `docs/02-architecture.md`.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bevy::prelude::Resource;
use terra_core::{
    simulation::{Fidelity, Simulation, WorldSettings, WorldSnapshot},
    time::{MILLIS_PER_YEAR, PlanetTime},
};

/// Wall-clock pacing and the climate fidelity it implies.
///
/// `Realtime` and `Years` use Weather fidelity; `Millennium` and `Max` use
/// Representative. `Paused` and `Max` have no wall-clock rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Speed {
    #[default]
    Paused,
    Realtime,
    Years,
    Millennium,
    Max,
}

impl Speed {
    /// UI label; keep it in sync with the speed selector in `ui.rs`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Paused => "Paused",
            Self::Realtime => "Real time",
            Self::Years => "1 year/s",
            Self::Millennium => "1,000 years/s",
            Self::Max => "Max",
        }
    }

    /// Simulated milliseconds advanced per wall-clock second.
    fn millis_per_second(self) -> u64 {
        match self {
            Self::Paused | Self::Max => 0,
            Self::Realtime => 1000,
            Self::Years => MILLIS_PER_YEAR,
            Self::Millennium => 1000 * MILLIS_PER_YEAR,
        }
    }

    /// Climate fidelity used while the worker is at this speed.
    fn fidelity(self) -> Fidelity {
        match self {
            Self::Max | Self::Millennium => Fidelity::Representative,
            _ => Fidelity::Weather,
        }
    }
}

/// Requests the main world (UI, lab, replay) may send to the simulation thread.
pub enum Command {
    Pace(Speed),
    AdvanceSeason,
    Generate(WorldSettings),
    Save(PathBuf),
    Load(PathBuf),
    Marker(uuid::Uuid, u64, bool),
}

use terra_landscape::Revisions;

/// One published simulation state plus its measurement metadata.
///
/// Cloned by the main world; the snapshot is `Arc`-shared so cloning is cheap.
/// `published_at` is the instant the worker stored it, `achieved_years_s` the rate
/// measured between publications, and `generation` the presentation counter
/// bumped by `Generate`/`Load`.
#[derive(Clone, Default)]
pub struct Latest {
    pub snapshot: Option<Arc<WorldSnapshot>>,
    pub published_at: Option<Instant>,
    pub revisions: Option<Revisions>,
    pub generation: u64,
    pub speed: Speed,
    pub achieved_years_s: f64,
    pub status: Option<String>,
}

/// Handle to the simulation thread and the shared latest publication.
///
/// Dropping the resource stops the thread and joins it, so the process cannot exit
/// with a half-advanced world still being published.
#[derive(Resource)]
pub struct Worker {
    tx: SyncSender<Command>,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Worker {
    /// Spawn the thread, fast-forward to `start_year` and return the handle.
    ///
    /// The fast-forward runs at Representative fidelity before the interactive
    /// loop starts; no publication exists until it finishes, so the first snapshot
    /// already carries the requested age.
    pub fn start(settings: WorldSettings, start_year: u64) -> Self {
        let (tx, rx) = sync_channel(16);
        let latest = Arc::new(Mutex::new(Latest::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&latest);
        let cancel = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("Terra simulation".into())
            .spawn(move || simulation_thread(settings, start_year, &rx, &shared, &cancel))
            .expect("start simulation worker");
        Self {
            tx,
            latest,
            stop,
            join: Some(join),
        }
    }

    /// Non-blocking enqueue. The error string is meant to be shown in the UI
    /// status line; callers should not retry automatically.
    pub fn send(&self, command: Command) -> Result<(), &'static str> {
        self.tx.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => "Simulation command queue is full. Retry shortly.",
            TrySendError::Disconnected(_) => "Simulation thread has exited.",
        })
    }

    /// Snapshot of the last publication. A poisoned mutex is recovered rather
    /// than panicking, because a failed publish must not take down the renderer.
    pub fn latest(&self) -> Latest {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Fast-forward to the requested age, then serve commands and pace the clock.
fn simulation_thread(
    settings: WorldSettings,
    start_year: u64,
    commands: &Receiver<Command>,
    latest: &Mutex<Latest>,
    stop: &AtomicBool,
) {
    let mut simulation = match Simulation::new(settings) {
        Ok(world) => world,
        Err(error) => {
            latest.lock().unwrap().status = Some(error.to_string());
            return;
        }
    };
    let target = PlanetTime::at_year(start_year);
    while simulation.time() < target {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let next = simulation
            .next_step()
            .map_or(target, |step| step.min(target));
        if let Err(error) = simulation.advance_to(next, Fidelity::Representative) {
            latest.lock().unwrap().status = Some(error.to_string());
            return;
        }
    }
    let mut speed = Speed::Paused;
    let mut previous = Instant::now();
    let mut published = previous;
    let mut published_time = simulation.time();
    // Pacing is an accumulator in simulated milliseconds. `pending_ms` holds whole
    // milliseconds not yet spent on an advance; `fraction_ms` is the sub-millisecond
    // remainder carried between iterations so a slow frame does not lose time.
    let mut pending_ms = 0_u128;
    let mut fraction_ms = 0_u128;
    let mut republish = true;
    let mut generation = 0;
    let mut status = None;

    while !stop.load(Ordering::Acquire) {
        // Max polls with a zero timeout so it never sleeps between geological
        // steps; every other speed waits up to 8 ms for a command.
        let command = commands.recv_timeout(match speed {
            Speed::Max => Duration::ZERO,
            _ => Duration::from_millis(8),
        });
        let now = Instant::now();
        let scaled =
            (now - previous).as_nanos() * u128::from(speed.millis_per_second()) + fraction_ms;
        fraction_ms = scaled % 1_000_000_000;
        pending_ms = pending_ms.saturating_add(scaled / 1_000_000_000);
        previous = now;
        if let Ok(command) = command {
            match command {
                Command::AdvanceSeason => {
                    let target = simulation
                        .time()
                        .checked_add_millis(u128::from(MILLIS_PER_YEAR / 2));
                    if speed == Speed::Paused
                        && let Some(target) = target
                        && let Err(error) = simulation.advance_to(target, Fidelity::Representative)
                    {
                        status = Some(error.to_string());
                    }
                }
                Command::Pace(pace) => {
                    speed = pace;
                }
                Command::Generate(settings) => match Simulation::new(settings) {
                    Ok(world) => {
                        simulation = world;
                        generation += 1;
                        speed = Speed::Paused;
                        pending_ms = 0;
                        fraction_ms = 0;
                        published_time = simulation.time();
                        status = None;
                    }
                    Err(error) => status = Some(error.to_string()),
                },
                Command::Load(path) => match Simulation::load(&path) {
                    Ok(world) => {
                        simulation = world;
                        generation += 1;
                        speed = Speed::Paused;
                        pending_ms = 0;
                        fraction_ms = 0;
                        published_time = simulation.time();
                        status = Some(format!("Loaded {}", path.display()));
                    }
                    Err(error) => status = Some(format!("Load failed. {error}")),
                },
                Command::Marker(world, id, deployed) => {
                    if !simulation.set_marker_deployed(world, id, deployed) {
                        status = Some("Marker belongs to a different world.".into());
                    }
                }
                Command::Save(path) => {
                    status = Some(match simulation.save(&path) {
                        Ok(()) => format!("Saved {}", path.display()),
                        Err(error) => format!("Save failed. {error}"),
                    });
                }
            }
            republish = true;
        }
        let current = simulation.time();
        let next = simulation.next_step();
        let target = match speed {
            Speed::Paused => current,
            // Max advances exactly one geological step; with none queued it stays.
            Speed::Max => next.unwrap_or(current),
            _ => {
                // Never jump a step boundary and never exceed one month at Weather
                // fidelity, so a long frame stall cannot skip a season's weather.
                let cap = if speed.fidelity() == Fidelity::Weather {
                    u128::from(MILLIS_PER_YEAR / 12)
                } else {
                    u128::MAX
                };
                let target = current
                    .checked_add_millis(pending_ms.min(cap))
                    .unwrap_or(current);
                next.map_or(target, |step| step.min(target))
            }
        };
        if target > current {
            if let Err(error) = simulation.advance_to(target, speed.fidelity()) {
                status = Some(error.to_string());
                speed = Speed::Paused;
                republish = true;
            }
            // Charge only the simulated time actually spent; a step-clipped advance
            // leaves the remainder for the next iteration. Max is unclocked.
            if speed != Speed::Max {
                pending_ms = pending_ms
                    .saturating_sub(simulation.time().elapsed_millis() - current.elapsed_millis());
            }
        }
        let since_publish = published.elapsed();
        let changed = simulation.time() != published_time;
        // Publication is the only place `Revisions` is computed; the main world and
        // the terrain worker never hash the snapshot themselves.
        if republish || (changed && since_publish >= Duration::from_millis(150)) {
            let achieved_years_s = if speed == Speed::Paused || since_publish.is_zero() {
                0.0
            } else {
                simulation
                    .time()
                    .elapsed_millis()
                    .saturating_sub(published_time.elapsed_millis()) as f64
                    / MILLIS_PER_YEAR as f64
                    / since_publish.as_secs_f64()
            };
            let snapshot = Arc::new(simulation.snapshot());
            let revisions = Revisions::of(&snapshot);
            published = Instant::now();
            *latest.lock().unwrap() = Latest {
                snapshot: Some(snapshot),
                published_at: Some(published),
                revisions: Some(revisions),
                generation,
                speed,
                achieved_years_s,
                status: status.clone(),
            };
            published_time = simulation.time();
            republish = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(worker: &Worker, predicate: impl Fn(&Latest) -> bool) -> Latest {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let latest = worker.latest();
            if predicate(&latest) {
                return latest;
            }
            assert!(Instant::now() < until, "simulation state was not published");
            thread::sleep(Duration::from_millis(4));
        }
    }

    #[test]
    fn loading_same_world_starts_new_presentation_generation() {
        let settings = WorldSettings {
            frequency: 2,
            ..Default::default()
        };
        let worker = Worker::start(settings, 0);
        let initial = wait_for(&worker, |state| state.snapshot.is_some());
        let world = initial.snapshot.unwrap().world_id;
        let path =
            std::env::temp_dir().join(format!("terra-test-{}.checkpoint", uuid::Uuid::new_v4()));
        worker.send(Command::Save(path.clone())).unwrap();
        wait_for(&worker, |state| {
            state
                .status
                .as_deref()
                .is_some_and(|s| s.starts_with("Saved"))
        });
        worker.send(Command::AdvanceSeason).unwrap();
        wait_for(&worker, |state| {
            state
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.time > PlanetTime::default())
        });
        worker.send(Command::Load(path.clone())).unwrap();
        let loaded = wait_for(&worker, |state| state.generation > initial.generation);
        let snapshot = loaded.snapshot.unwrap();
        assert_eq!(snapshot.world_id, world);
        assert_eq!(snapshot.time, PlanetTime::default());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn regenerating_during_max_replaces_epoch_and_pauses() {
        let settings = WorldSettings {
            frequency: 2,
            ..Default::default()
        };
        let worker = Worker::start(settings, 0);
        let initial = wait_for(&worker, |state| state.snapshot.is_some());
        let id = initial.snapshot.unwrap().world_id;
        let generation = initial.generation;
        worker.send(Command::Pace(Speed::Max)).unwrap();
        wait_for(&worker, |state| {
            state.snapshot.as_ref().is_some_and(|w| w.time.years() > 0)
        });
        worker
            .send(Command::Generate(WorldSettings {
                seed: 60821,
                ..settings
            }))
            .unwrap();
        let next = wait_for(&worker, |state| {
            state.snapshot.as_ref().is_some_and(|w| w.world_id != id)
        });
        assert_eq!(next.speed, Speed::Paused);
        assert_eq!(next.generation, generation + 1);
        let world = next.snapshot.unwrap();
        assert_eq!(world.settings.seed, 60821);
        assert_eq!(world.time, PlanetTime::default());
    }
}
