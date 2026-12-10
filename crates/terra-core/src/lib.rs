//! Headless planet data and numerical simulation.
//!
//! `terra-core` is the authoritative physical model. It owns the icosphere mesh,
//! the fixed calendar, generated initial terrain, tectonics, climate, hydrology,
//! snapshots and checkpoints. It has no renderer, camera, GPU or cube-sphere
//! code; presentation layers consume [`simulation::WorldSnapshot`] and must not
//! mutate physical state.
//!
//! # Modules
//!
//! - [`mesh`] — icosphere topology, cell addressing and canonical interpolation.
//! - [`time`] — exact 365-day calendar in milliseconds.
//! - [`terrain`] — seeded initial continents and inherited erosion.
//! - [`hydrology`] — depression-filled flow routing and basin discovery.
//! - [`simulation`] — step orchestration, fidelity and immutable snapshots.
//! - [`tectonics`] — plate material, motion, boundaries and sea level.
//!
//! `checkpoint`, `climate` and `random` are private implementation modules; their
//! contracts are documented locally and in `docs/03-simulation-core.md`.
//!
//! # Units and conventions
//!
//! Distances are metres, times are milliseconds on a fixed 365-day year, and
//! elevations in [`simulation::WorldSnapshot`] are relative to that snapshot's
//! sea datum. Geographic directions are unit `DVec3` values in a planet-fixed
//! right-handed frame with north on +Z. See `docs/07-data-formats.md` for the
//! full unit table.
//!
//! # Invariants
//!
//! - Physical state is authoritative; derived detail cannot change history.
//! - [`simulation::Simulation::advance_to`] never moves time backwards.
//! - Total water is conserved; sea level is derived from the liquid ocean volume.
//! - Seeded generation is deterministic: `Random` draw order and the value-noise
//!   lattice are compatibility contracts, not free parameters.
//! - Checkpoint version 1 has no migrations; changing field order or types breaks
//!   existing saves.
//!
//! Deep architecture: `docs/03-simulation-core.md`.

mod checkpoint;
mod climate;
pub mod hydrology;
pub mod mesh;
mod random;
pub mod simulation;
pub mod tectonics;
pub mod terrain;
pub mod time;

/// Mean planetary radius used for all spherical geometry, in metres.
pub const PLANET_RADIUS_M: f64 = 6_371_000.0;
