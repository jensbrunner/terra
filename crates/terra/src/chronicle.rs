//! The life of one planet, simulated ahead of whoever watches it and kept on disk.
//!
//! The simulation cannot run backwards, so it is filmed: one packed moment every few million
//! years. Everything on screen is made from two neighbouring moments, in either direction.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use terra_core::{
    planet::{Planet, STEP},
    record::{Moment, Packed},
};

/// Where every film ends, million years. A little beyond today.
pub const END: f32 = 5000.0;
/// Million years between recorded moments.
pub const EVERY: f32 = 4.0;
/// Simulated cells along a cube face edge: about 90 km each.
const GRID: usize = 112;
/// Bump whenever the simulation or the record changes.
const VERSION: u32 = 2;
/// Films kept on disk.
const KEPT: usize = 4;

#[derive(Default)]
struct Shared {
    moments: RwLock<Vec<Packed>>,
    stop: AtomicBool,
    /// What was on disk has been read.
    read: AtomicBool,
}

pub struct Chronicle {
    pub seed: i32,
    shared: Arc<Shared>,
}

/// One point of the timeline's curves.
#[derive(Clone, Copy, Debug)]
pub struct Glance {
    pub now: f32,
    pub land: f32,
    pub white: f32,
    pub mean_c: f32,
}

fn film(seed: i32) -> PathBuf {
    PathBuf::from(format!("build/worlds/{seed}.v{VERSION}.life"))
}

impl Chronicle {
    /// Open the film of a planet, or start making it on a thread of its own.
    pub fn open(seed: i32) -> Self {
        let shared = Arc::new(Shared::default());
        let work = Arc::clone(&shared);
        std::thread::spawn(move || {
            if let Err(error) = record(seed, &work) {
                eprintln!("the film of planet {seed} was not saved: {error}");
            }
        });
        Self { seed, shared }
    }

    /// Whether a film on disk already reaches `age`. Waits for a film to be read, not to be made.
    pub fn has(&self, age: f32) -> bool {
        let on_disk = fs::metadata(film(self.seed)).is_ok();
        while on_disk && !self.shared.read.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.recorded() >= age
    }

    pub fn len(&self) -> usize {
        self.shared.moments.read().map_or(0, |m| m.len())
    }

    /// Age up to which there is something to see.
    pub fn recorded(&self) -> f32 {
        self.shared
            .moments
            .read()
            .map_or(0.0, |m| m.last().map_or(0.0, |last| last.now))
    }

    pub fn moment(&self, index: usize) -> Option<Moment> {
        let packed = self.shared.moments.read().ok()?.get(index).cloned()?;
        packed.unpack().ok()
    }

    pub fn glances(&self, from: usize) -> Vec<Glance> {
        self.shared.moments.read().map_or_else(
            |_| Vec::new(),
            |m| {
                m.iter()
                    .skip(from)
                    .map(|p| Glance {
                        now: p.now,
                        land: p.land,
                        white: p.white,
                        mean_c: p.mean_c,
                    })
                    .collect()
            },
        )
    }

    /// Block until the film reaches `age`, for headless pictures.
    pub fn wait(&self, age: f32) {
        while self.recorded() < age.min(END) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

impl Drop for Chronicle {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn read(path: &Path, shared: &Shared) -> io::Result<()> {
    let mut file = io::BufReader::new(fs::File::open(path)?);
    while let Some(moment) = Packed::read(&mut file)? {
        if let Ok(mut moments) = shared.moments.write() {
            moments.push(moment);
        }
    }
    Ok(())
}

fn record(seed: i32, shared: &Shared) -> io::Result<()> {
    let path = film(seed);
    fs::create_dir_all("build/worlds")?;
    // A film that was cut short breaks off somewhere, perhaps inside a moment. What is whole is
    // shown at once, and the simulation, which always lives the same life, catches up behind it.
    let _ = read(&path, shared);
    shared.read.store(true, Ordering::Release);
    let known = shared.moments.read().map_or(0, |m| m.len());
    let count = (END / EVERY) as usize + 1;
    if known >= count {
        return Ok(());
    }
    // Half the processor, so the picture stays smooth.
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads((cores / 2).max(1))
        .build()
        .map_err(io::Error::other)?;
    let partial = path.with_extension(format!("{}.partial", std::process::id()));
    let mut file = io::BufWriter::new(fs::File::create(&partial)?);
    pool.install(|| -> io::Result<()> {
        let mut planet = Planet::new(seed, GRID);
        for index in 0..count {
            if index > 0 {
                for _ in 0..(EVERY / STEP) as usize {
                    planet.step();
                }
            }
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            let packed = if index < known {
                shared.moments.read().ok().map(|m| m[index].clone())
            } else {
                None
            };
            let packed = packed.unwrap_or_else(|| Packed::new(&planet.moment()));
            packed.write(&mut file)?;
            if index >= known
                && let Ok(mut moments) = shared.moments.write()
            {
                moments.push(packed);
            }
        }
        Ok(())
    })?;
    file.into_inner()?.sync_all()?;
    // Never replace a longer film by a shorter one.
    let longer = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    if longer(&partial) > longer(&path) {
        fs::rename(&partial, &path)?;
    } else {
        fs::remove_file(&partial)?;
    }
    prune()
}

fn prune() -> io::Result<()> {
    let current = format!(".v{VERSION}.life");
    let mut kept = Vec::new();
    for entry in fs::read_dir("build/worlds")? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&current) {
            kept.push((entry.metadata()?.modified()?, entry.path()));
        } else if name.ends_with(".life") {
            fs::remove_file(entry.path())?;
        }
    }
    kept.sort();
    for (_, path) in kept.iter().rev().skip(KEPT) {
        fs::remove_file(path)?;
    }
    Ok(())
}
