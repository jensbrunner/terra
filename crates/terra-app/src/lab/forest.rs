//! Forest fixture family: one bench, three scales and a moving edge.
//!
//! All names share seed 31742 (unless `--seed` overrides), 45 Myr, frequency 35
//! and a fixed sun. The site is the Phase 08/10 shared-valley bench at
//! **0.0409942033° N, 46.0090268795° E**; `east`/`north` offsets are metres from
//! that bench and are converted to unit directions on the sphere. Orbit and
//! aircraft poses show aggregate canopy; 100 m and Ground resolve individual
//! crowns and stems. `forest-edge` follows a short route into the stand;
//! `forest-roundtrip` returns to its start after visiting 4.2 km.
//!
//! These constants mirror the frozen native fixtures in
//! `PLAN/results/08-FIXTURES.toml`; changing one invalidates the comparison
//! captures. See `PLAN/results/08-RESULTS.md` and `PLAN/results/10-RESULTS.md`.

use glam::DVec3;
use terra_core::PLANET_RADIUS_M;

use super::{Fixture, Mode, Pose};

/// Configure a forest fixture by name; returns `false` for names in other families.
///
/// The tuple is `(name, mode, clearance_m, east_m, north_m, heading_rad, tilt_rad)`.
/// Every call also pins the year, sun and pose, so a later override must happen
/// after this function (as the CLI overrides do in `Fixture::named`).
pub(super) fn configure(name: &str, fixture: &mut Fixture) -> bool {
    let (name, mode, clearance, e, n, heading, tilt) = match name {
        "forest-orbit" => ("forest-orbit", Mode::Orbit, 1_450_000.0, 0.0, 0.0, 0.0, 0.0),
        "forest-10km" => ("forest-10km", Mode::Flight, 10_000.0, 0.0, 0.0, 0.12, 0.0),
        "forest-1km" => ("forest-1km", Mode::Flight, 1000.0, 0.0, 0.0, 0.12, 0.0),
        "forest-100m" => ("forest-100m", Mode::Flight, 100.0, 0.0, 0.0, 0.12, 0.22),
        "forest-ground" => ("forest-ground", Mode::Ground, 1.68, 0.0, 5.0, 0.31, 1.49),
        "forest-edge" => ("forest-edge", Mode::Flight, 38.0, -37.0, 5.0, 0.3, 0.4),
        "forest-roundtrip" => (
            "forest-roundtrip",
            Mode::Flight,
            100.0,
            0.0,
            0.0,
            0.12,
            0.22,
        ),
        _ => return false,
    };
    let (s_lat, c_lat) = 0.0409942033_f64.to_radians().sin_cos();
    let (s_lon, c_lon) = 46.0090268795_f64.to_radians().sin_cos();
    let bench = DVec3::new(c_lat * c_lon, c_lat * s_lon, s_lat);
    let (east, north) = crate::camera::tangent(bench);
    let offset = |e: f64, n: f64| (bench + (e * east + n * north) / PLANET_RADIUS_M).normalize();
    fixture.name = name;
    fixture.year = 45_000_000;
    fixture.sun = DVec3::new(0.631570349127718, 0.3081995317301601, 0.7114295065176889);
    fixture.pose = Pose {
        direction: offset(e, n),
        mode,
        clearance,
        heading,
        tilt,
    };
    if name == "forest-edge" {
        fixture.end = Some(offset(44.0, 47.0));
    }
    if name == "forest-roundtrip" {
        fixture.end = Some(fixture.pose.direction);
        fixture.end_clearance = Some(4200.0);
        fixture.return_trip = true;
    }
    true
}
