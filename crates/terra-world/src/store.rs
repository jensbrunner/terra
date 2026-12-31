//! World identity and the lands kept on disk, each with the maps last drawn of it.

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

use crate::{
    sphere::{Cells, Padded},
    tape::Tape,
};

use crate::{
    carve::{self, Maps},
    land::Land,
    rivers::{Reach, Rivers},
};

/// Bump whenever carving, the maps of a land or the layout of either file changes.
const CACHE_VERSION: u32 = 31;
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
            size: carve::SIZE,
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
    let mut maps = read(&path(id, "maps"), id.size).unwrap_or_else(|_| {
        let mut maps = land.maps();
        // Only the next visit is slower if this fails.
        let _ = write(&path(id, "maps"), &mut maps);
        maps
    });
    // Quick to do again, and lands saved by older versions left cells out.
    maps.rivers.file(id.size);
    Some((land, maps))
}

/// Make the land of an instant of the globe. [`remember`] writes it down.
pub fn carve(id: LandId, fields: &carve::Fields) -> (Land, Maps) {
    let started = Instant::now();
    let land = carve::carve(fields);
    let maps = land.maps();
    println!(
        "carved year {} million in {:.1} s",
        id.age_myr,
        started.elapsed().as_secs_f32()
    );
    (land, maps)
}

/// Write a new land down, so that the next visit finds it. Its maps follow at that visit.
pub fn remember(id: LandId, land: &mut Land) -> io::Result<()> {
    keep(id, land)?;
    prune(&cache_directory())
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
    let mut lands = Vec::new();
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&current) {
            lands.push((entry.metadata()?.modified()?, entry.path()));
        }
        if [".bake", ".maps", ".land"]
            .iter()
            .any(|e| name.ends_with(e))
        {
            files.push(entry.path());
        }
    }
    lands.sort();
    let latest = lands.into_iter().rev().take(KEPT);
    let kept: Vec<PathBuf> = latest
        .flat_map(|(_, land)| [land.with_extension("maps"), land])
        .collect();
    for path in files {
        if !kept.contains(&path) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// The maps file: the fields, the numbers of reaches and of listed ones, and the rivers.
fn tape(maps: &mut Maps, tape: &mut Tape) -> io::Result<()> {
    tape.some(&mut maps.height)?;
    tape.some(&mut maps.climate)?;
    tape.some(&mut maps.ground)?;
    tape.some(&mut maps.drained)?;
    let rivers = &mut maps.rivers;
    let mut counts = [rivers.reaches.len() as u64, rivers.lists.len() as u64];
    tape.one(&mut counts)?;
    rivers.reaches.resize(counts[0] as usize, Reach::default());
    rivers.lists.resize(counts[1] as usize, 0);
    tape.some(&mut rivers.reaches)?;
    tape.some(&mut rivers.bins)?;
    tape.some(&mut rivers.lists)
}

fn write(path: &Path, maps: &mut Maps) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = io::BufWriter::new(fs::File::create(&partial)?);
    tape(maps, &mut Tape::Write(&mut file))?;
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
        rivers: Rivers {
            bins: vec![0; Cells(size).count() + 1],
            ..Default::default()
        },
    };
    tape(&mut maps, &mut Tape::Read(&mut file))?;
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
        write(&file, &mut maps).expect("write");
        let back = read(&file, maps.size).expect("read");
        fs::remove_dir_all(&folder).expect("clear up");
        let all = |b: &Maps| b.digests(|bytes| bytes.iter().map(|&v| u64::from(v)).sum());
        assert_eq!(all(&maps), all(&back));
        assert_eq!(back.height[7], 123.0);
    }
}
