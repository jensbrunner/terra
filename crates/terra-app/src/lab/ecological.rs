//! Valley and sparse-comparison fixtures for the shared ecological site.
//!
//! Two geographic sites exercise the same treatment on different substrates:
//!
//! - **Valley** (seed 31742) at 0.0406805692° N, 46.0090535093° E, following a
//!   downstream bearing of 1.4861 rad from the Phase 06/07 basin. Poses range from
//!   1.45 Mm orbit through aircraft/flythrough to ground and shoreline.
//! - **Sparse** (seed 60821) at −59.7640321469° N, 173.9722773935° E, bearing
//!   2.2053 rad. The pale southern bench is the deliberately different control:
//!   it should not produce the valley's green riparian corridor.
//!
//! Both are 45 Myr at frequency 35. `lat`/`lon` are converted to unit directions;
//! downstream offsets are metres along the local tangent frame. `valley-walk`
//! returns along a 19.2 m route, `valley-flythrough` ends 1.25 km downstream.
//! Coordinates and routes match `PLAN/results/10-FIXTURES.toml`.

use glam::DVec3;
use terra_core::PLANET_RADIUS_M;

use super::{Fixture, Mode, Pose};

/// Configure a valley/sparse fixture by name; `false` means another family owns it.
///
/// The tuple is `(name, mode, clearance_m, tilt_rad)`. Site identity, seed, year,
/// downstream bearing and route endpoints are chosen from the name prefix.
pub(super) fn configure(name: &str, fixture: &mut Fixture) -> bool {
    let (name, mode, clearance, tilt) = match name {
        "valley-orbit" => ("valley-orbit", Mode::Orbit, 1_450_000.0, 0.0),
        "valley-aircraft" => ("valley-aircraft", Mode::Flight, 3500.0, 0.74),
        "valley-low" => ("valley-low", Mode::Flight, 295.0, 1.00),
        "valley-ground" => ("valley-ground", Mode::Ground, 1.68, 1.28),
        "valley-flythrough" => ("valley-flythrough", Mode::Flight, 295.0, 1.04),
        "valley-walk" => ("valley-walk", Mode::Ground, 1.68, 1.28),
        "valley-mouth" => ("valley-mouth", Mode::Flight, 1250.0, 0.13),
        "valley-shore" => ("valley-shore", Mode::Ground, 1.68, 1.49),
        "sparse-orbit" => ("sparse-orbit", Mode::Orbit, 1_450_000.0, 0.0),
        "sparse-aircraft" => ("sparse-aircraft", Mode::Flight, 3000.0, 0.72),
        "sparse-low" => ("sparse-low", Mode::Flight, 420.0, 0.94),
        "sparse-ground" => ("sparse-ground", Mode::Ground, 1.68, 1.28),
        _ => return false,
    };
    let sparse = name.starts_with("sparse-");
    let (latitude, longitude, floor_latitude, floor_longitude, bearing): (f64, f64, f64, f64, f64) =
        if sparse {
            (
                -59.7640321469,
                173.9722773935,
                -59.7620041244,
                173.9752414515,
                2.2053,
            )
        } else {
            (
                0.0406805692,
                46.0090535093,
                0.0409942033,
                46.0090268795,
                1.4861,
            )
        };
    let center = direction(latitude, longitude);
    let floor = direction(floor_latitude, floor_longitude);
    let (east, north) = crate::camera::tangent(center);
    let downstream = bearing.sin() * east + bearing.cos() * north;
    let offset = |p: DVec3, metres: f64| (p + downstream * (metres / PLANET_RADIUS_M)).normalize();
    let location = match name {
        "valley-aircraft" | "sparse-aircraft" => offset(center, -2800.0),
        "valley-low" | "valley-flythrough" | "sparse-low" => offset(floor, -400.0),
        "valley-ground" | "valley-walk" | "sparse-ground" => floor,
        "valley-mouth" => direction(0.0193837825, 46.3284389749),
        "valley-shore" => direction(0.020459034, 46.328531044),
        _ => center,
    };
    let heading = if name == "valley-shore" {
        1.30
    } else if mode == Mode::Ground {
        bearing + 0.18
    } else {
        bearing
    };
    fixture.name = name;
    fixture.seed = if sparse { 60821 } else { 31742 };
    fixture.year = 45_000_000;
    fixture.pose = Pose {
        direction: location,
        mode,
        clearance,
        heading,
        tilt,
    };
    fixture.sun = (0.66 * center - 0.24 * east + 0.71 * north).normalize();
    if name == "valley-flythrough" {
        fixture.end = Some(offset(floor, 1250.0));
    } else if name == "valley-walk" {
        fixture.end = Some(offset(floor, 19.2));
        fixture.return_trip = true;
    }
    true
}

fn direction(latitude: f64, longitude: f64) -> DVec3 {
    let (sin_lat, cos_lat) = latitude.to_radians().sin_cos();
    let (sin_lon, cos_lon) = longitude.to_radians().sin_cos();
    DVec3::new(cos_lat * cos_lon, cos_lat * sin_lon, sin_lat)
}
