//! The life of one planet, simulated ahead of whoever watches it and kept on disk.
//!
//! The simulation cannot run backwards, so it is filmed: one packed moment every few million
//! years. Everything on screen is made from two neighbouring moments, in either direction.

use std::{
    fs,
    io::{self, Seek, Write},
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
const VERSION: u32 = 4;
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
    maker: Option<std::thread::JoinHandle<()>>,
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
    /// Open the film of a planet, and make what is missing up to `until` on a thread of its own.
    pub fn open(seed: i32, until: f32) -> Self {
        let shared = Arc::new(Shared::default());
        let work = Arc::clone(&shared);
        let maker = std::thread::spawn(move || {
            if let Err(error) = record(seed, until, &work) {
                eprintln!("the film of planet {seed} was not saved: {error}");
            }
        });
        Self {
            seed,
            shared,
            maker: Some(maker),
        }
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
        // A step takes some 20 ms.
        if let Some(maker) = self.maker.take() {
            let _ = maker.join();
        }
    }
}

/// Show every whole moment of a film on disk. Returns how many bytes they take.
fn read(path: &Path, shared: &Shared) -> io::Result<u64> {
    let mut file = io::BufReader::new(fs::File::open(path)?);
    let mut whole = 0;
    // A film that was cut short may break off inside a moment.
    while let Ok(Some(moment)) = Packed::read(&mut file) {
        whole = file.stream_position()?;
        if let Ok(mut moments) = shared.moments.write() {
            moments.push(moment);
        }
    }
    Ok(whole)
}

fn record(seed: i32, until: f32, shared: &Shared) -> io::Result<()> {
    let path = film(seed);
    fs::create_dir_all("build/worlds")?;
    let whole = read(&path, shared).unwrap_or(0);
    shared.read.store(true, Ordering::Release);
    let known = shared.moments.read().map_or(0, |m| m.len());
    let count = (until.min(END) / EVERY).ceil() as usize + 1;
    if known >= count {
        return Ok(());
    }
    // Only one program at a time may lengthen a film; another keeps what it makes to itself.
    let guard = fs::File::create(path.with_extension("lock"))?;
    let mut file = if guard.try_lock().is_ok() {
        prune()?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        file.set_len(whole)?;
        file.seek(io::SeekFrom::End(0))?;
        Some(file)
    } else {
        None
    };
    // Half the processor, so the picture stays smooth.
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads((cores / 2).max(1))
        .build()
        .map_err(io::Error::other)?;
    pool.install(|| {
        // The same planet always lives the same life, so a film cut short is continued by living
        // it again up to there.
        let mut planet = Planet::new(seed, GRID);
        for index in 0..count {
            if index > 0 {
                for _ in 0..(EVERY / STEP) as usize {
                    if shared.stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    planet.step();
                }
            }
            if index < known {
                continue;
            }
            let packed = Packed::new(&planet.moment());
            if let Some(file) = &mut file {
                let mut bytes = Vec::with_capacity(packed.len() + 32);
                packed.write(&mut bytes)?;
                file.write_all(&bytes)?;
            }
            if let Ok(mut moments) = shared.moments.write() {
                moments.push(packed);
            }
        }
        Ok(())
    })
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
