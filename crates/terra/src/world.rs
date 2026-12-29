//! World identity and the on-disk cache of baked maps.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use terra_core::sphere::{Cells, Padded};

use crate::{
    bake::{self, Bake},
    film::Exposure,
    gpu::Gpu,
    rivers::{Reach, Rivers},
};

/// Bump whenever `bake.rs` changes its output or layout.
const CACHE_VERSION: u32 = 21;
/// Baked worlds kept on disk.
const KEPT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldId {
    pub seed: i32,
    /// Million years since the planet was first seen.
    pub age_myr: u32,
    pub size: usize,
}

impl Default for WorldId {
    fn default() -> Self {
        Self {
            seed: 31,
            age_myr: 0,
            size: crate::film::SIZE,
        }
    }
}

fn cache_directory() -> PathBuf {
    PathBuf::from("build/worlds")
}

fn path(id: WorldId) -> PathBuf {
    cache_directory().join(format!(
        "{}-{}-{}.v{CACHE_VERSION}.bake",
        id.seed, id.age_myr, id.size
    ))
}

/// The world of an instant whose rivers were carved before.
pub fn known(id: WorldId) -> Option<Bake> {
    read(&path(id), id.size).ok()
}

/// Carve rivers into an instant of the film, and remember the result.
pub fn carve(gpu: &Gpu, id: WorldId, land: Exposure) -> io::Result<Bake> {
    let started = Instant::now();
    let bake = bake::bake(&land.develop(gpu));
    println!(
        "carved year {} million in {:.1} s",
        id.age_myr,
        started.elapsed().as_secs_f32()
    );
    fs::create_dir_all(cache_directory())?;
    write(&path(id), &bake)?;
    prune(&cache_directory())?;
    Ok(bake)
}

/// Baked worlds are half a gigabyte each: drop old formats and all but the latest few.
fn prune(directory: &Path) -> io::Result<()> {
    let current = format!(".v{CACHE_VERSION}.bake");
    let mut kept = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&current) {
            kept.push((entry.metadata()?.modified()?, entry.path()));
        } else if name.ends_with(".bake") {
            fs::remove_file(entry.path())?;
        }
    }
    kept.sort();
    for (_, path) in kept.iter().rev().skip(KEPT) {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn write(path: &Path, bake: &Bake) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = io::BufWriter::new(fs::File::create(&partial)?);
    file.write_all(bytemuck::cast_slice(&bake.height))?;
    file.write_all(bytemuck::cast_slice(&bake.climate))?;
    file.write_all(bytemuck::cast_slice(&bake.ground))?;
    file.write_all(bytemuck::cast_slice(&bake.drained))?;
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
    let count = Padded(size).count();
    let mut bake = Bake {
        size,
        height: vec![0.0; count],
        climate: vec![[0.0; 4]; count],
        ground: vec![[0.0; 4]; count],
        drained: vec![0.0; count],
        rivers: Rivers::default(),
    };
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.height))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.climate))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.ground))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut bake.drained))?;
    let mut counts = [0; 2];
    for count in &mut counts {
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        *count = u64::from_le_bytes(bytes) as usize;
    }
    let rivers = &mut bake.rivers;
    rivers.reaches = vec![Reach::default(); counts[0]];
    rivers.bins = vec![0; Cells(size).count() + 1];
    rivers.lists = vec![0; counts[1]];
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.reaches))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.bins))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.lists))?;
    Ok(bake)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carved_world_reads_back_as_written() {
        let mut bake = Bake::blank();
        bake.height[7] = 123.0;
        bake.ground[9] = [1.0, 2.0, 3.0, 4.0];
        bake.rivers.reaches = vec![Reach::default(); 3];
        bake.rivers.lists = vec![2, 1, 0];
        let folder = std::env::temp_dir().join(format!("terra-test-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("make a folder");
        let file = folder.join("world.bake");
        write(&file, &bake).expect("write");
        let back = read(&file, bake.size).expect("read");
        fs::remove_dir_all(&folder).expect("clear up");
        let all = |b: &Bake| b.digests(|bytes| bytes.iter().map(|&v| u64::from(v)).sum());
        assert_eq!(all(&bake), all(&back));
        assert_eq!(back.height[7], 123.0);
    }
}
