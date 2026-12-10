//! Coarse energy-and-water climate on the physical mesh.
//!
//! The model resolves four seasons of 15 weather intervals each (60 per year):
//! `WEATHER_MILLIS = MILLIS_PER_YEAR / 60`, and a season is a quarter year. It is
//! not a general circulation model; it solves seasonal heat diffusion and
//! moisture transport on the icosphere, then stores per-cell water, snow, ice,
//! vegetation and carbon.
//!
//! [`Climate::advance_to`] has two fidelities:
//!
//! - [`Fidelity::Representative`] saves the water state at the start of a
//!   season, runs whole seasons only when the sampled season changes, and keeps
//!   long advances cheap.
//! - [`Fidelity::Weather`] clears that snapshot and steps every weather interval,
//!   updating stores and plant growth; every 20 years it re-settles the seasonal
//!   boundary while preserving the live surface.
//!
//! `settle` is the fixed-point loop coupling albedo, evaporation, lake depth,
//! vegetation and the heat solve (at most 6 initial / 4 later passes; it stops
//! early when residual `< 1.5 mm` and albedo change `< 0.003`).
//! [`Climate::evolve_slow`] handles ice (8,000-year response, 2.7 km cap and a
//! 40 % water cap), chemical weathering and CO₂ (`280 / weatherability`, clamp
//! `[0.07, 12]`). Vegetation grows trees over 25 years and retreats over 5;
//! grass responds in about 3 years.
//!
//! [`ClimateCell`] values are annual means (temperature, precipitation, runoff)
//! or instantaneous/representative values (weather, stores, ice, cover). The
//! landscape and UI consume this snapshot; see `docs/03-simulation-core.md` §6.
//!
//! Determinism: the only procedural input is the seeded synoptic anomaly field
//! built from `value_noise`; weather ordering and solver iteration are fixed.

mod air;
mod grid;
mod heat;
mod water;

use serde::{Deserialize, Serialize};
use std::{f64::consts::TAU, sync::Arc};

use crate::{
    hydrology::Drainage,
    mesh::{Icosphere, SURFACE_AREA_M2},
    time::{MILLIS_PER_YEAR, PlanetTime},
};

use air::{Atmosphere, Surface, Weather, saturation_mm};
use grid::Grid;
use water::{SurfaceWater, WaterForcing, WaterState};

const DAY_SECONDS: f64 = 86_400.0;
const YEAR_SECONDS: f64 = 365.0 * DAY_SECONDS;
const SEASONS: usize = 4;
const STEPS_PER_SEASON: u32 = 15;
const STEPS_PER_YEAR: u32 = SEASONS as u32 * STEPS_PER_SEASON;
const SEASON_SECONDS: f64 = YEAR_SECONDS / SEASONS as f64;
const WEATHER_SECONDS: f64 = YEAR_SECONDS / STEPS_PER_YEAR as f64;
const WEATHER_MILLIS: u64 = MILLIS_PER_YEAR / STEPS_PER_YEAR as u64;
const ICE_RESPONSE_YEARS: f64 = 8000.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SeasonBoundary {
    albedo: Vec<f64>,
    evaporation_mm: Vec<f64>,
    lake_depth_m: Vec<f64>,
}

impl SeasonBoundary {
    fn new(n: usize) -> Self {
        Self {
            albedo: vec![0.29; n],
            evaporation_mm: vec![0.0; n],
            lake_depth_m: vec![0.0; n],
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct ClimateBoundary {
    seasons: [SeasonBoundary; SEASONS],
    trees: Vec<f64>,
    grass: Vec<f64>,
    ice: Vec<f64>,
    carbon_ppm: f64,
}

impl ClimateBoundary {
    fn new(count: usize) -> Self {
        Self {
            seasons: std::array::from_fn(|_| SeasonBoundary::new(count)),
            trees: vec![0.0; count],
            grass: vec![0.0; count],
            ice: vec![0.0; count],
            carbon_ppm: 280.0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct RepresentativeWater {
    start_season: u128,
    water: WaterState,
}

/// Per-cell climate snapshot consumed by the landscape and UI.
///
/// Fields are either annual means or instantaneous/representative values; the
/// distinction is documented per field. Units are °C, mm, m, m/s, hPa and m³/s.
#[derive(Clone, Copy, Debug)]
pub struct ClimateCell {
    /// Annual mean 2 m temperature, °C (mean of four seasons).
    pub annual_temperature_c: f64,
    /// Annual precipitation, mm water equivalent (sum of four seasons).
    pub annual_precipitation_mm: f64,
    /// Annual runoff, mm/year (drainage plus lake overflow, accumulated by `settle`).
    pub annual_runoff_mm: f64,
    /// Instantaneous or representative temperature, °C.
    pub temperature_c: f64,
    /// Instantaneous rain rate, mm/hour; non-zero only inside the rain window.
    pub precipitation_mm_per_hour: f64,
    /// Relative humidity in `[0, 1]`, derived from vapour and saturation.
    pub relative_humidity: f64,
    /// Diagnostic cloud cover in `[0, 1]`.
    pub cloud_fraction: f64,
    /// Eastward wind component, m/s along the local east tangent.
    pub east_m_s: f64,
    /// Northward wind component, m/s along the local north tangent.
    pub north_m_s: f64,
    /// Surface pressure, hPa (seasonal plus weather offset).
    pub pressure_hpa: f64,
    /// Plant-available soil water, mm.
    pub soil_water_mm: f64,
    /// Seasonal snow on land, mm water equivalent.
    pub snow_mm: f64,
    /// Grounded ice thickness, metres (stored mm / 900).
    pub grounded_ice_m: f64,
    /// Sea-ice cover fraction in `[0, 1]` over ocean; zero on land.
    pub sea_ice_fraction: f64,
    /// Physical tree cover fraction in `[0, 1]`.
    pub tree_fraction: f64,
    /// Physical grass cover fraction in `[0, 1]`.
    pub grass_fraction: f64,
    /// Lake depth at this cell, metres; zero outside lakes.
    pub lake_depth_m: f64,
    /// Routed river discharge, m³/s.
    pub river_discharge_m3_s: f64,
}

/// Time resolution for `Climate::advance_to`.
///
/// Fidelity changes how often weather is sampled, not the physical state model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fidelity {
    /// Step every weather interval and snapshot instantaneous weather.
    #[default]
    Weather,
    /// Run seasonal means from the season-start water state; cheaper, but
    /// snapshots represent the season rather than a specific weather interval.
    Representative,
}

/// Private climate state owned by [`crate::simulation::Simulation`].
///
/// Holds the atmosphere, surface water, seasonal boundary, vegetation and carbon
/// state. Construct with [`Climate::new`], restore from a checkpoint, or advance
/// through [`Climate::advance_to`].
pub(crate) struct Climate {
    grid: Grid,
    atmosphere: Atmosphere,
    surface: SurfaceWater,
    bed: Arc<[f64]>,
    time: PlanetTime,
    completed_steps: u128,
    fidelity: Fidelity,
    boundary: ClimateBoundary,
    root_demand: Vec<f64>,
    root_supply: Vec<f64>,
    vapor: Vec<f64>,
    evaporation: Vec<f64>,
    ice: Vec<f64>,
    runoff: Vec<f64>,
    ice_balance: Vec<f64>,
    trees: Vec<f64>,
    grass: Vec<f64>,
    ordinary_years: f64,
    pub carbon_ppm: f64,
    residual_mm: f64,
    representative: Option<RepresentativeWater>,
    sampled_seasons: usize,
    cached_weather: Option<(u128, Weather)>,
}

impl Climate {
    /// Build climate on `mesh` and `bed`, settling 28 years of vegetation and
    /// seeding the seasonal weather state. Carbon starts at 280 ppm.
    pub fn new(mesh: Arc<Icosphere>, bed: Arc<[f64]>, seed: i32) -> Self {
        let grid = Grid::new(mesh);
        let count = bed.len();
        let mut climate = Self {
            atmosphere: Atmosphere::new(&grid, seed),
            surface: SurfaceWater::new(&grid, Arc::clone(&bed)),
            grid,
            bed,
            time: PlanetTime::default(),
            completed_steps: 0,
            fidelity: Fidelity::Weather,
            boundary: ClimateBoundary::new(count),
            root_demand: vec![0.0; count],
            root_supply: vec![0.0; count],
            vapor: vec![0.0; count],
            evaporation: vec![0.0; count],
            ice: vec![0.0; count],
            runoff: vec![0.0; count],
            ice_balance: vec![0.0; count],
            trees: vec![0.0; count],
            grass: vec![0.0; count],
            ordinary_years: 0.0,
            carbon_ppm: 280.0,
            residual_mm: 0.0,
            representative: None,
            sampled_seasons: 0,
            cached_weather: None,
        };
        climate.settle(true, 28.0);
        climate.seed_weather(SEASONS - 1);
        climate
    }

    /// Water retained outside the liquid ocean, in m³.
    ///
    /// Includes lake volume, soil/snow/groundwater/channel/recharge/runoff
    /// stores, grounded ice, vapour and the evaporation buffer. The simulation
    /// subtracts this from total water to get the ocean volume.
    pub fn retained_water_m3(&self) -> f64 {
        self.surface.retained_m3(&self.grid)
            + self
                .grid
                .area
                .iter()
                .enumerate()
                .map(|(i, area)| {
                    area * (self.ice[i] + self.vapor[i] + self.evaporation[i]) / 1000.0
                })
                .sum::<f64>()
    }

    /// Drainage graph for the current bed, shared with the landscape.
    pub fn drainage(&self) -> Arc<Drainage> {
        Arc::clone(&self.surface.drainage)
    }

    /// Per-cell runoff from the last settle, mm/year.
    pub fn runoff(&self) -> &[f64] {
        &self.runoff
    }

    fn solve_atmosphere(&mut self, reuse_thermal: bool) {
        self.cached_weather = None;
        self.atmosphere.solve(
            &self.grid,
            Surface {
                bed: &self.bed,
                ice: &self.boundary.ice,
                trees: &self.boundary.trees,
                grass: &self.boundary.grass,
            },
            &self.boundary.seasons,
            self.boundary.carbon_ppm,
            reuse_thermal,
        );
    }

    /// Advance climate to `target` at the requested fidelity.
    ///
    /// `Representative` re-runs whole seasons from the season-start water state
    /// whenever the sampled season changes; `Weather` steps every weather
    /// interval, evolves vegetation each simulated year and re-settles the
    /// seasonal boundary every 20 years without discarding the live surface.
    /// Time boundaries are integer weather and seasonal intervals.
    pub fn advance_to(&mut self, target: PlanetTime, fidelity: Fidelity) {
        let end = interval(target);
        match fidelity {
            Fidelity::Representative => {
                let base = self
                    .representative
                    .get_or_insert_with(|| RepresentativeWater {
                        start_season: interval(self.time) / u128::from(STEPS_PER_SEASON),
                        water: self.surface.state.clone(),
                    });
                let completed = end / u128::from(STEPS_PER_SEASON) - base.start_season;
                let phase = sampled_seasons(completed);
                if phase != self.sampled_seasons {
                    let start = (base.start_season % SEASONS as u128) as usize;
                    self.surface.restore(&base.water);
                    let mut modeled_ice = self.ice.clone();
                    for offset in 0..phase {
                        self.run_season((start + offset) % SEASONS, &mut modeled_ice);
                    }
                    self.seed_weather((start + phase + SEASONS - 1) % SEASONS);
                    self.sampled_seasons = phase;
                    self.root_supply.fill(0.0);
                    self.root_demand.fill(0.0);
                }
                let partial_interval = !target.millis_of_year().is_multiple_of(WEATHER_MILLIS);
                self.completed_steps = self.completed_steps.max(end + u128::from(partial_interval));
            }
            Fidelity::Weather => {
                self.representative = None;
                self.sampled_seasons = 0;
                while self.completed_steps < end {
                    self.apply_weather();
                    self.completed_steps += 1;
                    if self
                        .completed_steps
                        .is_multiple_of(u128::from(STEPS_PER_YEAR))
                    {
                        self.evolve_vegetation(1.0);
                        if (self.completed_steps / u128::from(STEPS_PER_YEAR)).is_multiple_of(20) {
                            let live = self.surface.state.clone();
                            self.settle(false, 0.0);
                            self.surface.restore(&live);
                        }
                    }
                }
            }
        }
        self.fidelity = fidelity;
        self.time = target;
    }

    fn episode(&mut self, index: u128) -> &Weather {
        if self
            .cached_weather
            .as_ref()
            .is_none_or(|(cached, _)| *cached != index)
        {
            let weather = self.atmosphere.weather(
                &self.grid,
                &self.bed,
                index,
                &self.vapor,
                &self.evaporation,
            );
            self.cached_weather = Some((index, weather));
        }
        &self.cached_weather.as_ref().unwrap().1
    }

    fn apply_weather(&mut self) {
        let index = self.completed_steps;
        self.episode(index);
        let (_, weather) = self.cached_weather.take().unwrap();
        let season = &self.atmosphere.seasons[season_index(index)];
        let demand: Vec<_> = season
            .potential_mm
            .iter()
            .map(|x| x / f64::from(STEPS_PER_SEASON))
            .collect();
        self.vapor.copy_from_slice(&weather.vapor_mm);
        self.surface.advance(
            &self.grid,
            WaterForcing {
                rain_mm: &weather.rain_mm,
                evaporation_mm: &demand,
                temperature_c: &weather.temperature_c,
                seconds: WEATHER_SECONDS,
                rain_seconds: Weather::RAIN_SECONDS,
            },
            &mut self.ice,
        );
        for (i, store) in self.surface.state.stores.iter().enumerate() {
            self.evaporation[i] = store.evaporation_mm;
        }
        add_root_water(
            &self.bed,
            &self.surface,
            &weather.temperature_c,
            &demand,
            &mut self.root_demand,
            &mut self.root_supply,
        );
        self.ordinary_years += 1.0 / f64::from(STEPS_PER_YEAR);
    }

    /// Apply slow climate processes over one geological step.
    ///
    /// Grounded ice relaxes toward `ice_balance × 8,000 years` with an 8,000-year
    /// response and a 2.7 km cap, then total grounded ice is capped at 40 % of
    /// `water_m3`. Chemical weathering drives CO₂ toward `280 / weatherability`
    /// (clamped to `[0.07, 12]`) with a `years × weatherability / 3 Myr` response.
    pub fn evolve_slow(&mut self, years: f64, water_m3: f64) {
        let remaining = (years - self.ordinary_years).max(0.0);
        self.ordinary_years = 0.0;
        let response = -(-remaining / ICE_RESPONSE_YEARS).exp_m1();
        let mut grounded_volume = 0.0;
        let mut weathering = 0.0;
        for (i, &bed) in self.bed.iter().enumerate() {
            if bed < 0.0 {
                continue;
            }
            let area = self.grid.area[i];
            let equilibrium = (self.ice_balance[i] * ICE_RESPONSE_YEARS).clamp(0.0, 2_700_000.0);
            self.ice[i] += (equilibrium - self.ice[i]) * response;
            grounded_volume += area * self.ice[i] / 1000.0;
            let temperature = self
                .atmosphere
                .seasons
                .iter()
                .map(|s| s.temperature_c[i])
                .sum::<f64>()
                / SEASONS as f64;
            weathering += area / SURFACE_AREA_M2
                * self.runoff[i]
                * ((temperature - 15.0) / 24.0).clamp(-5.0, 3.0).exp()
                * (1.0 - grounded_ice(self.ice[i]));
        }
        let limit = water_m3 * 0.40;
        if grounded_volume > limit {
            for ice in &mut self.ice {
                *ice *= limit / grounded_volume;
            }
        }
        let weatherability = (weathering / 145.0).clamp(0.07, 12.0);
        let equilibrium = 280.0 / weatherability;
        self.carbon_ppm +=
            (equilibrium - self.carbon_ppm) * -(-years * weatherability / 3e6).exp_m1();
    }

    /// Remove grounded ice from cells that have become ocean.
    ///
    /// Returns `true` if any ice was removed; the caller then re-solves sea level
    /// because calving returns that water to the ocean.
    pub fn calve_flooded_ice(&mut self, bed: &[f64]) -> bool {
        let mut calved = false;
        for (ice, &height) in self.ice.iter_mut().zip(bed) {
            if height < 0.0 && *ice > 0.0 {
                *ice = 0.0;
                calved = true;
            }
        }
        calved
    }

    /// Adopt a new bed after a geological step.
    ///
    /// Rebuilds lakes and drainage, remaps water stores, clears land cover on
    /// drowned cells and resets coastal boundary values, then settles and seeds
    /// weather. Fidelity resets to `Representative` because the boundary cache
    /// no longer matches the old geography.
    pub fn update_geography(&mut self, bed: Arc<[f64]>, time: PlanetTime, years: f64) {
        let mut surface = SurfaceWater::new(&self.grid, Arc::clone(&bed));
        surface.remap(&self.grid, &self.surface);
        self.surface = surface;
        for (i, &height) in bed.iter().enumerate() {
            if height < 0.0 {
                self.trees[i] = 0.0;
                self.grass[i] = 0.0;
            }
            if (height < 0.0) != (self.bed[i] < 0.0) {
                for season in &mut self.boundary.seasons {
                    season.albedo[i] = 0.29;
                    season.evaporation_mm[i] = 0.0;
                    season.lake_depth_m[i] = 0.0;
                }
            }
        }
        self.bed = bed;
        self.settle(false, years);
        self.seed_weather(SEASONS - 1);
        self.completed_steps = interval(time);
        self.representative = None;
        self.sampled_seasons = 0;
        self.fidelity = Fidelity::Representative;
        self.time = time;
    }

    fn seed_weather(&mut self, season: usize) {
        self.vapor
            .copy_from_slice(&self.atmosphere.seasons[season].vapor_mm);
        for (i, store) in self.surface.state.stores.iter().enumerate() {
            self.evaporation[i] = store.evaporation_mm / f64::from(STEPS_PER_SEASON);
        }
        self.cached_weather = None;
    }

    fn run_season(&mut self, index: usize, modeled_ice: &mut [f64]) {
        let season = &self.atmosphere.seasons[index];
        self.surface.advance(
            &self.grid,
            WaterForcing {
                rain_mm: &season.precipitation_mm,
                evaporation_mm: &season.potential_mm,
                temperature_c: &season.temperature_c,
                seconds: SEASON_SECONDS,
                rain_seconds: Weather::RAIN_SECONDS * f64::from(STEPS_PER_SEASON),
            },
            modeled_ice,
        );
    }

    /// Fixed-point settle of the seasonal boundary.
    ///
    /// Runs up to `limit` passes (6 initial, 4 later); each pass solves the
    /// atmosphere, runs the four seasons, updates albedo/evaporation/lake depth
    /// and optionally establishes vegetation. Stops early when the water residual
    /// is below 1.5 mm and albedo change below 0.003. `reuse_thermal` skips the
    /// expensive heat solve when only moisture is still adjusting.
    fn settle(&mut self, initial: bool, years_for_plants: f64) {
        let limit = if initial { 6 } else { 4 };
        let mut reuse_thermal = false;
        let live_demand = self.root_demand.clone();
        let live_supply = self.root_supply.clone();
        for pass in 0..limit {
            self.boundary.trees.copy_from_slice(&self.trees);
            self.boundary.grass.copy_from_slice(&self.grass);
            self.boundary.ice.copy_from_slice(&self.ice);
            self.boundary.carbon_ppm = self.carbon_ppm;
            self.solve_atmosphere(reuse_thermal);
            let mut updated = self.boundary.clone();
            let mut modeled_ice = self.ice.clone();
            let before = self.surface.retained_m3(&self.grid);
            let start_snow: Vec<_> = self
                .surface
                .state
                .stores
                .iter()
                .map(|s| s.snow_mm)
                .collect();
            let (mut residual, mut albedo_change) = (0.0, 0.0);
            let establish_plants = pass == 0 && years_for_plants > 0.0;
            if establish_plants {
                self.root_demand.fill(0.0);
                self.root_supply.fill(0.0);
            }
            self.runoff.fill(0.0);
            self.ice_balance.fill(0.0);
            for index in 0..SEASONS {
                self.run_season(index, &mut modeled_ice);
                let season = &self.atmosphere.seasons[index];
                if establish_plants {
                    add_root_water(
                        &self.bed,
                        &self.surface,
                        &season.temperature_c,
                        &season.potential_mm,
                        &mut self.root_demand,
                        &mut self.root_supply,
                    );
                }
                let previous = &self.boundary.seasons[index];
                let next = &mut updated.seasons[index];
                for (i, &bed) in self.bed.iter().enumerate() {
                    let store = self.surface.state.stores[i];
                    let lake_depth = self.surface.lake_depth_m(i);
                    let temperature = season.temperature_c[i];
                    next.lake_depth_m[i] = lake_depth;
                    next.evaporation_mm[i] = store.evaporation_mm;
                    next.albedo[i] = if bed < 0.0 {
                        0.275 + 0.17 * sea_ice(temperature)
                    } else if lake_depth > 0.0 {
                        0.278 + 0.18 * frozen_fraction(temperature)
                    } else {
                        let ice = grounded_ice(self.boundary.ice[i]);
                        let exposed = 1.0 - ice;
                        let canopy = exposed.min(self.boundary.trees[i]);
                        let herbs = (exposed - canopy).min(self.boundary.grass[i]);
                        let bare = exposed - canopy - herbs;
                        let base = 0.325 * bare + 0.245 * canopy + 0.287 * herbs;
                        let snow = if exposed > 0.0 {
                            -(-store.snow_mm / 24.0).exp_m1() * (1.0 - 0.55 * canopy / exposed)
                        } else {
                            0.0
                        };
                        base * (1.0 - snow) + 0.51 * (ice + exposed * snow)
                    };
                    let area = self.grid.area[i] / SURFACE_AREA_M2;
                    residual += area * (next.evaporation_mm[i] - previous.evaporation_mm[i]).abs();
                    albedo_change +=
                        area * (next.albedo[i] - previous.albedo[i]).abs() / SEASONS as f64;
                    self.runoff[i] += store.drainage_mm + store.overflow_mm;
                    self.ice_balance[i] +=
                        self.surface.ice_deposit_mm[i] - self.surface.excess_melt_mm[i];
                }
            }
            for ((balance, store), start) in self
                .ice_balance
                .iter_mut()
                .zip(&self.surface.state.stores)
                .zip(start_snow)
            {
                *balance += store.snow_mm - start;
            }
            let drift_mm =
                (self.surface.retained_m3(&self.grid) - before).abs() * 1000.0 / SURFACE_AREA_M2;
            self.residual_mm = residual.max(drift_mm);
            if establish_plants {
                self.evolve_vegetation(years_for_plants);
                self.root_demand.copy_from_slice(&live_demand);
                self.root_supply.copy_from_slice(&live_supply);
            }
            if pass + 1 == limit || (pass >= 1 && self.residual_mm < 1.5 && albedo_change < 0.003) {
                break;
            }
            reuse_thermal = albedo_change < 0.003 && (pass > 0 || years_for_plants == 0.0);
            if reuse_thermal {
                for (next, old) in updated.seasons.iter_mut().zip(&self.boundary.seasons) {
                    next.albedo.copy_from_slice(&old.albedo);
                    next.lake_depth_m.copy_from_slice(&old.lake_depth_m);
                }
            }
            self.boundary = updated;
        }
    }

    /// Update physical tree/grass cover from climate and rooting potential.
    ///
    /// Trees grow with a 25-year response and retreat with a 5-year response;
    /// grass responds in about 3 years and is limited to the exposed non-tree
    /// fraction. Warmth, winter minimum, root-zone wetness, lake/ice exposure and
    /// soil/slope rooting all gate the target. Clears root supply/demand after use.
    fn evolve_vegetation(&mut self, years: f64) {
        let fast_forest = -(-years / 5.0).exp_m1();
        let slow_forest = -(-years / 25.0).exp_m1();
        let grass_response = -(-years / 3.0).exp_m1();
        for (i, &bed) in self.bed.iter().enumerate() {
            if bed < 0.0 {
                continue;
            }
            let mut winter = f64::INFINITY;
            let mut degree_days = 0.0;
            for season in &self.atmosphere.seasons {
                let t = season.temperature_c[i];
                winter = winter.min(t);
                degree_days += (t - 4.0).max(0.0) * SEASON_SECONDS / DAY_SECONDS;
            }
            let wetness = if self.root_demand[i] > 0.0 {
                self.root_supply[i] / self.root_demand[i]
            } else {
                0.0
            };
            let exposed = if self.surface.lake_depth_m(i) > 0.0 {
                0.0
            } else {
                1.0 - grounded_ice(self.ice[i])
            };
            let roots = self.surface.rooting(i);
            let warmth = smoothstep(degree_days, 230.0, 1400.0) * smoothstep(winter, -43.0, -22.0);
            let target = 0.95 * warmth * smoothstep(wetness, 0.10, 0.72) * roots * exposed;
            let response = if target > self.trees[i] {
                slow_forest
            } else {
                fast_forest
            };
            self.trees[i] += (target - self.trees[i]) * response;
            self.trees[i] = self.trees[i].min(exposed);
            let herbs = exposed - self.trees[i];
            let grass = herbs
                * smoothstep(degree_days, 0.0, 520.0)
                * smoothstep(wetness, 0.055, 0.42)
                * roots;
            self.grass[i] =
                (self.grass[i] + (grass - self.grass[i]) * grass_response).clamp(0.0, herbs);
        }
        self.root_supply.fill(0.0);
        self.root_demand.fill(0.0);
    }

    /// Build the per-cell snapshot for the current time and fidelity.
    ///
    /// Annual means come from the four solved seasons. In `Weather` mode the
    /// current weather episode supplies instantaneous temperature, rain window
    /// and pressure offset; in `Representative` mode seasonal values are used.
    /// Takes `&mut self` because it may generate and cache a weather episode.
    pub fn snapshot(&mut self) -> Vec<ClimateCell> {
        let index = interval(self.time);
        let offset = (self.time.millis_of_year() % WEATHER_MILLIS) as f64 / 1000.0;
        let use_weather = self.fidelity == Fidelity::Weather;
        if use_weather {
            self.episode(index);
        }
        let weather = if use_weather {
            self.cached_weather.as_ref().map(|(_, weather)| weather)
        } else {
            None
        };
        let season = &self.atmosphere.seasons[season_index(index)];
        self.bed
            .iter()
            .enumerate()
            .map(|(i, &bed)| {
                let annual_temperature_c = self
                    .atmosphere
                    .seasons
                    .iter()
                    .map(|s| s.temperature_c[i])
                    .sum::<f64>()
                    / SEASONS as f64;
                let annual_precipitation_mm = self
                    .atmosphere
                    .seasons
                    .iter()
                    .map(|s| s.precipitation_mm[i])
                    .sum();
                let temperature_c = weather.map_or(season.temperature_c[i], |w| w.temperature_c[i]);
                let vapor = weather.map_or(season.vapor_mm[i], |w| w.vapor_mm[i]);
                let humidity = (vapor / saturation_mm(temperature_c)).clamp(0.0, 1.0);
                let rain = weather.map_or(
                    season.precipitation_mm[i] / f64::from(STEPS_PER_SEASON),
                    |w| w.rain_mm[i],
                );
                let precip_rate =
                    weather.map_or(season.precipitation_mm[i] * 3600.0 / SEASON_SECONDS, |w| {
                        let start = w.start_seconds[i];
                        if offset >= start && offset < start + Weather::RAIN_SECONDS {
                            rain * 3600.0 / Weather::RAIN_SECONDS
                        } else {
                            0.0
                        }
                    });
                let store = self.surface.state.stores[i];
                ClimateCell {
                    annual_temperature_c,
                    annual_precipitation_mm,
                    annual_runoff_mm: self.runoff[i],
                    temperature_c,
                    precipitation_mm_per_hour: precip_rate,
                    relative_humidity: humidity,
                    cloud_fraction: (0.70 * humidity * humidity + 0.019 * rain).clamp(0.0, 1.0),
                    east_m_s: season.east[i],
                    north_m_s: season.north[i],
                    pressure_hpa: season.pressure_hpa[i]
                        + weather.map_or(0.0, |w| w.pressure_offset[i]),
                    soil_water_mm: store.soil_mm,
                    snow_mm: store.snow_mm,
                    grounded_ice_m: self.ice[i] / 900.0,
                    sea_ice_fraction: if bed < 0.0 {
                        sea_ice(temperature_c)
                    } else {
                        0.0
                    },
                    tree_fraction: self.trees[i],
                    grass_fraction: self.grass[i],
                    lake_depth_m: self.surface.lake_depth_m(i),
                    river_discharge_m3_s: store.discharge_m3_s,
                }
            })
            .collect()
    }
}

fn add_root_water(
    bed: &[f64],
    water: &SurfaceWater,
    t: &[f64],
    demand: &[f64],
    root_demand: &mut [f64],
    root_supply: &mut [f64],
) {
    for (i, &height) in bed.iter().enumerate() {
        if height >= 0.0 && t[i] > 3.0 && water.lake_depth_m(i) <= 0.0 {
            root_demand[i] += demand[i];
            root_supply[i] += water.state.stores[i].evaporation_mm;
        }
    }
}

fn sampled_seasons(completed: u128) -> usize {
    if completed == 0 {
        0
    } else {
        ((completed - 1) % SEASONS as u128 + 1) as usize
    }
}

fn interval(time: PlanetTime) -> u128 {
    time.elapsed_millis() / u128::from(WEATHER_MILLIS)
}

fn season_index(interval: u128) -> usize {
    ((interval / u128::from(STEPS_PER_SEASON)) % SEASONS as u128) as usize
}

fn solar_season(seconds: f64) -> f64 {
    (TAU * (seconds / YEAR_SECONDS - 79.0 / 365.0)).sin()
}

fn frozen_fraction(temperature_c: f64) -> f64 {
    (0.5 - temperature_c / 4.0).clamp(0.0, 1.0)
}

fn sea_ice(temperature_c: f64) -> f64 {
    ((-1.8 - temperature_c) / 10.0).clamp(0.0, 1.0)
}

fn grounded_ice(ice_mm: f64) -> f64 {
    -(-ice_mm / 2500.0).exp_m1()
}

fn smoothstep(value: f64, low: f64, high: f64) -> f64 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Serialized climate state; field order and types are part of checkpoint v1.
#[derive(Serialize, Deserialize)]
pub(crate) struct ClimateCheckpoint {
    completed_steps: u128,
    fidelity: Fidelity,
    boundary: ClimateBoundary,
    root_demand: Vec<f64>,
    root_supply: Vec<f64>,
    vapor: Vec<f64>,
    evaporation: Vec<f64>,
    ice: Vec<f64>,
    runoff: Vec<f64>,
    ice_balance: Vec<f64>,
    trees: Vec<f64>,
    grass: Vec<f64>,
    ordinary_years: f64,
    carbon_ppm: f64,
    residual_mm: f64,
    water: WaterState,
    representative: Option<RepresentativeWater>,
}

impl Climate {
    /// Capture the complete mutable climate state for a checkpoint.
    pub fn checkpoint(&self) -> ClimateCheckpoint {
        ClimateCheckpoint {
            completed_steps: self.completed_steps,
            fidelity: self.fidelity,
            boundary: self.boundary.clone(),
            root_demand: self.root_demand.clone(),
            root_supply: self.root_supply.clone(),
            vapor: self.vapor.clone(),
            evaporation: self.evaporation.clone(),
            ice: self.ice.clone(),
            runoff: self.runoff.clone(),
            ice_balance: self.ice_balance.clone(),
            trees: self.trees.clone(),
            grass: self.grass.clone(),
            ordinary_years: self.ordinary_years,
            carbon_ppm: self.carbon_ppm,
            residual_mm: self.residual_mm,
            water: self.surface.state.clone(),
            representative: self.representative.clone(),
        }
    }

    /// Restore a climate state and validate array lengths, finiteness and bounds.
    ///
    /// Returns `None` for non-finite fields, negative stores, invalid carbon,
    /// inconsistent completed steps or mismatched water/lake state. The
    /// atmosphere is re-solved before the restored climate is returned.
    pub fn restore(
        mesh: Arc<Icosphere>,
        bed: Arc<[f64]>,
        seed: i32,
        time: PlanetTime,
        c: ClimateCheckpoint,
    ) -> Option<Self> {
        let n = bed.len();
        let check = |field: &[f64]| field.len() == n && field.iter().all(|x| x.is_finite());
        if ![
            &c.root_demand,
            &c.root_supply,
            &c.vapor,
            &c.evaporation,
            &c.ice,
            &c.runoff,
            &c.ice_balance,
            &c.trees,
            &c.grass,
            &c.boundary.trees,
            &c.boundary.grass,
            &c.boundary.ice,
        ]
        .into_iter()
        .all(|field| check(field))
            || !c
                .boundary
                .seasons
                .iter()
                .all(|s| check(&s.albedo) && check(&s.evaporation_mm) && check(&s.lake_depth_m))
            || !(0.0..=100_000.0).contains(&c.carbon_ppm)
            || c.carbon_ppm == 0.0
            || !(0.0..=100_000.0).contains(&c.boundary.carbon_ppm)
            || c.boundary.carbon_ppm == 0.0
            || c.completed_steps < interval(time)
            || c.completed_steps > interval(time) + 1
            || !c.ordinary_years.is_finite()
            || c.ordinary_years < 0.0
            || !c.residual_mm.is_finite()
            || c.residual_mm < 0.0
        {
            return None;
        }
        let grid = Grid::new(mesh);
        let mut surface = SurfaceWater::new(&grid, Arc::clone(&bed));
        let lake_count = surface.state.lake_m3.len();
        let water_lengths = |state: &WaterState| {
            state.stores.len() == n
                && state.lake_m3.len() == lake_count
                && state.lake_m3.iter().all(|&v| v.is_finite() && v >= 0.0)
                && state.stores.iter().all(|s| {
                    [
                        s.soil_mm,
                        s.snow_mm,
                        s.groundwater_mm,
                        s.channel_mm,
                        s.recharge_mm,
                        s.runoff_mm,
                        s.discharge_m3_s,
                        s.precipitation_mm,
                        s.evaporation_mm,
                        s.drainage_mm,
                        s.overflow_mm,
                    ]
                    .into_iter()
                    .all(|v| v.is_finite() && v >= -1e-9)
                })
        };
        let season = interval(time) / u128::from(STEPS_PER_SEASON);
        if !water_lengths(&c.water)
            || c.representative
                .as_ref()
                .is_some_and(|base| base.start_season > season || !water_lengths(&base.water))
        {
            return None;
        }
        surface.restore(&c.water);
        let sampled_seasons = c
            .representative
            .as_ref()
            .map_or(0, |base| sampled_seasons(season - base.start_season));
        let mut climate = Self {
            atmosphere: Atmosphere::new(&grid, seed),
            surface,
            grid,
            bed,
            time,
            completed_steps: c.completed_steps,
            fidelity: c.fidelity,
            boundary: c.boundary,
            root_demand: c.root_demand,
            root_supply: c.root_supply,
            vapor: c.vapor,
            evaporation: c.evaporation,
            ice: c.ice,
            runoff: c.runoff,
            ice_balance: c.ice_balance,
            trees: c.trees,
            grass: c.grass,
            ordinary_years: c.ordinary_years,
            carbon_ppm: c.carbon_ppm,
            residual_mm: c.residual_mm,
            representative: c.representative,
            sampled_seasons,
            cached_weather: None,
        };
        climate.solve_atmosphere(false);
        Some(climate)
    }
}
