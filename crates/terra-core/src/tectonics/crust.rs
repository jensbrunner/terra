//! Plate-local crust material and the buoyancy model.
//!
//! A `Column` is a vertical material column, not a mesh cell. Thicknesses are
//! metres of buoyant material; ages are Myr since world generation, negative for
//! inherited crust. `Plate` owns one `Option<Column>` per physical cell index in
//! its own rotated frame; world cells only sample the owning plate.
//!
//! Invariants: masses are non-negative and finite; the continental fraction is
//! `clamp(continental_m / 32_000, 0, 1)`; `is_continental()` uses the 15 km
//! threshold. `transfer` moves a fraction of buoyant material and mixes
//! formation ages by mass, so total buoyant volume is conserved apart from area
//! scaling. Do not reorder or renormalize these rules: legacy fixtures compare
//! column thickness and crust age cell-for-cell.
//!
//! Handbook: `docs/03-simulation-core.md` §4.

use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};

/// One vertical material column in a plate-local frame.
///
/// `continental_m` and `sediment_m` are buoyant thicknesses in metres; the
/// remaining fields carry relief and formation ages. `Default` is empty ocean
/// crust at age zero.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(super) struct Column {
    /// Buoyant continental material in metres; 32 km maps to fraction 1.
    pub continental_m: f64,
    /// Sediment thickness in metres; adds buoyancy and is redistributed.
    pub sediment_m: f64,
    /// Oceanic crust formation time in Myr; negative values predate year zero.
    pub ocean_formed_myr: f64,
    /// Continental crust formation time in Myr; negative values are inherited.
    pub continent_formed_myr: f64,
    /// Non-isostatic relief in metres from generation, collision or rifting.
    pub relief_m: f64,
    /// Volcanic-arc uplift in metres; relaxes on a 34 Myr timescale.
    pub arc_m: f64,
    /// Time this column has spent overridden at a boundary, in Myr.
    pub overlap_myr: f64,
}

impl Column {
    /// Continental plus sediment thickness in metres.
    pub fn buoyant_m(self) -> f64 {
        self.continental_m + self.sediment_m
    }

    /// Continental material fraction in `[0, 1]` (`32 km` maps to 1).
    pub fn continental_fraction(self) -> f64 {
        (self.continental_m / 32_000.0).clamp(0.0, 1.0)
    }

    /// Buoyant material plus remaining oceanic crust; 7 km at fraction 0.
    pub fn thickness_m(self) -> f64 {
        self.buoyant_m() + (1.0 - self.continental_fraction()) * 7000.0
    }

    /// Whether this column counts as continental (`>= 15 000 m` of material).
    pub fn is_continental(self) -> bool {
        self.continental_m >= 15_000.0
    }

    /// Isostatic ocean-floor elevation in metres at `myr`.
    ///
    /// Cools and subsides as `-2450 - 3110 × sqrt(1 - exp(-age / 54))`, where
    /// `age = max(myr - ocean_formed_myr, 0)` is in Myr.
    pub fn ocean_floor_m(self, myr: f64) -> f64 {
        let cooling = (-(-(myr - self.ocean_formed_myr).max(0.0) / 54.0).exp_m1()).sqrt();
        -2450.0 - 3110.0 * cooling
    }

    /// Column elevation in metres at `myr`.
    ///
    /// Blends ocean floor and continental buoyancy by the continental fraction,
    /// then adds sediment uplift, relief and arc material. Sediment beyond
    /// 3,500 m is partly buried and contributes less uplift.
    pub fn elevation_m(self, myr: f64) -> f64 {
        let fraction = self.continental_fraction();
        let buried = (self.sediment_m - 3500.0).max(0.0);
        let sediment_uplift = (0.49 - 0.22 * fraction)
            * (self.sediment_m - buried + buried / (1.0 + buried / 4500.0));
        self.ocean_floor_m(myr) * (1.0 - fraction)
            + continental_elevation(self.continental_m) * fraction
            + sediment_uplift
            + self.relief_m
            + self.arc_m
    }

    /// Relief target that relaxes an over-thick continental root, in metres.
    pub fn relaxed_root_offset(self) -> f64 {
        let excess = (self.continental_m - 34_000.0).max(0.0);
        let dense_fraction = -(-excess / 3500.0).exp_m1();
        let supported =
            34_000.0 + excess * (1.0 - dense_fraction) - 4000.0 * dense_fraction.powi(2);
        continental_elevation(supported) - continental_elevation(self.continental_m.max(34_000.0))
    }
}

fn continental_elevation(thickness_m: f64) -> f64 {
    let excess = thickness_m - 33_000.0;
    let buoyant = if excess <= 0.0 {
        excess
    } else {
        excess / (1.0 + excess / 32_000.0)
    };
    580.0 + 0.19 * buoyant
}

/// One tectonic plate in its own rotated frame.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Plate {
    /// Plate ID; also the deterministic tie-breaker in `strength`.
    pub id: u32,
    /// Local-to-world rotation; its conjugate maps world directions into the plate.
    pub rotation: DQuat,
    /// Angular velocity in rad/Myr in the world frame.
    pub omega: DVec3,
    /// Birth time in Myr; may be negative for inherited plates.
    pub born_myr: f64,
    /// Per physical cell index in the plate frame; `None` means no material.
    pub columns: Vec<Option<Column>>,
}

/// Transfer a fraction of the donor's remaining solid volume with its formation age.
///
/// The receiver gains `fraction × source_area / receiver_area` of the donor's
/// continental and sediment material. The receiver's continental formation age
/// is mixed by mass, and the donor retains `1 - fraction`. Callers must pass
/// positive areas; this function does not check them.
pub(super) fn transfer(
    donor: &mut Column,
    source_m2: f64,
    receiver: &mut Column,
    receiver_m2: f64,
    fraction: f64,
) {
    let ratio = fraction * source_m2 / receiver_m2;
    let prior_m = receiver.continental_m;
    receiver.continental_m += donor.continental_m * ratio;
    receiver.sediment_m += donor.sediment_m * ratio;
    if donor.continental_m > 0.0 && receiver.continental_m > 0.0 {
        receiver.continent_formed_myr = (receiver.continent_formed_myr * prior_m
            + donor.continent_formed_myr * (receiver.continental_m - prior_m))
            / receiver.continental_m;
    }
    donor.continental_m *= 1.0 - fraction;
    donor.sediment_m *= 1.0 - fraction;
}
