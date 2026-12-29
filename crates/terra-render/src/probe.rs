//! What can be asked about the ground near the camera.

use glam::DVec3;
use terra_world::PLANET_RADIUS_M;

/// Ground height and water depth found at a place near the camera.
#[derive(Clone, Copy, Debug)]
pub struct Sounding {
    pub at: DVec3,
    pub height: f64,
    pub water: f64,
}

/// Ground under the pilot, extrapolated from the last probe.
#[derive(Clone, Copy, Debug)]
pub struct Ground {
    pub at: DVec3,
    pub height: f64,
    /// Metres of rise per metre along the surface.
    pub slope: DVec3,
}

impl Ground {
    pub fn below(&self, direction: DVec3) -> f64 {
        let offset = (direction - self.at) * PLANET_RADIUS_M;
        // Old probes far away say nothing about the slope here.
        let trust = (1.0 - offset.length() / 400.0).max(0.0);
        // The sea carries the pilot too.
        (self.height + self.slope.dot(offset) * trust).max(0.0)
    }
}

/// An upright trunk or boulder.
#[derive(Clone, Copy, Debug)]
pub struct Solid {
    /// Where it leaves the ground, metres from the planet's centre.
    pub foot: DVec3,
    pub radius: f64,
    pub height: f64,
}
