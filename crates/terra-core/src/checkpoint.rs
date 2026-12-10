//! Versioned binary checkpoint format (`TERRA3D`, version 1).
//!
//! A checkpoint is an 8-byte magic (`TERRA3D\0`), a little-endian `u16` version,
//! then a bincode 2 standard-config encoding of the private [`Checkpoint`]
//! payload. Version 1 has **no migrations**: bincode is not self-describing, so
//! field order, field types and the payload layout are the format. Changing any
//! of them requires a version bump with an explicit migration or refusal path.
//!
//! Saving writes a `create_new` temporary file in the destination directory,
//! flushes and `sync_all`s it, atomically renames it over the destination and,
//! on Unix, fsyncs the parent directory. A failed save removes the temporary.
//! Loading enforces the 512 MiB size limit, magic/version, absence of trailing
//! bytes and full validation before constructing a [`Simulation`].
//!
//! Handbook: `docs/07-data-formats.md` §1.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    climate::{Climate, ClimateCheckpoint},
    mesh::Icosphere,
    simulation::{Simulation, SurfaceMarker, WorldSettings},
    tectonics::{GeologyCheckpoint, Tectonics},
    time::PlanetTime,
};

/// File magic, including the trailing NUL.
const MAGIC: &[u8; 8] = b"TERRA3D\0";
/// On-disk format version. Version 1 has no migration path.
const VERSION: u16 = 1;
/// Maximum accepted checkpoint size in bytes (512 MiB).
const LIMIT: usize = 512 * 1024 * 1024;

/// Serialized payload; field order is part of the version-1 format.
#[derive(Serialize, Deserialize)]
struct Checkpoint {
    /// Seed, frequency and terrain settings.
    settings: WorldSettings,
    /// Exact simulation time.
    time: PlanetTime,
    /// World UUID.
    id: Uuid,
    /// Total water inventory in m³.
    water_m3: f64,
    /// Inspection marker state.
    marker: SurfaceMarker,
    /// Per-cell bed heights in metres relative to the sea datum.
    bed_m: Vec<f64>,
    /// Complete plate and sea-level state.
    geology: GeologyCheckpoint,
    /// Complete climate and water state.
    climate: ClimateCheckpoint,
}

/// Atomically write `world` to `path`.
///
/// # Errors
///
/// Returns any I/O error from creating, writing, syncing or renaming, or a
/// serialization error from bincode. On failure the temporary file is removed.
pub(crate) fn save(world: &Simulation, path: &Path) -> io::Result<()> {
    let checkpoint = Checkpoint {
        settings: world.settings,
        time: world.time,
        id: world.world_id,
        water_m3: world.total_water_m3,
        marker: world.marker,
        bed_m: world.bed_m.to_vec(),
        geology: world.geology.checkpoint(),
        climate: world.climate.checkpoint(),
    };
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".terra-{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(MAGIC)?;
        writer.write_all(&VERSION.to_le_bytes())?;
        bincode::serde::encode_into_std_write(
            &checkpoint,
            &mut writer,
            bincode::config::standard().with_limit::<LIMIT>(),
        )
        .map_err(io::Error::other)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Read and fully validate a checkpoint.
///
/// # Errors
///
/// Returns [`io::ErrorKind::InvalidData`] for a file over 512 MiB, wrong magic or
/// version, trailing bytes, invalid metadata, mesh or bed, or a failed geology
/// or climate restore. Returns a plain I/O error when the file cannot be read.
pub(crate) fn load(path: &Path) -> io::Result<Simulation> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut reader = BufReader::new(File::open(path)?);
    if reader.get_ref().metadata()?.len() > LIMIT as u64 {
        return Err(invalid("checkpoint exceeds the size limit"));
    }
    let mut magic = [0; 8];
    let mut version = [0; 2];
    reader.read_exact(&mut magic)?;
    reader.read_exact(&mut version)?;
    if &magic != MAGIC || u16::from_le_bytes(version) != VERSION {
        return Err(invalid("unknown checkpoint format or version"));
    }
    let c: Checkpoint = bincode::serde::decode_from_std_read(
        &mut reader,
        bincode::config::standard().with_limit::<LIMIT>(),
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if reader.read(&mut version)? != 0
        || !c.settings.terrain.valid()
        || PlanetTime::new(c.time.years(), c.time.millis_of_year()).is_none()
        || !c.water_m3.is_finite()
        || c.water_m3 < 0.0
        || c.marker.id == 0
        || !c.marker.direction.is_finite()
        || !c.marker.direction.is_normalized()
    {
        return Err(invalid("invalid checkpoint metadata"));
    }
    let surface = Arc::new(
        Icosphere::new(c.settings.frequency).ok_or_else(|| invalid("invalid grid frequency"))?,
    );
    if c.bed_m.len() != surface.cells().len() || c.bed_m.iter().any(|x| !x.is_finite()) {
        return Err(invalid("invalid checkpoint bed"));
    }
    let bed_m: Arc<[f64]> = c.bed_m.into();
    let geology = Tectonics::restore(
        Arc::clone(&surface),
        c.settings.seed,
        c.time.years(),
        c.geology,
    )
    .ok_or_else(|| invalid("invalid checkpoint geology"))?;
    let geology_view = geology.geology().into();
    let climate = Climate::restore(
        Arc::clone(&surface),
        Arc::clone(&bed_m),
        c.settings.seed,
        c.time,
        c.climate,
    )
    .ok_or_else(|| invalid("invalid checkpoint climate"))?;
    Ok(Simulation {
        settings: c.settings,
        world_id: c.id,
        time: c.time,
        surface,
        geology,
        climate,
        total_water_m3: c.water_m3,
        bed_m,
        geology_view,
        marker: c.marker,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulation::Fidelity;

    #[test]
    fn save_and_resume_weather_and_deep_time() {
        let slot = std::env::temp_dir().join(format!("terra-test-{}.checkpoint", Uuid::new_v4()));
        let mut original = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let t = PlanetTime::new(5_000_000, 10_000_000_000).unwrap();
        original.advance_to(t, Fidelity::Representative).unwrap();
        let marker = original.marker;
        assert!(original.set_marker_deployed(original.world_id, marker.id, false));
        original.save(&slot).unwrap();
        let mut loaded = Simulation::load(&slot).unwrap();
        assert_eq!(loaded.time(), t);
        assert_eq!(loaded.world_id, original.world_id);
        assert_eq!(loaded.marker.id, marker.id);
        assert_eq!(loaded.marker.direction, marker.direction);
        assert!(!loaded.marker.deployed);
        for (target, fidelity) in [
            (
                t.checked_add_millis(4_000_000_000).unwrap(),
                Fidelity::Weather,
            ),
            (PlanetTime::at_year(6_500_000), Fidelity::Representative),
        ] {
            original.advance_to(target, fidelity).unwrap();
            loaded.advance_to(target, fidelity).unwrap();
            let a = original.snapshot();
            let b = loaded.snapshot();
            assert_eq!(a.bed_m.as_ref(), b.bed_m.as_ref());
            assert_eq!(a.carbon_ppm, b.carbon_ppm);
            assert!(
                a.climate
                    .iter()
                    .zip(b.climate.iter())
                    .all(|(x, y)| x.soil_water_mm == y.soil_water_mm
                        && x.temperature_c == y.temperature_c)
            );
        }
        fs::write(&slot, b"truncated").unwrap();
        assert!(Simulation::load(&slot).is_err());
        fs::remove_file(slot).unwrap();
    }
}
