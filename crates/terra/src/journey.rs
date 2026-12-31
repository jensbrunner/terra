//! From watching the planet to standing on it: carving the moment one stopped at, arriving, the
//! land growing older under one's feet, and leaving it.

use std::{
    sync::mpsc,
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};

use terra_render::{Renderer, Uploaded};
use terra_render::{gpu::Gpu, painter};
use terra_world::{
    land::Land,
    store::{self, LandId},
    worker::{Worker, cores},
};

/// Threads that are still writing down a land that was left.
type Leaving = Vec<JoinHandle<()>>;

/// Rivers being carved, so the world on screen can be landed on.
pub struct Carving {
    id: LandId,
    worker: Worker<(), (Uploaded, Land, bool)>,
}

impl Carving {
    fn start(gpu: &Gpu, renderer: &Renderer, seed: i32, age: f64, leaving: Leaving) -> Self {
        let id = LandId {
            seed,
            age_myr: age as u32,
            size: painter::SIZE,
        };
        let readback = renderer.painter.read_back(gpu);
        let gpu = gpu.clone();
        let shape = renderer.shape().clone();
        // Whoever comes back finds other weather.
        let salt = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_secs() as u32 % 100_000);
        // Somebody waits for this, but the picture must stay smooth.
        let worker = Worker::start(Some(cores() - cores() / 6), move |_, answer| {
            // It may be the land just left that is asked for again.
            for thread in leaving {
                let _ = thread.join();
            }
            let known = store::known(id);
            let new = known.is_none();
            let (land, maps) = known.unwrap_or_else(|| store::carve(id, &readback.read(&gpu)));
            // Nobody listens once the window has closed.
            let mut world = Uploaded::new(&gpu, maps);
            world.breathe(&gpu, &shape, salt);
            let _ = answer.send((world, land, new));
        });
        Self { id, worker }
    }
}

/// Years that pass over the land before its maps are drawn up again.
const DUE: f64 = 400.0;

/// The land one stands on, growing older on a thread of its own.
pub struct Ages {
    worker: Worker<Vec<[f64; 2]>, Uploaded>,
    busy: bool,
    /// Degrees of cold and years, not yet lived through.
    owed: Vec<[f64; 2]>,
}

impl Ages {
    /// A `new` land is written down at once; with `keep`, one that has changed also when it is left.
    fn start(gpu: &Gpu, mut land: Land, id: LandId, new: bool, keep: bool) -> Self {
        let gpu = gpu.clone();
        let worker = Worker::start(Some(cores() / 2), move |asked, answer| {
            if new && let Err(error) = store::remember(id, &mut land) {
                eprintln!("the land was not saved: {error}");
            }
            let mut changed = false;
            // Ends when the land is left and nobody asks any more.
            for spans in asked {
                let spans: Vec<[f64; 2]> = spans;
                for [chill, years] in spans {
                    land.live(chill as f32, years as f32);
                }
                changed = true;
                if answer.send(Uploaded::new(&gpu, land.maps())).is_err() {
                    break;
                }
            }
            if changed
                && keep
                && let Err(error) = store::keep(id, &mut land)
            {
                eprintln!("the changed land was not saved: {error}");
            }
        });
        Self {
            worker,
            busy: false,
            owed: Vec::new(),
        }
    }

    /// Note that time has passed, and return the land as it has become, if that is known.
    fn pass(&mut self, chill: f64, years: f64) -> Option<Uploaded> {
        owe(&mut self.owed, chill, years);
        let world = self.worker.ready.try_recv().ok();
        if world.is_some() {
            self.busy = false;
        }
        if !self.busy && self.owed.iter().map(|s| s[1]).sum::<f64>() > DUE {
            self.busy = self.worker.ask(std::mem::take(&mut self.owed));
        }
        world
    }
}

/// Add a while to what the land has yet to live through, joining it to the last while if that was
/// short: its cold is the mean of both.
fn owe(owed: &mut Vec<[f64; 2]>, chill: f64, years: f64) {
    match owed.last_mut() {
        Some(span) if span[1] < 2000.0 => {
            span[0] = (span[0] * span[1] + chill * years) / (span[1] + years).max(1e-9);
            span[1] += years;
        }
        _ => owed.push([chill, years]),
    }
}

/// Where the watcher is between the planet seen whole and the ground.
#[derive(Default)]
pub enum Journey {
    /// The globe, moving or still.
    #[default]
    Watching,
    /// The globe, while the moment it shows is carved.
    Carving(Carving),
    /// The globe, while tiles of the carved world come in.
    Arriving(Ages),
    /// On the carved world, for so many seconds.
    Landed { ages: Ages, since: f64 },
    /// The globe, because this moment could not be carved.
    Lost,
}

/// A carved world that has come to hand.
pub struct Found {
    pub world: Uploaded,
    /// Years of ice ages its land has been through.
    pub years: f64,
}

/// The journey, and the lands left behind that are still being written down.
#[derive(Default)]
pub struct Travel {
    pub at: Journey,
    leaving: Leaving,
}

impl Travel {
    /// Whether the carved world is what is shown.
    pub fn landed(&self) -> bool {
        matches!(self.at, Journey::Landed { .. })
    }

    /// Whether a world is on its way.
    pub fn expecting(&self) -> bool {
        matches!(self.at, Journey::Carving(_) | Journey::Arriving(_))
    }

    /// Back to watching: whatever was being made or stood on is left.
    pub fn watch(&mut self) {
        if let Journey::Arriving(ages) | Journey::Landed { ages, .. } = std::mem::take(&mut self.at)
        {
            self.leaving.push(ages.worker.leave());
        }
    }

    /// Carve the moment on screen, if one is watching.
    pub fn carve(&mut self, gpu: &Gpu, renderer: &Renderer, seed: i32, age: f64) {
        if matches!(self.at, Journey::Watching) {
            let leaving = std::mem::take(&mut self.leaving);
            self.at = Journey::Carving(Carving::start(gpu, renderer, seed, age, leaving));
        }
    }

    /// The world that was being carved, once it is there: then the tiles of it are due. With `keep`,
    /// what changes on it is written down. An error leaves one lost.
    pub fn found(&mut self, gpu: &Gpu, keep: bool) -> Option<Result<Found, String>> {
        let Journey::Carving(carving) = &self.at else {
            return None;
        };
        let made = match carving.worker.ready.try_recv() {
            Ok((world, land, new)) => {
                let found = Found {
                    world,
                    years: land.years,
                };
                let ages = Ages::start(gpu, land, carving.id, new, keep);
                self.at = Journey::Arriving(ages);
                return Some(Ok(found));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(String::from("This moment cannot be visited."))
            }
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.at = Journey::Lost;
        Some(made)
    }

    /// Its tiles are all there.
    pub fn arrive(&mut self) {
        self.at = match std::mem::take(&mut self.at) {
            Journey::Arriving(ages) => Journey::Landed { ages, since: 0.0 },
            other => other,
        };
    }

    /// Let `dt` seconds pass, in which the land under way grows `years` older.
    pub fn pass(&mut self, dt: f64, chill: f64, years: f64) -> Option<Uploaded> {
        match &mut self.at {
            Journey::Arriving(ages) => ages.pass(chill, years),
            Journey::Landed { ages, since } => {
                *since += dt;
                ages.pass(chill, years)
            }
            _ => None,
        }
    }

    /// Leave everything and wait until it is written down.
    pub fn end(&mut self) {
        self.watch();
        for thread in self.leaving.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_whiles_are_joined_and_keep_their_mean_cold() {
        let mut owed = Vec::new();
        for chill in [2.0, 4.0] {
            owe(&mut owed, chill, 1500.0);
        }
        assert_eq!(owed, [[3.0, 3000.0]]);
        owe(&mut owed, 9.0, 10.0);
        assert_eq!(owed.len(), 2);
    }

    #[test]
    fn one_cannot_arrive_from_nowhere() {
        let mut travel = Travel::default();
        travel.arrive();
        assert!(!travel.landed() && !travel.expecting());
        assert!(travel.pass(1.0, 0.0, 1000.0).is_none());
    }
}
