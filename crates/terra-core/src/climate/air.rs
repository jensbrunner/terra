//! Seasonal atmosphere diagnosis and moisture transport.
//!
//! For each season [`Atmosphere::solve`] derives pressure from temperature,
//! latitude and elevation; a Hadley-like meridional circulation, mid-latitude
//! westerlies and polar easterlies; Coriolis deflection and surface drag; and
//! pressure-gradient winds. It then diagnoses convergence, storm-track and
//! orographic lift, converts lift/convergence into condensation, and transports
//! vapour along the wind. Precipitation is scaled so evaporated water equals
//! rainfall (mass conservation), with a fixed grid-relative anomaly field adding
//! synoptic variation in [`Atmosphere::weather`].
//!
//! Weather mode blends adjacent seasons and adds a moving 96-step anomaly
//! rotation; rain falls in a `0.38`-interval window. Units are °C, mm per
//! season or interval, m/s and hPa.
//!
//! Handbook: `docs/03-simulation-core.md` §6.

use std::f64::consts::TAU;

use glam::DQuat;

use crate::{PLANET_RADIUS_M, terrain::value_noise};

use super::{
    DAY_SECONDS, Grid, SEASON_SECONDS, SEASONS, STEPS_PER_SEASON, STEPS_PER_YEAR, SeasonBoundary,
    WEATHER_SECONDS, frozen_fraction, heat::Heat, sea_ice, solar_season,
};

const TRANSPORT_SECONDS: f64 = WEATHER_SECONDS / 6.0;

/// Diagnosed seasonal atmosphere for one season.
#[derive(Clone, Debug)]
pub(super) struct Season {
    /// Seasonal mean temperature, °C.
    pub temperature_c: Vec<f64>,
    /// Precipitation accumulated over the season, mm.
    pub precipitation_mm: Vec<f64>,
    /// Potential evaporation over the season, mm.
    pub potential_mm: Vec<f64>,
    /// Precipitable vapour, mm water equivalent.
    pub vapor_mm: Vec<f64>,
    /// Eastward wind component, m/s.
    pub east: Vec<f64>,
    /// Northward wind component, m/s.
    pub north: Vec<f64>,
    /// Surface pressure, hPa.
    pub pressure_hpa: Vec<f64>,
    /// Fraction of advected vapour condensed per transport step.
    condensation: Vec<f64>,
    transport: Transport,
}

/// Heat solve, diagnosed seasons and synoptic anomaly field.
pub(super) struct Atmosphere {
    heat: Heat,
    /// Four diagnosed seasons, in calendar order.
    pub seasons: [Season; SEASONS],
    /// Land elevation including lakes and grounded ice, metres.
    pub elevation_m: Vec<f64>,
    smooth_elevation: Vec<f64>,
    anomaly: Vec<f64>,
}

/// Surface inputs for the atmosphere solve.
pub(super) struct Surface<'a> {
    /// Bed height in metres relative to sea datum; negative is ocean.
    pub bed: &'a [f64],
    /// Grounded ice storage in mm.
    pub ice: &'a [f64],
    /// Tree cover fraction in `[0, 1]`.
    pub trees: &'a [f64],
    /// Grass cover fraction in `[0, 1]`.
    pub grass: &'a [f64],
}

impl Atmosphere {
    /// Build the heat solver and a deterministic synoptic anomaly field from `seed`.
    pub fn new(grid: &Grid, seed: i32) -> Self {
        let count = grid.area.len();
        let anomaly = grid
            .position
            .iter()
            .map(|&p| {
                let salt = (seed as u32).wrapping_add(951);
                (value_noise(p * (283.0 / 20.0), salt)
                    + 0.5 * value_noise(p * (566.0 / 20.0), salt.wrapping_add(997))
                    + 0.25 * value_noise(p * (1132.0 / 20.0), salt.wrapping_add(1994)))
                    / 1.75
            })
            .collect();
        Self {
            heat: Heat::new(grid),
            elevation_m: vec![0.0; count],
            smooth_elevation: vec![0.0; count],
            anomaly,
            seasons: std::array::from_fn(|_| Season {
                temperature_c: vec![0.0; count],
                precipitation_mm: vec![0.0; count],
                potential_mm: vec![0.0; count],
                vapor_mm: vec![0.0; count],
                east: vec![0.0; count],
                north: vec![0.0; count],
                pressure_hpa: vec![0.0; count],
                condensation: vec![0.0; count],
                transport: Transport::new(grid),
            }),
        }
    }

    /// Solve heat and diagnose the four seasons.
    ///
    /// `reuse_thermal` skips the heat solve and reuses temperatures when only
    /// moisture/albedo changed. Seasons run in parallel when the grid has at
    /// least 10,000 cells; each season owns its buffers, so the result is
    /// independent of scheduling.
    pub fn solve(
        &mut self,
        grid: &Grid,
        surface: Surface,
        boundary: &[SeasonBoundary; SEASONS],
        carbon_ppm: f64,
        reuse_thermal: bool,
    ) {
        if !reuse_thermal {
            for (i, &bed) in surface.bed.iter().enumerate() {
                self.elevation_m[i] = if bed < 0.0 {
                    0.0
                } else {
                    let lake_depth =
                        boundary.iter().map(|s| s.lake_depth_m[i]).sum::<f64>() / SEASONS as f64;
                    bed + lake_depth.max(surface.ice[i] / 900.0)
                };
            }
            for (i, out) in self.smooth_elevation.iter_mut().enumerate() {
                *out = 0.50 * self.elevation_m[i]
                    + grid.neighbor[3 * i..3 * i + 3]
                        .iter()
                        .map(|&j| self.elevation_m[j])
                        .sum::<f64>()
                        / 6.0;
            }
            self.heat.solve(
                grid,
                surface.bed,
                &self.elevation_m,
                boundary,
                carbon_ppm,
                self.seasons
                    .each_mut()
                    .map(|s| s.temperature_c.as_mut_slice()),
            );
        }

        let work = |index: usize, season: &mut Season| {
            let prior = &boundary[index];
            if !reuse_thermal {
                season.diagnose(
                    grid,
                    &surface,
                    &self.elevation_m,
                    &self.smooth_elevation,
                    index,
                );
            }
            for (i, &t) in season.temperature_c.iter().enumerate() {
                season.vapor_mm[i] = 0.60 * saturation_mm(t);
                if !reuse_thermal {
                    let energy = self.heat.solar[i][index] * 0.014 + t.max(0.0) * 0.038;
                    let wet = surface.bed[i] < 0.0 || prior.lake_depth_m[i] > 0.0;
                    let cover = if wet {
                        1.0
                    } else {
                        0.68 + 0.31 * surface.trees[i] + 0.16 * surface.grass[i]
                    };
                    let exposed = if surface.bed[i] < 0.0 {
                        1.0
                    } else {
                        (-surface.ice[i] / 2500.0).exp() * (1.0 - 0.86 * frozen_fraction(t))
                    };
                    season.potential_mm[i] =
                        energy * cover * exposed * SEASON_SECONDS / DAY_SECONDS;
                }
            }
            season.transport.cycle(
                grid,
                Forcing {
                    bed: surface.bed,
                    temperature: &season.temperature_c,
                    potential: &season.potential_mm,
                    condensation: &season.condensation,
                    land_source: &prior.evaporation_mm,
                    source_seconds: SEASON_SECONDS,
                },
                18,
                &mut season.vapor_mm,
                &mut season.precipitation_mm,
            );
            let mut rain = 0.0;
            let mut source = 0.0;
            for (i, area) in grid.area.iter().enumerate() {
                let ocean_evap =
                    season.transport.ocean_evaporation[i] * f64::from(STEPS_PER_SEASON);
                source += area * (ocean_evap + prior.evaporation_mm[i]);
                rain += area * season.precipitation_mm[i];
            }
            let scale = if rain > 0.0 { source / rain } else { 0.0 };
            for rain in &mut season.precipitation_mm {
                *rain *= scale;
            }
        };
        // A season owns its buffers, and all seasons join before their water stores are updated.
        let seasons = &mut self.seasons;
        if grid.area.len() >= 10_000 {
            std::thread::scope(|scope| {
                for (index, season) in seasons.iter_mut().enumerate() {
                    let work = &work;
                    scope.spawn(move || work(index, season));
                }
            });
        } else {
            for (index, season) in seasons.iter_mut().enumerate() {
                work(index, season);
            }
        }
    }

    /// Build one weather episode for a weather-interval index.
    ///
    /// Blends the two enclosing seasonal temperatures, adds a moving synoptic
    /// anomaly field from the seeded noise, and runs a short moisture-transport
    /// spin-up starting from `vapor_mm` and land evaporation. `interval` is the
    /// count of elapsed weather intervals since year zero.
    pub fn weather(
        &mut self,
        grid: &Grid,
        bed: &[f64],
        interval: u128,
        vapor_mm: &[f64],
        land_source: &[f64],
    ) -> Weather {
        let fraction =
            ((interval % u128::from(STEPS_PER_YEAR)) as f64 + 0.5) / f64::from(STEPS_PER_SEASON);
        let phase = fraction - 0.5;
        let previous = phase.floor() as i32;
        let blend = phase - f64::from(previous);
        let earlier = previous.rem_euclid(SEASONS as i32) as usize;
        let later = (earlier + 1) % SEASONS;
        let angle = ((interval % 96) as f64 + 0.5) / 96.0 * TAU;
        let rotation = DQuat::from_rotation_z(angle);
        let count = grid.area.len();
        let mut weather = Weather {
            temperature_c: Vec::with_capacity(count),
            start_seconds: Vec::with_capacity(count),
            rain_mm: vec![0.0; count],
            vapor_mm: vapor_mm.to_vec(),
            pressure_offset: Vec::with_capacity(count),
        };
        for (i, &p) in grid.position.iter().enumerate() {
            let field = self.anomaly[grid.mesh.locate(rotation * p).unwrap().0];
            let early = self.seasons[earlier].temperature_c[i];
            let late = self.seasons[later].temperature_c[i];
            weather
                .temperature_c
                .push(early + blend * (late - early) + 5.0 * field);
            weather
                .start_seconds
                .push((0.28 + 0.38 * field).clamp(0.03, 0.61) * WEATHER_SECONDS);
            weather.pressure_offset.push(-16.0 * field);
        }
        let season = &mut self.seasons[fraction as usize];
        season.transport.cycle(
            grid,
            Forcing {
                bed,
                temperature: &weather.temperature_c,
                potential: &season.potential_mm,
                condensation: &season.condensation,
                land_source,
                source_seconds: WEATHER_SECONDS,
            },
            0,
            &mut weather.vapor_mm,
            &mut weather.rain_mm,
        );
        weather
    }
}

impl Season {
    fn diagnose(
        &mut self,
        grid: &Grid,
        surface: &Surface,
        elevation: &[f64],
        smooth_elevation: &[f64],
        index: usize,
    ) {
        let tropical_center = 0.19 * solar_season((index as f64 + 0.35) * SEASON_SECONDS);
        for (i, p) in grid.position.iter().enumerate() {
            let reference = self.temperature_c[i] + 0.006 * elevation[i];
            self.pressure_hpa[i] = -0.8 * (reference - 29.0 + 41.0 * p.z.powi(2));
        }
        for (i, p) in grid.position.iter().enumerate() {
            let lat = p.z.clamp(-1.0, 1.0).asin();
            let relative = lat - tropical_center;
            let tropical = (-(relative / 0.40).powi(2)).exp();
            let drag = if surface.bed[i] < 0.0 {
                1.0
            } else {
                1.28 + 0.32 * surface.trees[i]
            };
            let rotation = 1.9 * p.z;
            let (px, py) = grid.gradient(&self.pressure_hpa, i);
            let (px, py) = (-1e6 * px, -1e6 * py);
            let damping = drag * drag + rotation * rotation;
            self.east[i] = ((14.0 * (2.0 * lat).sin().powi(2) - 5.8) * lat.cos() / drag
                + (drag * px + rotation * py) / damping)
                .clamp(-23.0, 23.0);
            self.north[i] = (-6.2 * (relative / 0.40).sin() * tropical
                + 2.3 * p.z * (-((lat.abs() - 0.72) / 0.43).powi(2)).exp()
                + (drag * py - rotation * px) / damping)
                .clamp(-19.0, 19.0);
        }
        for (i, p) in grid.position.iter().enumerate() {
            let lat = p.z.clamp(-1.0, 1.0).asin();
            let storm = (-((lat.abs() - 0.93) / 0.28).powi(2)).exp();
            let (dx, _) = grid.gradient(&self.east, i);
            let (_, dy) = grid.gradient(&self.north, i);
            let convergence =
                (-dx - dy + self.north[i] * p.z / (lat.cos().max(0.10) * PLANET_RADIUS_M)).max(0.0);
            let lift = if surface.bed[i] < 0.0 {
                0.0
            } else {
                let (dx, dy) = grid.gradient(smooth_elevation, i);
                (self.east[i] * dx + self.north[i] * dy).max(0.0)
            };
            let rainout = 0.045
                + 0.080 * storm
                + (convergence * TRANSPORT_SECONDS * 2.3).min(0.26)
                + (lift * TRANSPORT_SECONDS / 2700.0).min(0.8);
            self.condensation[i] = -(-rainout).exp_m1();
            self.pressure_hpa[i] += 1013.25 * (-elevation[i] / 8400.0).exp();
        }
        self.transport.set_wind(grid, &self.east, &self.north);
    }
}

/// One weather interval's instantaneous state.
pub(super) struct Weather {
    /// Instantaneous temperature, °C.
    pub temperature_c: Vec<f64>,
    /// Rain start offset inside the interval, seconds.
    pub start_seconds: Vec<f64>,
    /// Rain total for this interval, mm.
    pub rain_mm: Vec<f64>,
    /// Advected vapour at the end of the interval, mm.
    pub vapor_mm: Vec<f64>,
    /// Synoptic pressure offset, hPa.
    pub pressure_offset: Vec<f64>,
}
impl Weather {
    /// Length of the rain window inside one weather interval, seconds.
    pub const RAIN_SECONDS: f64 = 0.38 * WEATHER_SECONDS;
}

struct Forcing<'a> {
    bed: &'a [f64],
    temperature: &'a [f64],
    potential: &'a [f64],
    condensation: &'a [f64],
    land_source: &'a [f64],
    source_seconds: f64,
}

/// Semi-Lagrangian moisture transport on the interpolation stencil.
///
/// `cycle` runs `spinup + 6` six-hour advection steps, measures rain only after
/// the spin-up, and leaves the final vapour in-place. The `spinup` parameter is
/// 18 for seasonal means and 0 for a weather episode.
#[derive(Clone, Debug)]
struct Transport {
    offsets: Vec<usize>,
    targets: Vec<u32>,
    weights: Vec<f32>,
    inverse_area: Vec<f64>,
    eddy_exchange: Vec<f64>,
    water: Vec<f64>,
    incoming: Vec<f64>,
    inverse_saturation: Vec<f64>,
    condensation_mass: Vec<f64>,
    evaporation: Vec<f64>,
    ocean_evaporation: Vec<f64>,
}

impl Transport {
    fn new(grid: &Grid) -> Self {
        let count = grid.area.len();
        Self {
            offsets: vec![0; count + 1],
            targets: Vec::with_capacity(count * 8),
            weights: Vec::with_capacity(count * 8),
            inverse_area: grid.area.iter().map(|area| area.recip()).collect(),
            eddy_exchange: grid
                .conductance
                .iter()
                .enumerate()
                .map(|(i, &edge)| {
                    let a = grid.area[i / 3];
                    let b = grid.area[grid.neighbor[i]];
                    (56_000.0 * TRANSPORT_SECONDS * edge).min(0.16 * a.min(b)) / a
                })
                .collect(),
            water: vec![0.0; count],
            incoming: vec![0.0; count],
            inverse_saturation: vec![0.0; count],
            condensation_mass: vec![0.0; count],
            evaporation: vec![0.0; count],
            ocean_evaporation: vec![0.0; count],
        }
    }

    fn set_wind(&mut self, grid: &Grid, east: &[f64], north: &[f64]) {
        let travel_time = TRANSPORT_SECONDS / PLANET_RADIUS_M;
        self.targets.clear();
        self.weights.clear();
        let mut compact = Vec::<(u32, f64)>::with_capacity(19);
        for (i, &p) in grid.position.iter().enumerate() {
            self.offsets[i] = self.targets.len();
            let direction = p + (grid.east[i] * east[i] + grid.north[i] * north[i]) * travel_time;
            compact.clear();
            grid.mesh
                .visit_samples(direction, |target, weight| {
                    if let Some((_, combined)) =
                        compact.iter_mut().find(|(id, _)| *id == target as u32)
                    {
                        *combined += weight;
                    } else {
                        compact.push((target as u32, weight));
                    }
                })
                .unwrap();
            let mut largest = 0;
            for j in 1..compact.len() {
                if compact[j].1 > compact[largest].1 {
                    largest = j;
                }
            }
            let last = compact.len() - 1;
            compact.swap(largest, last);
            for &(id, weight) in &compact {
                self.targets.push(id);
                self.weights.push(weight as f32);
            }
        }
        self.offsets[grid.area.len()] = self.targets.len();
    }

    fn cycle(
        &mut self,
        grid: &Grid,
        f: Forcing,
        spinup: usize,
        vapor: &mut [f64],
        rain: &mut [f64],
    ) {
        rain.fill(0.0);
        self.ocean_evaporation.fill(0.0);
        for (i, &depth) in vapor.iter().enumerate() {
            self.water[i] = depth * grid.area[i];
            let saturation = saturation_mm(f.temperature[i]) * grid.area[i];
            self.inverse_saturation[i] = saturation.recip();
            self.condensation_mass[i] = 0.79 * saturation;
            self.evaporation[i] = if f.bed[i] < 0.0 {
                f.potential[i] * TRANSPORT_SECONDS / SEASON_SECONDS
                    * (1.0 - 0.90 * sea_ice(f.temperature[i]))
            } else {
                f.land_source[i] * TRANSPORT_SECONDS / f.source_seconds
            };
        }
        for step in 0..spinup + 6 {
            let measure = step >= spinup;
            self.incoming.fill(0.0);
            for (i, &water) in self.water.iter().enumerate() {
                let mut depth = self.evaporation[i];
                if f.bed[i] < 0.0 {
                    let relative_humidity = water * self.inverse_saturation[i];
                    depth *= ((1.0 - relative_humidity) / 0.40).clamp(0.0, 1.8);
                    if measure {
                        self.ocean_evaporation[i] += depth;
                    }
                }
                let available = water + depth * grid.area[i];
                let mut remainder = available;
                let last = self.offsets[i + 1] - 1;
                for j in self.offsets[i]..last {
                    let amount = available * f64::from(self.weights[j]);
                    self.incoming[self.targets[j] as usize] += amount;
                    remainder -= amount;
                }
                self.incoming[self.targets[last] as usize] += remainder;
            }
            for (incoming, area) in self.incoming.iter_mut().zip(&self.inverse_area) {
                *incoming *= area;
            }
            for (i, rain) in rain.iter_mut().enumerate() {
                let amount = mix(grid, &self.eddy_exchange, &self.incoming, i) * grid.area[i];
                let background = amount * f.condensation[i];
                let excess = (amount - background - self.condensation_mass[i]).max(0.0);
                let fallen = background + 0.66 * excess;
                self.water[i] = amount - fallen;
                if measure {
                    *rain += fallen * self.inverse_area[i];
                }
            }
        }
        for (i, out) in vapor.iter_mut().enumerate() {
            *out = self.water[i] * self.inverse_area[i];
            self.incoming[i] = mix(grid, &self.eddy_exchange, rain, i);
        }
        rain.copy_from_slice(&self.incoming);
    }
}

fn mix(grid: &Grid, exchange: &[f64], field: &[f64], tile: usize) -> f64 {
    let local = field[tile];
    let i = 3 * tile;
    local
        + exchange[i] * (field[grid.neighbor[i]] - local)
        + exchange[i + 1] * (field[grid.neighbor[i + 1]] - local)
        + exchange[i + 2] * (field[grid.neighbor[i + 2]] - local)
}

/// Saturation vapour capacity in mm of water at `t` °C.
///
/// Uses a 24 mm scale and a Magnus-style exponential; values below `-100 °C` are
/// clamped in the denominator so the function stays finite.
pub(super) fn saturation_mm(t: f64) -> f64 {
    24.0 * (17.27 * (t - 15.0) / (t.max(-100.0) + 237.3) * 0.94).exp()
}
