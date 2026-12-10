//! Simulation orchestration and immutable snapshots.
//!
//! [`Simulation`] owns the authoritative state and is the only path that evolves
//! a world. Each geological step inside [`Simulation::advance_to`] advances
//! climate to the step boundary, evolves slow climate (ice, carbon,
//! weathering), steps tectonics, applies optional erosion, solves sea level,
//! calves flooded ice, publishes the bed, and refreshes climate geography. The
//! climate is then advanced to the exact target.
//!
//! Two fidelities are re-exported from the climate module: representative
//! (seasonal means) and weather (every weather interval). Fidelity changes
//! resolution, not physical contracts.
//!
//! Water is conserved: `total_water_m3` is fixed, the ocean is total water minus
//! retained lake, ice and vapour, and sea level is solved from the ocean volume.
//! A [`WorldSnapshot`] is immutable and may lag the simulation; consumers must
//! treat its time, revision and sea datum as one generation and never relabel
//! old geometry with a newer time.
//!
//! Handbook: `docs/03-simulation-core.md` §7 and `docs/07-data-formats.md`.

use std::{io, path::Path, sync::Arc};

use glam::DVec3;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    climate::Climate,
    hydrology::Drainage,
    mesh::{DEFAULT_FREQUENCY, Icosphere},
    tectonics::{Geology, Tectonics},
    terrain::{InitialTerrain, TerrainSettings},
    time::PlanetTime,
};

pub use crate::climate::{ClimateCell, Fidelity};

/// Deterministic world definition: content is fully determined by these fields.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WorldSettings {
    /// Signed 32-bit world seed; selects footprints and procedural draws.
    pub seed: i32,
    /// Icosphere subdivision frequency; valid range is `1..=MAX_FREQUENCY`.
    pub frequency: u32,
    /// Initial-terrain generator settings.
    pub terrain: TerrainSettings,
}

impl Default for WorldSettings {
    /// Reference world: seed 31742 at [`DEFAULT_FREQUENCY`].
    fn default() -> Self {
        Self {
            seed: 31742,
            frequency: DEFAULT_FREQUENCY,
            terrain: TerrainSettings::default(),
        }
    }
}

/// A durable record projected into the ground inspection scene.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SurfaceMarker {
    /// Stable marker ID within the world.
    pub id: u64,
    /// Unit surface direction in the planet-fixed frame.
    pub direction: DVec3,
    /// Whether the marker is currently deployed in the inspection scene.
    pub deployed: bool,
}

/// Immutable view published to presentation and consumer layers.
///
/// All heights share [`WorldSnapshot::sea_level_m`] as their datum. `Arc` fields
/// are cheap to clone and must be treated as read-only.
#[derive(Clone, Debug)]
pub struct WorldSnapshot {
    /// Session UUID; identity for caches and marks, not world content.
    pub world_id: Uuid,
    /// Exact simulation time this snapshot describes.
    pub time: PlanetTime,
    /// Tectonics tick; changes only when geology steps.
    pub geography_revision: u64,
    /// Settings that produced the world.
    pub settings: WorldSettings,
    /// Physical mesh shared with the simulation.
    pub surface: Arc<Icosphere>,
    /// Bed height in metres relative to `sea_level_m`; excludes grounded ice.
    pub bed_m: Arc<[f64]>,
    /// Per-cell plate and crust diagnostics.
    pub geology: Arc<[Geology]>,
    /// Drainage graph for this bed.
    pub drainage: Arc<Drainage>,
    /// Per-cell climate state.
    pub climate: Arc<[ClimateCell]>,
    /// Absolute sea-surface radius offset in metres, to add to `PLANET_RADIUS_M`.
    pub sea_level_m: f64,
    /// Liquid ocean volume in m³.
    pub ocean_m3: f64,
    /// Total water inventory in m³; conserved across steps.
    pub water_m3: f64,
    /// Atmospheric CO₂ in parts per million.
    pub carbon_ppm: f64,
    /// Inspection marker state.
    pub marker: SurfaceMarker,
}

/// Authoritative headless world state.
///
/// Construct with [`Simulation::new`] or [`Simulation::load`]; evolve only
/// through [`Simulation::advance_to`]. Fields are private so physical
/// invariants (water conservation, sea datum, tick/time agreement) cannot be
/// broken from outside.
pub struct Simulation {
    pub(crate) settings: WorldSettings,
    pub(crate) world_id: Uuid,
    pub(crate) time: PlanetTime,
    pub(crate) surface: Arc<Icosphere>,
    pub(crate) geology: Tectonics,
    pub(crate) climate: Climate,
    pub(crate) total_water_m3: f64,
    pub(crate) bed_m: Arc<[f64]>,
    pub(crate) geology_view: Arc<[Geology]>,
    pub(crate) marker: SurfaceMarker,
}

impl Simulation {
    /// Create a new world from `settings`.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidInput`] if the frequency is outside
    /// `1..=MAX_FREQUENCY` or any terrain setting is invalid. The world gets a
    /// fresh random UUID and starts at time zero.
    pub fn new(settings: WorldSettings) -> io::Result<Self> {
        let surface = Icosphere::new(settings.frequency)
            .map(Arc::new)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid icosphere frequency")
            })?;
        let terrain = InitialTerrain::generate(&surface, settings.seed, settings.terrain)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid terrain settings")
            })?;
        let mut geology = Tectonics::new(Arc::clone(&surface), settings.seed, terrain);
        let bed_m: Arc<[f64]> = geology.heights(geology.ocean_volume_m3()).into();
        let geology_view = geology.geology().into();
        let climate = Climate::new(Arc::clone(&surface), Arc::clone(&bed_m), settings.seed);
        let marker = SurfaceMarker {
            id: 1,
            direction: pick_marker(&surface, &bed_m),
            deployed: true,
        };
        let total_water_m3 = geology.ocean_volume_m3() + climate.retained_water_m3();
        Ok(Self {
            settings,
            world_id: Uuid::new_v4(),
            time: PlanetTime::default(),
            surface,
            geology,
            climate,
            total_water_m3,
            bed_m,
            geology_view,
            marker,
        })
    }

    /// Current simulation time.
    pub fn time(&self) -> PlanetTime {
        self.time
    }

    /// Geological step length of this world's grid, in years.
    pub fn geological_step_years(&self) -> u64 {
        self.surface.geological_step_years()
    }

    /// Time of the next geological step boundary, or `None` if the year count
    /// would overflow.
    pub fn next_step(&self) -> Option<PlanetTime> {
        (self.geology.tick() + 1)
            .checked_mul(self.geological_step_years())
            .map(PlanetTime::at_year)
    }

    /// Advance the world to `target`, running complete geological steps and then
    /// bringing climate to the exact target.
    ///
    /// A target equal to the current time is a no-op.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidInput`] if `target` is earlier than the
    /// current time. The simulation never runs backwards.
    pub fn advance_to(&mut self, target: PlanetTime, fidelity: Fidelity) -> io::Result<()> {
        if target < self.time {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "simulation cannot advance backwards",
            ));
        }
        if target == self.time {
            return Ok(());
        }
        while let Some(step) = self.next_step().filter(|&step| step <= target) {
            self.climate.advance_to(step, fidelity);
            let quantum_years = self.geological_step_years() as f64;
            self.climate.evolve_slow(quantum_years, self.total_water_m3);
            let erosion_years = self.geology.step();
            let ocean = self.total_water_m3 - self.climate.retained_water_m3();
            if let Some(years) = erosion_years {
                self.geology.erode(self.climate.runoff(), years, ocean);
            }
            let mut bed = self.geology.heights(ocean);
            while self.climate.calve_flooded_ice(&bed) {
                bed = self
                    .geology
                    .heights(self.total_water_m3 - self.climate.retained_water_m3());
            }
            self.bed_m = bed.into();
            self.climate
                .update_geography(Arc::clone(&self.bed_m), step, quantum_years);
            self.geology_view = self.geology.geology().into();
            self.time = step;
        }
        self.climate.advance_to(target, fidelity);
        self.time = target;
        Ok(())
    }

    /// Build an immutable snapshot at the current time.
    ///
    /// Takes `&mut self` because the climate snapshot refreshes cached derived
    /// fields. Cloning the result is cheap; mutating the world afterwards leaves
    /// the snapshot unchanged.
    pub fn snapshot(&mut self) -> WorldSnapshot {
        WorldSnapshot {
            world_id: self.world_id,
            time: self.time,
            geography_revision: self.geology.tick(),
            settings: self.settings,
            surface: Arc::clone(&self.surface),
            bed_m: Arc::clone(&self.bed_m),
            geology: Arc::clone(&self.geology_view),
            drainage: self.climate.drainage(),
            climate: self.climate.snapshot().into(),
            sea_level_m: self.geology.sea_level_m(),
            ocean_m3: self.geology.ocean_volume_m3(),
            water_m3: self.total_water_m3,
            carbon_ppm: self.climate.carbon_ppm,
            marker: self.marker,
        }
    }

    /// Set the marker's deployed flag if both `world` and `marker_id` match.
    ///
    /// Returns `false` for a stale snapshot's world ID or marker ID, without
    /// changing anything.
    pub fn set_marker_deployed(&mut self, world: Uuid, marker_id: u64, deployed: bool) -> bool {
        if self.world_id != world || self.marker.id != marker_id {
            return false;
        }
        self.marker.deployed = deployed;
        true
    }

    /// Atomically save the complete world to `destination`.
    ///
    /// # Errors
    ///
    /// Returns the underlying I/O or serialization error. A failed save does not
    /// leave a partial destination file; see `checkpoint` for the atomic protocol.
    pub fn save(&self, destination: &Path) -> io::Result<()> {
        crate::checkpoint::save(self, destination)
    }

    /// Load a world previously written by [`Simulation::save`].
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidData`] for a malformed or unsupported
    /// checkpoint, or an I/O error when the file cannot be read.
    pub fn load(source: &Path) -> io::Result<Self> {
        crate::checkpoint::load(source)
    }
}

fn pick_marker(mesh: &Icosphere, bed: &[f64]) -> DVec3 {
    let preferred = DVec3::new(1.0, 0.22, 0.6).normalize();
    let cell = mesh
        .cells()
        .iter()
        .enumerate()
        .filter(|(i, _)| bed[*i] > 45.0)
        .max_by(|(a, pa), (b, pb)| {
            let score = |i: usize, p: DVec3| p.dot(preferred) - 0.000_15 * (bed[i] - 160.0).abs();
            score(*a, pa.center).total_cmp(&score(*b, pb.center))
        });
    cell.map_or(preferred, |(_, cell)| {
        (cell.center + DVec3::new(0.0006, 0.0004, 0.0005)).normalize()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coupled_state_follows_small_reference_worlds() {
        let f1 = [
            include_str!("../../../tests/fixtures/legacy/31742-f1-y0.csv"),
            include_str!("../../../tests/fixtures/legacy/31742-f1-y500000.csv"),
            include_str!("../../../tests/fixtures/legacy/31742-f1-y2500000.csv"),
        ];
        let f2 = [
            include_str!("../../../tests/fixtures/legacy/60821-f2-y0.csv"),
            include_str!("../../../tests/fixtures/legacy/60821-f2-y500000.csv"),
            include_str!("../../../tests/fixtures/legacy/60821-f2-y2500000.csv"),
        ];
        for (seed, frequency, fixtures) in [(31742, 1, f1), (60821, 2, f2)] {
            let mut simulation = Simulation::new(WorldSettings {
                seed,
                frequency,
                ..Default::default()
            })
            .unwrap();
            for (year, fixture) in [0, 500_000, 2_500_000].into_iter().zip(fixtures) {
                simulation
                    .advance_to(PlanetTime::at_year(year), Fidelity::Representative)
                    .unwrap();
                let snapshot = simulation.snapshot();
                for (i, line) in fixture.lines().skip(3).enumerate() {
                    let row: Vec<_> = line.split(',').collect();
                    let reference = |column: usize| row[column].parse::<f64>().unwrap();
                    let climate = snapshot.climate[i];
                    let difference = |actual: f64, field: usize, tolerance: f64| {
                        let expected = reference(field);
                        assert!(
                            (actual - expected).abs() < tolerance,
                            "seed {seed} y{year} cell {i} field {field}: {actual} vs {expected}"
                        );
                    };
                    difference(snapshot.bed_m[i], 13, 0.10);
                    difference(climate.annual_temperature_c, 20, 0.08);
                    difference(climate.annual_precipitation_mm, 21, 8.0);
                    difference(climate.grounded_ice_m, 22, 1.0);
                    difference(climate.annual_runoff_mm, 23, 8.0);
                    difference(climate.soil_water_mm, 26, 1.0);
                    difference(climate.tree_fraction, 27, 0.01);
                    difference(climate.grass_fraction, 28, 0.01);
                }
            }
        }
    }
}
