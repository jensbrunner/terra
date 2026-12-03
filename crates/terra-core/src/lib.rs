//! Headless planet data and numerical simulation.

pub mod hydrology;
pub mod mesh;
mod random;
pub mod tectonics;
pub mod terrain;
pub mod time;

pub const PLANET_RADIUS_M: f64 = 6_371_000.0;
