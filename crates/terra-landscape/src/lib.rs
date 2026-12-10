//! Derived geography for a simulated Terra planet.
//!
//! This crate sits between the authoritative `terra-core` simulation and the
//! Bevy client. It consumes an immutable `WorldSnapshot` and produces
//! deterministic, derived geography shared by geometry, water, picking,
//! collision and plant placement. It is headless and has no renderer
//! dependency.
//!
//! # Position in the layer stack
//!
//! ```text
//! terra-core         physical simulation (authoritative)
//!     ↓ WorldSnapshot
//! terra-landscape    derived geography (this crate)
//!     ↓ tiles, water, colours, revisions
//! terra-app          Bevy desktop client
//! ```
//!
//! Dependencies point one way: `terra-app` → `terra-landscape` → `terra-core`,
//! and `terra-cli` → `terra-landscape` → `terra-core`.
//!
//! # Reconstruction pipeline
//!
//! 1. `address` maps directions to a cube-sphere quadtree. This is pure
//!    addressing: a tile is a reconstruction domain or draw patch, not a
//!    physical simulation cell.
//! 2. `macro_terrain` builds the geology-conditioned parent bed and its coarse
//!    drainage from the snapshot.
//! 3. `regional` adds nested erosion and channels on top of the parent.
//! 4. `surface` publishes canonical bed/solid/water queries and drawable tiles.
//! 5. `fields`, `ecology`, `appearance` and `revision` add visual cover,
//!    orbital colour and cache identities.
//!
//! # Units and conventions
//!
//! * Geographic positions are unit `DVec3` directions in the planet-fixed
//!   frame (north `+Z`); a rendered position is `PLANET_RADIUS_M +` a height.
//! * Heights are metres relative to the snapshot's sea datum.
//!   `MacroSample::physical_bed_m` is the authoritative core bed;
//!   `MacroSample::bed_m` is reconstructed.
//! * Contributing areas are square metres; widths and incision depths are
//!   metres. Face U/V and tile-local coordinates are dimensionless in `0..=1`.
//!
//! # Invariants
//!
//! * Physical state is authoritative. Reconstruction adds bounded detail and
//!   cannot change geological history or flip the shoreline sign.
//! * Geometry, water, picking, collision and placement use the same canonical
//!   reconstructed bed.
//! * Shared cube-edge samples are bit-identical, so neighbouring tiles agree.
//! * Revision lifetimes run one way: bed → solid → water/appearance.
//!
//! See `docs/04-landscape.md` for the narrative reference and
//! `docs/02-architecture.md` for coordinates and the two spatial structures.
//!
//! # Public surface
//!
//! * Addressing and LOD: `Face`, `Edge`, `TileKey`, `MAX_LEVEL`, `cut::*`.
//! * Macro terrain: `MacroTerrain`, `MacroSample`, `Conditioning`,
//!   `ParentSource`.
//! * Macro drainage: `BasinId`, `ReachId`, `Reach`, `Outlet`, `OutletKind`,
//!   `BoundaryCrossing`.
//! * Canonical surface: `Landscape`, `SurfacePoint`, `SurfaceHit`, `Tile`,
//!   `TileColors`, `WaterSample`, `WaterKind`, `Geometry`, `Overlay`,
//!   `GENERATOR_VERSION`.
//! * Regional reconstruction: `RegionalSample`, `RegionalChannel`,
//!   `channel_direction`, `REGIONAL_DOMAIN_LEVEL`.
//! * Fields and appearance: `sample_environment`, `EnvironmentSample`,
//!   `EcologicalSurface`, `EcologicalCover`, `OrbitalAppearance`.
//! * Revisions: `Revisions`, `BedKey`, `SolidKey`, `WaterKey`, `AppearanceKey`.

mod address;
mod appearance;
pub mod cut;
mod ecology;
mod fields;
mod macro_drainage;
mod macro_spline;
mod macro_terrain;
mod regional;
mod revision;
mod surface;

// Addressing and LOD.
pub use address::{Edge, Face, MAX_LEVEL, TileKey};
// Appearance, ecology and continuous fields.
pub use appearance::{EcologicalCover, OrbitalAppearance};
pub use ecology::EcologicalSurface;
pub use fields::{EnvironmentSample, sample_environment};
// Macro reconstruction and drainage.
pub use macro_drainage::{BasinId, BoundaryCrossing, Outlet, OutletKind, Reach, ReachId};
pub use macro_terrain::{Conditioning, MacroSample, MacroTerrain, ParentSource};
// Regional reconstruction.
pub use regional::{
    LEVEL as REGIONAL_DOMAIN_LEVEL, RegionalChannel, RegionalSample, channel_direction,
};
// Revision cache identities.
pub use revision::{AppearanceKey, BedKey, Revisions, SolidKey, WaterKey};
// Canonical surface and publication.
pub use surface::{
    GENERATOR_VERSION, Geometry, Landscape, Overlay, SurfaceHit, SurfacePoint, Tile, TileColors,
    WaterKind, WaterSample,
};
