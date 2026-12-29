//! A planet living on another thread, a little ahead of whoever watches it.
//!
//! It only ever moves forward. What is on screen lies between two neighbouring moments, and moments
//! that have been passed are forgotten. When the program closes, the planet is written down and
//! goes on from there next time.

use std::{
    collections::VecDeque,
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use glam::{DVec2, DVec3};
use terra_core::{
    cube,
    planet::{Planet, STEP, YOUTH},
    record::Moment,
};

/// Million years between two moments.
pub const EVERY: f64 = 4.0;
/// Moments simulated ahead of the watcher: two seconds at the fastest pace.
const AHEAD: i64 = 10;
/// Simulated cells along a cube face edge: about 90 km each.
const GRID: usize = 112;
/// Bump whenever the simulation or what is written down changes.
const VERSION: u32 = 12;
/// Planets kept on disk.
const KEPT: usize = 8;
const FOLDER: &str = "build/worlds";

#[derive(Default)]
struct Reel {
    /// Number of the first moment still held; moment `k` lies `k * EVERY` million years in.
    first: i64,
    moments: VecDeque<Arc<Moment>>,
    /// Where the watcher is, million years.
    watched: f64,
    /// How much of its youth the planet has lived.
    grown: f32,
    stop: bool,
}

impl Reel {
    fn next(&self) -> i64 {
        self.first + self.moments.len() as i64
    }
}

#[derive(Default)]
struct Shared {
    reel: Mutex<Reel>,
    /// Rung whenever anything in the reel changes.
    bell: Condvar,
}

impl Shared {
    fn reel(&self) -> MutexGuard<'_, Reel> {
        self.reel.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Life {
    pub seed: i32,
    shared: Arc<Shared>,
    maker: Option<std::thread::JoinHandle<()>>,
}

fn file_of(seed: i32) -> PathBuf {
    PathBuf::from(format!("{FOLDER}/{seed}.v{VERSION}.planet"))
}

/// The planet watched last, if any.
pub fn last_watched() -> Option<i32> {
    let ending = format!(".v{VERSION}.planet");
    fs::read_dir(FOLDER)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let seed = name.strip_suffix(&ending)?.parse().ok()?;
            Some((entry.metadata().ok()?.modified().ok()?, seed))
        })
        .max()
        .map(|(_, seed)| seed)
}

impl Life {
    /// Bring a planet to life. With `keep` it goes on from where it was left, and is written down
    /// again; without, it always begins at time zero and leaves no trace.
    pub fn open(seed: i32, keep: bool) -> Self {
        let shared = Arc::new(Shared::default());
        let work = Arc::clone(&shared);
        let maker = std::thread::spawn(move || live(seed, keep, &work));
        Self {
            seed,
            shared,
            maker: Some(maker),
        }
    }

    /// Where the watcher left off, once there is something to see.
    pub fn begun(&self) -> Option<f64> {
        let reel = self.shared.reel();
        (!reel.moments.is_empty()).then_some(reel.watched)
    }

    /// Share of its youth lived, 0..1.
    pub fn grown(&self) -> f32 {
        self.shared.reel().grown
    }

    /// The latest time there is anything to see of, million years.
    pub fn latest(&self) -> f64 {
        (self.shared.reel().next() - 1) as f64 * EVERY
    }

    pub fn moment(&self, index: i64) -> Option<Arc<Moment>> {
        let reel = self.shared.reel();
        let k = usize::try_from(index - reel.first).ok()?;
        reel.moments.get(k).cloned()
    }

    /// Say where the watcher is: the planet lives on up to a little beyond it.
    pub fn watch(&self, now: f64) {
        let mut reel = self.shared.reel();
        if reel.moments.is_empty() || now == reel.watched {
            return;
        }
        reel.watched = now;
        while reel.moments.len() > 2 && ((reel.first + 1) as f64) * EVERY < now {
            reel.moments.pop_front();
            reel.first += 1;
        }
        self.shared.bell.notify_all();
    }

    /// Live on until `now`, for headless pictures.
    pub fn wait(&self, now: f64) {
        loop {
            let latest = self.latest();
            if self.begun().is_some() {
                self.watch(now.min(latest));
                if latest >= now + EVERY {
                    return;
                }
            }
            let reel = self.shared.reel();
            drop(
                self.shared
                    .bell
                    .wait_timeout(reel, Duration::from_millis(50)),
            );
        }
    }
}

/// The middle of the side with most land, not too close to a pole.
pub fn land_side(moment: &Moment) -> DVec3 {
    let n = moment.n;
    let place = |v: usize| (v as f64 + 0.5) / n as f64 * 2.0 - 1.0;
    let mut middle = DVec3::ZERO;
    for (i, cell) in moment.cells.iter().enumerate() {
        if cell.height_m() > 0.0 {
            let uv = DVec2::new(place(i % n), place(i / n % n));
            middle += cube::direction(i / (n * n), uv);
        }
    }
    let flat = DVec2::new(middle.x, middle.y).normalize_or(DVec2::X);
    let north = middle.normalize_or(DVec3::X).z.clamp(-0.45, 0.45);
    flat.extend(north).normalize()
}

impl Drop for Life {
    fn drop(&mut self) {
        self.shared.reel().stop = true;
        self.shared.bell.notify_all();
        // A step takes some 20 ms, writing the planet down half a second.
        if let Some(maker) = self.maker.take() {
            let _ = maker.join();
        }
    }
}

fn pool(threads: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .expect("start simulation threads")
}

fn live(seed: i32, keep: bool, shared: &Shared) {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let known = if keep {
        recall(seed, shared).ok()
    } else {
        None
    };
    let mut planet = known.unwrap_or_else(|| {
        // Somebody is waiting: take nearly all of the processor.
        pool(cores - 1).install(|| {
            let mut planet = Planet::young(seed, GRID);
            while planet.now < 0.0 {
                planet.step();
                let mut reel = shared.reel();
                reel.grown = 1.0 + planet.now / YOUTH;
                if reel.stop {
                    return planet;
                }
            }
            shared.reel().moments.push_back(Arc::new(planet.moment()));
            shared.bell.notify_all();
            planet
        })
    });
    if planet.now < 0.0 {
        return;
    }
    let save = |planet: &mut Planet| {
        if keep && let Err(error) = write_down(seed, planet, shared) {
            eprintln!("planet {seed} was not saved: {error}");
        }
    };
    // Half the processor, so the picture stays smooth.
    pool(cores / 2).install(|| {
        let mut saved = false;
        loop {
            let mut reel = shared.reel();
            while !reel.stop && reel.next() > (reel.watched / EVERY) as i64 + AHEAD {
                let (woken, waited) = shared
                    .bell
                    .wait_timeout(reel, Duration::from_secs(4))
                    .unwrap_or_else(PoisonError::into_inner);
                reel = woken;
                // Time stands still: a good moment to write.
                if waited.timed_out() && !saved && !reel.stop {
                    drop(reel);
                    save(&mut planet);
                    saved = true;
                    reel = shared.reel();
                }
            }
            if reel.stop {
                break;
            }
            drop(reel);
            for _ in 0..(EVERY / f64::from(STEP)) as usize {
                planet.step();
            }
            saved = false;
            let moment = Arc::new(planet.moment());
            shared.reel().moments.push_back(moment);
            shared.bell.notify_all();
        }
        save(&mut planet);
    });
}

/// The file holds what the watcher has yet to see, and then the planet at the end of that.
fn write_down(seed: i32, planet: &mut Planet, shared: &Shared) -> io::Result<()> {
    let (first, watched, moments) = {
        let reel = shared.reel();
        (reel.first, reel.watched, reel.moments.clone())
    };
    fs::create_dir_all(FOLDER)?;
    let path = file_of(seed);
    let partial = path.with_extension(format!("{}.partial", std::process::id()));
    let file = io::BufWriter::new(fs::File::create(&partial)?);
    let mut out = DeflateEncoder::new(file, Compression::fast());
    out.write_all(&first.to_le_bytes())?;
    out.write_all(&watched.to_le_bytes())?;
    out.write_all(&(moments.len() as u32).to_le_bytes())?;
    for moment in moments {
        moment.write(&mut out)?;
    }
    planet.save(&mut out)?;
    out.finish()?.into_inner()?.sync_all()?;
    fs::rename(partial, path)?;
    prune()
}

fn recall(seed: i32, shared: &Shared) -> io::Result<Planet> {
    let mut file = DeflateDecoder::new(io::BufReader::new(fs::File::open(file_of(seed))?));
    let mut word = [0; 8];
    file.read_exact(&mut word)?;
    let first = i64::from_le_bytes(word);
    file.read_exact(&mut word)?;
    let watched = f64::from_le_bytes(word);
    let mut count = [0; 4];
    file.read_exact(&mut count)?;
    let count = u32::from_le_bytes(count).min(64);
    let moments = (0..count)
        .map(|_| Moment::read(&mut file).map(Arc::new))
        .collect::<io::Result<VecDeque<_>>>()?;
    let planet = Planet::recall(&mut file)?;
    let mut reel = shared.reel();
    (reel.first, reel.watched, reel.moments) = (first, watched, moments);
    let whole = !reel.moments.is_empty()
        && (reel.next() - 1) as f64 * EVERY == f64::from(planet.now)
        && watched >= first as f64 * EVERY
        && watched <= f64::from(planet.now);
    if !whole {
        reel.moments.clear();
        (reel.first, reel.watched) = (0, 0.0);
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"));
    }
    drop(reel);
    shared.bell.notify_all();
    Ok(planet)
}

/// Drop the planets watched longest ago, and the films that earlier versions kept.
fn prune() -> io::Result<()> {
    let current = format!(".v{VERSION}.planet");
    let mut kept = Vec::new();
    for entry in fs::read_dir(FOLDER)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&current) {
            kept.push((entry.metadata()?.modified()?, entry.path()));
        } else if name.ends_with(".planet") || name.ends_with(".life") || name.ends_with(".lock") {
            fs::remove_file(entry.path())?;
        }
    }
    kept.sort();
    for (_, path) in kept.iter().rev().skip(KEPT) {
        fs::remove_file(path)?;
    }
    Ok(())
}
