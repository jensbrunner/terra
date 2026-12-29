//! World identity, simulation and the on-disk cache of baked maps.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use terra_core::{
    simulation::{Fidelity, Simulation, WorldSettings},
    time::PlanetTime,
};

use crate::{
    bake::{self, Bake},
    rivers::{Reach, Rivers},
};

/// Bump whenever `bake.rs` changes its output or layout.
const CACHE_VERSION: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldId {
    pub seed: i32,
    pub age_myr: u32,
    pub size: usize,
}

impl Default for WorldId {
    fn default() -> Self {
        Self {
            seed: 31742,
            age_myr: 45,
            size: 1024,
        }
    }
}

fn cache_directory() -> PathBuf {
    PathBuf::from("build/worlds")
}

pub fn load(id: WorldId, rebake: bool) -> io::Result<Bake> {
    let directory = cache_directory();
    fs::create_dir_all(&directory)?;
    let baked = directory.join(format!(
        "{}-{}-{}.v{CACHE_VERSION}.bake",
        id.seed, id.age_myr, id.size
    ));
    if !rebake && let Ok(bake) = read(&baked, id.size) {
        return Ok(bake);
    }
    let started = Instant::now();
    let checkpoint = directory.join(format!("{}-{}.world", id.seed, id.age_myr));
    let mut simulation = match Simulation::load(&checkpoint) {
        Ok(simulation) => simulation,
        Err(_) => {
            println!("simulating seed {} to {} Myr", id.seed, id.age_myr);
            let mut simulation = Simulation::new(WorldSettings {
                seed: id.seed,
                ..Default::default()
            })?;
            simulation.advance_to(
                PlanetTime::at_year(u64::from(id.age_myr) * 1_000_000),
                Fidelity::Representative,
            )?;
            simulation.save(&checkpoint)?;
            simulation
        }
    };
    println!("simulation ready in {:.1?}", started.elapsed());
    let started = Instant::now();
    let bake = bake::bake(&simulation.snapshot(), id.size);
    println!("baked {}² × 6 in {:.1?}", id.size, started.elapsed());
    write(&baked, &bake)?;
    Ok(bake)
}

fn write(path: &Path, bake: &Bake) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = io::BufWriter::new(fs::File::create(&partial)?);
    file.write_all(bytemuck::cast_slice(&bake.height))?;
    file.write_all(bytemuck::cast_slice(&bake.climate))?;
    file.write_all(bytemuck::cast_slice(&bake.ground))?;
    let rivers = &bake.rivers;
    for count in [rivers.reaches.len(), rivers.lists.len()] {
        file.write_all(&(count as u64).to_le_bytes())?;
    }
    file.write_all(bytemuck::cast_slice(&rivers.reaches))?;
    file.write_all(bytemuck::cast_slice(&rivers.bins))?;
    file.write_all(bytemuck::cast_slice(&rivers.lists))?;
    file.into_inner()?.sync_all()?;
    fs::rename(partial, path)
}

fn read(path: &Path, size: usize) -> io::Result<Bake> {
    let mut file = fs::File::open(path)?;
    let count = 6 * (size + 2 * bake::GUTTER).pow(2);
    let mut bake = Bake {
        size,
        height: vec![0.0; count],
        climate: vec![[0.0; 4]; count],
        ground: vec![[0.0; 4]; count],
        rivers: Rivers::default(),
    };
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.height))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.climate))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.ground))?;
    let mut counts = [0; 2];
    for count in &mut counts {
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        *count = u64::from_le_bytes(bytes) as usize;
    }
    let rivers = &mut bake.rivers;
    rivers.reaches = vec![Reach::default(); counts[0]];
    rivers.bins = vec![0; 6 * size * size + 1];
    rivers.lists = vec![0; counts[1]];
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.reaches))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.bins))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.lists))?;
    Ok(bake)
}
