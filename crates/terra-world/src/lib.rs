//! The life of a planet: plates, crust, sea, air, ice and plants, without any drawing.
//!
//! [`planet::Planet`] steps a million years at a time and yields [`record::Moment`]s, which are
//! all the rest of the program ever sees. How it works and why: `docs/simulation.md`.

pub mod carve;
pub mod climate;
pub mod cube;
pub mod grid;
pub mod ice;
pub mod land;
pub mod life;
pub mod meander;
pub mod noise;
pub mod planet;
pub mod plates;
pub mod record;
pub mod region;
pub mod rivers;
pub mod sphere;
pub mod store;
pub mod tape;
pub mod worker;

pub const PLANET_RADIUS_M: f64 = 6_371_000.0;
