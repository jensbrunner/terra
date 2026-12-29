//! World identity and the lands kept on disk, each with the maps last drawn of it.

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use terra_core::sphere::{Cells, Padded};

use crate::{
    carve::{self, Maps},
    gpu::Gpu,
    land::Land,
    painter::Readback,
    rivers::{Reach, Rivers},
};

/// Bump whenever carving, the maps of a land or the layout of either file changes.
const CACHE_VERSION: u32 = 22;
/// Lands kept on disk.
const KEPT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LandId {
    pub seed: i32,
    /// Million years since the planet was first seen.
    pub age_myr: u32,
    pub size: usize,
}

impl Default for LandId {
    fn default() -> Self {
        Self {
            seed: 31,
            age_myr: 0,
            size: crate::painter::SIZE,
        }
    }
}

fn cache_directory() -> PathBuf {
    PathBuf::from("build/worlds")
}

/// The file of the land itself, or of the `maps` drawn of it.
fn path(id: LandId, kind: &str) -> PathBuf {
    cache_directory().join(format!(
        "{}-{}-{}.v{CACHE_VERSION}.{kind}",
        id.seed, id.age_myr, id.size
    ))
}

/// The land of an instant whose rivers were carved before, with its maps.
pub fn known(id: LandId) -> Option<(Land, Maps)> {
    let file = fs::File::open(path(id, "land")).ok()?;
    let mut input = DeflateDecoder::new(io::BufReader::new(file));
    let land = Land::read(&mut input, id.size).ok()?;
    // A land that has changed since it was last looked at has no maps yet.
    let maps = read(&path(id, "maps"), id.size).unwrap_or_else(|_| {
        let maps = land.maps();
        // Only the next visit is slower if this fails.
        let _ = write(&path(id, "maps"), &maps);
        maps
    });
    Some((land, maps))
}

/// Carve rivers into an instant of the globe, and remember the result.
pub fn carve(gpu: &Gpu, id: LandId, readback: Readback) -> io::Result<(Land, Maps)> {
    let started = Instant::now();
    let mut land = carve::carve(&readback.read(gpu));
    let maps = land.maps();
    println!(
        "carved year {} million in {:.1} s",
        id.age_myr,
        started.elapsed().as_secs_f32()
    );
    keep(id, &mut land)?;
    write(&path(id, "maps"), &maps)?;
    prune(&cache_directory())?;
    Ok((land, maps))
}

/// Write the land down as it is now. Its maps are drawn again at the next visit.
pub fn keep(id: LandId, land: &mut Land) -> io::Result<()> {
    fs::create_dir_all(cache_directory())?;
    match fs::remove_file(path(id, "maps")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let path = path(id, "land");
    let partial = path.with_extension("partial");
    let file = io::BufWriter::new(fs::File::create(&partial)?);
    let mut out = DeflateEncoder::new(file, Compression::fast());
    land.write(&mut out)?;
    out.finish()?.into_inner()?.sync_all()?;
    fs::rename(partial, path)
}

/// Maps are half a gigabyte: drop old formats and all but the latest few lands.
fn prune(directory: &Path) -> io::Result<()> {
    let current = format!(".v{CACHE_VERSION}.land");
    let mut kept = Vec::new();
    let mut others = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&current) {
            kept.push((entry.metadata()?.modified()?, entry.path()));
        } else if [".bake", ".maps", ".land"]
            .iter()
            .any(|e| name.ends_with(e))
        {
            others.push(entry.path());
        }
    }
    kept.sort();
    let latest: Vec<PathBuf> = kept.iter().rev().take(KEPT).map(|k| k.1.clone()).collect();
    for (_, path) in &kept {
        if !latest.contains(path) {
            fs::remove_file(path)?;
        }
    }
    for path in others {
        if !latest
            .iter()
            .any(|land| land.with_extension("maps") == path)
        {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn write(path: &Path, maps: &Maps) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = io::BufWriter::new(fs::File::create(&partial)?);
    file.write_all(bytemuck::cast_slice(&maps.height))?;
    file.write_all(bytemuck::cast_slice(&maps.climate))?;
    file.write_all(bytemuck::cast_slice(&maps.ground))?;
    file.write_all(bytemuck::cast_slice(&maps.drained))?;
    let rivers = &maps.rivers;
    for count in [rivers.reaches.len(), rivers.lists.len()] {
        file.write_all(&(count as u64).to_le_bytes())?;
    }
    file.write_all(bytemuck::cast_slice(&rivers.reaches))?;
    file.write_all(bytemuck::cast_slice(&rivers.bins))?;
    file.write_all(bytemuck::cast_slice(&rivers.lists))?;
    file.into_inner()?.sync_all()?;
    fs::rename(partial, path)
}

fn read(path: &Path, size: usize) -> io::Result<Maps> {
    let mut file = fs::File::open(path)?;
    let count = Padded(size).count();
    let mut maps = Maps {
        size,
        height: vec![0.0; count],
        climate: vec![Default::default(); count],
        ground: vec![Default::default(); count],
        drained: vec![0.0; count],
        rivers: Rivers::default(),
    };
    file.read_exact(bytemuck::cast_slice_mut(&mut maps.height))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut maps.climate))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut maps.ground))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut maps.drained))?;
    let mut counts = [0; 2];
    for count in &mut counts {
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        *count = u64::from_le_bytes(bytes) as usize;
    }
    let rivers = &mut maps.rivers;
    rivers.reaches = vec![Reach::default(); counts[0]];
    rivers.bins = vec![0; Cells(size).count() + 1];
    rivers.lists = vec![0; counts[1]];
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.reaches))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.bins))?;
    file.read_exact(bytemuck::cast_slice_mut(&mut rivers.lists))?;
    Ok(maps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carved_world_reads_back_as_written() {
        let mut maps = Maps::blank();
        maps.height[7] = 123.0;
        maps.ground[9] = crate::carve::Soil {
            trees: 1.0,
            grass: 2.0,
            ice: 3.0,
            hardness: 4.0,
        };
        maps.rivers.reaches = vec![Reach::default(); 3];
        maps.rivers.lists = vec![2, 1, 0];
        let folder = std::env::temp_dir().join(format!("terra-test-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("make a folder");
        let file = folder.join("world.textures");
        write(&file, &maps).expect("write");
        let back = read(&file, maps.size).expect("read");
        fs::remove_dir_all(&folder).expect("clear up");
        let all = |b: &Maps| b.digests(|bytes| bytes.iter().map(|&v| u64::from(v)).sum());
        assert_eq!(all(&maps), all(&back));
        assert_eq!(back.height[7], 123.0);
    }
}
