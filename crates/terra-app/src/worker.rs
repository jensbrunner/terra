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
    pub fn label(self) -> &'static str {
        match self {
            Self::Paused => "Paused",
            Self::Realtime => "Real time",
            Self::Years => "1 year/s",
            Self::Millennium => "1,000 years/s",
            Self::Max => "Max",
        }
    }

    fn millis_per_second(self) -> u64 {
        match self {
            Self::Paused | Self::Max => 0,
            Self::Realtime => 1000,
            Self::Years => MILLIS_PER_YEAR,
            Self::Millennium => 1000 * MILLIS_PER_YEAR,
        }
    }

    fn fidelity(self) -> Fidelity {
        match self {
            Self::Max | Self::Millennium => Fidelity::Representative,
            _ => Fidelity::Weather,
        }
    }
}

pub enum Command {
    Pace(Speed),
    Generate(WorldSettings),
    Save(PathBuf),
    Load(PathBuf),
    Marker(uuid::Uuid, u64, bool),
}

#[derive(Clone, Default)]
pub struct Latest {
    pub snapshot: Option<Arc<WorldSnapshot>>,
    pub speed: Speed,
    pub achieved_years_s: f64,
    pub status: Option<String>,
}

#[derive(Resource)]
pub struct Worker {
    tx: SyncSender<Command>,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Worker {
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

    pub fn send(&self, command: Command) -> Result<(), &'static str> {
        self.tx.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => "Simulation command queue is full. Retry shortly.",
            TrySendError::Disconnected(_) => "Simulation thread has exited.",
        })
    }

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
    let mut pending_ms = 0_u128;
    let mut fraction_ms = 0_u128;
    let mut republish = true;
    let mut status = None;

    while !stop.load(Ordering::Acquire) {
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
                Command::Pace(pace) => {
                    speed = pace;
                }
                Command::Generate(settings) => match Simulation::new(settings) {
                    Ok(world) => {
                        simulation = world;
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
            Speed::Max => next.unwrap_or(current),
            _ => {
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
            if speed != Speed::Max {
                pending_ms = pending_ms
                    .saturating_sub(simulation.time().elapsed_millis() - current.elapsed_millis());
            }
        }
        let since_publish = published.elapsed();
        let changed = simulation.time() != published_time;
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
            *latest.lock().unwrap() = Latest {
                snapshot: Some(snapshot),
                speed,
                achieved_years_s,
                status: status.clone(),
            };
            published = Instant::now();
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
    fn regenerating_during_max_replaces_epoch_and_pauses() {
        let settings = WorldSettings {
            frequency: 2,
            ..Default::default()
        };
        let worker = Worker::start(settings, 0);
        let initial = wait_for(&worker, |state| state.snapshot.is_some());
        let id = initial.snapshot.unwrap().world_id;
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
        let world = next.snapshot.unwrap();
        assert_eq!(world.settings.seed, 60821);
        assert_eq!(world.time, PlanetTime::default());
    }
}
