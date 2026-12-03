use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(super) struct Column {
    pub continental_m: f64,
    pub sediment_m: f64,
    pub ocean_formed_myr: f64,
    pub continent_formed_myr: f64,
    pub relief_m: f64,
    pub arc_m: f64,
    pub overlap_myr: f64,
}

impl Column {
    pub fn buoyant_m(self) -> f64 {
        self.continental_m + self.sediment_m
    }

    pub fn continental_fraction(self) -> f64 {
        (self.continental_m / 32_000.0).clamp(0.0, 1.0)
    }

    pub fn thickness_m(self) -> f64 {
        self.buoyant_m() + (1.0 - self.continental_fraction()) * 7000.0
    }

    pub fn is_continental(self) -> bool {
        self.continental_m >= 15_000.0
    }

    pub fn ocean_floor_m(self, myr: f64) -> f64 {
        let cooling = (-(-(myr - self.ocean_formed_myr).max(0.0) / 54.0).exp_m1()).sqrt();
        -2450.0 - 3110.0 * cooling
    }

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

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Plate {
    pub id: u32,
    pub rotation: DQuat,
    pub omega: DVec3,
    pub born_myr: f64,
    pub columns: Vec<Option<Column>>,
}

/// Transfer a fraction of the donor's remaining solid volume with its formation age.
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
