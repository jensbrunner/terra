//! Per-cell surface water, lakes and routing.
//!
//! [`Store`] holds mm water equivalent; [`SurfaceWater`] adds basin lakes from
//! the drainage graph and routes water downstream in `upstream_first` order. A
//! lake's volume maps to a level through its bed hypsometric curve, capped at the
//! basin spill; only water above capacity leaves at the outlet.
//!
//! [`SurfaceWater::advance`] applies rain/snow/melt over `seconds`, infiltrates,
//! fills soil/groundwater/channel buckets, evaporates, then routes groundwater
//! (60-day), channel (0.5-day) and lakes. Soil capacity is 175–250 mm depending
//! on infiltration (`250 × (0.6 + 0.4 × infiltration)`); field capacity is 48 %
//! of that. Grounded ice grows from snow above 1,400 mm and relaxes over 8,000
//! years.
//!
//! [`SurfaceWater::retained_m3`] and the climate snapshot are the water
//! conservation bookkeeping; drainage and overflow move water downstream rather
//! than deleting it.
//!
//! Handbook: `docs/03-simulation-core.md` §6.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::hydrology::Drainage;

use super::{DAY_SECONDS, Grid, ICE_RESPONSE_YEARS, YEAR_SECONDS, frozen_fraction};

const GROUND_TAU: f64 = 60.0 * DAY_SECONDS;
const CHANNEL_TAU: f64 = 0.5 * DAY_SECONDS;
const SOIL_TAU: f64 = 5.0 * DAY_SECONDS;

/// Per-cell water stores, all in mm water equivalent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Store {
    /// Plant-available soil water.
    pub soil_mm: f64,
    /// Seasonal snow on land.
    pub snow_mm: f64,
    /// Slow groundwater reservoir.
    pub groundwater_mm: f64,
    /// Fast channel storage.
    pub channel_mm: f64,
    /// Deep recharge waiting to enter groundwater.
    pub recharge_mm: f64,
    /// Local runoff produced during the last advance.
    pub runoff_mm: f64,
    /// Routed river discharge, m³/s (not mm).
    pub discharge_m3_s: f64,
    /// Rain applied during the last advance.
    pub precipitation_mm: f64,
    /// Evaporation removed during the last advance.
    pub evaporation_mm: f64,
    /// Drainage sent downstream during the last advance.
    pub drainage_mm: f64,
    /// Overflow sent downstream during the last advance.
    pub overflow_mm: f64,
}

/// Complete mutable surface-water state, serialized in checkpoints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct WaterState {
    /// One store per physical cell.
    pub stores: Vec<Store>,
    /// Volume in each basin lake, m³, indexed by `Drainage::basins` order.
    pub lake_m3: Vec<f64>,
}

/// One basin lake with its bed hypsometric curve and spill level.
struct Lake {
    /// Physical cell IDs in the basin.
    members: Vec<u32>,
    /// Sorted bed elevations of members, metres.
    bed_m: Vec<f64>,
    /// Cumulative elevation × area curve, m³.
    elevation_area: Vec<f64>,
    /// Cumulative flooded area at each sorted level, m².
    area: Vec<f64>,
    /// Volume threshold needed to reach each sorted level, m³.
    threshold_m3: Vec<f64>,
    /// Spill elevation, metres.
    spill_m: f64,
    /// Volume at the spill level, m³.
    capacity_m3: f64,
    /// Outlet cell where overflow leaves the basin.
    outlet: usize,
}

impl Lake {
    /// Water level in metres for a stored volume, capped at the spill.
    fn level(&self, volume_m3: f64) -> f64 {
        if volume_m3 <= 0.0 {
            return self.bed_m[0];
        }
        let flooded = self
            .threshold_m3
            .partition_point(|&edge| edge <= volume_m3)
            .max(1);
        ((volume_m3 + self.elevation_area[flooded]) / self.area[flooded]).min(self.spill_m)
    }
}

/// Water stores, basin lakes and routing for the current bed.
pub(super) struct SurfaceWater {
    /// Mutable stores and lake volumes.
    pub state: WaterState,
    /// Bed heights this water state was built for, metres relative to datum.
    bed_m: Arc<[f64]>,
    /// Drainage graph that defines receivers, basins and outlets.
    pub drainage: Arc<Drainage>,
    lakes: Vec<Lake>,
    lake_id: Vec<Option<usize>>,
    wet: Vec<bool>,
    level_m: Vec<f64>,
    infiltration: Vec<f64>,
    soil_capacity_mm: Vec<f64>,
    incoming_mm: Vec<f64>,
    lake_incoming_m3: Vec<f64>,
    /// Snow converted to grounded ice during the last advance, mm.
    pub ice_deposit_mm: Vec<f64>,
    /// Melt capacity left after melting snow, available to grounded ice, mm.
    pub excess_melt_mm: Vec<f64>,
}

impl SurfaceWater {
    /// Build stores and lakes from `bed_m`, using the shared drainage graph.
    pub fn new(grid: &Grid, bed_m: Arc<[f64]>) -> Self {
        let count = bed_m.len();
        let ocean: Vec<_> = bed_m.iter().map(|h| *h < 0.0).collect();
        let drainage = Arc::new(Drainage::build(&grid.mesh, &bed_m, &ocean).unwrap());
        let mut lake_id = vec![None; bed_m.len()];
        let lakes: Vec<_> = drainage
            .basins
            .iter()
            .enumerate()
            .map(|(id, basin)| {
                let mut sorted = basin.members.clone();
                sorted.sort_by(|&a, &b| bed_m[a as usize].total_cmp(&bed_m[b as usize]));
                let mut level = Vec::with_capacity(sorted.len());
                let mut area = vec![0.0];
                let mut elevation_area = vec![0.0];
                let mut threshold_m3 = Vec::with_capacity(sorted.len());
                let mut capacity_m3 = 0.0;
                for (j, &cell) in sorted.iter().enumerate() {
                    let i = cell as usize;
                    lake_id[i] = Some(id);
                    level.push(bed_m[i]);
                    threshold_m3.push(bed_m[i] * area[j] - elevation_area[j]);
                    area.push(area[j] + grid.area[i]);
                    elevation_area.push(elevation_area[j] + grid.area[i] * bed_m[i]);
                    capacity_m3 += (basin.spill_m - bed_m[i]).max(0.0) * grid.area[i];
                }
                Lake {
                    members: basin.members.clone(),
                    bed_m: level,
                    elevation_area,
                    area,
                    threshold_m3,
                    spill_m: basin.spill_m,
                    capacity_m3,
                    outlet: basin.outlet as usize,
                }
            })
            .collect();
        let infiltration: Vec<_> = (0..bed_m.len())
            .map(|i| {
                let (east, north) = grid.gradient(&bed_m, i);
                let slope = east.hypot(north);
                (1.0 - 0.65 * (slope / 0.0035).clamp(0.0, 1.0)).clamp(0.25, 1.0)
            })
            .collect();
        let soil_capacity_mm: Vec<_> = ocean
            .iter()
            .zip(&infiltration)
            .map(|(&ocean, &f)| if ocean { 1.0 } else { 250.0 * (0.6 + 0.4 * f) })
            .collect();
        let stores = ocean
            .iter()
            .zip(&soil_capacity_mm)
            .map(|(&ocean, &capacity)| Store {
                soil_mm: if ocean { 0.0 } else { 0.3 * capacity },
                ..Store::default()
            })
            .collect();
        let lake_count = lakes.len();
        let mut water = Self {
            state: WaterState {
                stores,
                lake_m3: vec![0.0; lake_count],
            },
            bed_m,
            drainage,
            lakes,
            lake_id,
            wet: vec![false; count],
            level_m: vec![0.0; lake_count],
            infiltration,
            soil_capacity_mm,
            incoming_mm: vec![0.0; count],
            lake_incoming_m3: vec![0.0; lake_count],
            ice_deposit_mm: vec![0.0; count],
            excess_melt_mm: vec![0.0; count],
        };
        water.refresh_lakes();
        water
    }

    /// Water retained by lakes and land stores, in m³.
    ///
    /// Excludes grounded ice and vapour, which the climate layer adds.
    pub fn retained_m3(&self, grid: &Grid) -> f64 {
        self.state.lake_m3.iter().sum::<f64>()
            + self
                .state
                .stores
                .iter()
                .zip(&grid.area)
                .map(|(s, area)| {
                    (s.soil_mm
                        + s.snow_mm
                        + s.groundwater_mm
                        + s.channel_mm
                        + s.recharge_mm
                        + s.runoff_mm)
                        * area
                        / 1000.0
                })
                .sum::<f64>()
    }

    /// Replace the mutable state and recompute lake levels.
    pub fn restore(&mut self, state: &WaterState) {
        self.state.clone_from(state);
        self.refresh_lakes();
    }

    /// Carry water stores across a bed change into a freshly built surface.
    ///
    /// Soil is capped at the new capacity, snow/groundwater/runoff carry over on
    /// cells that stay land, and channel water becomes runoff if the cell is now
    /// in a lake. Previous lake volumes are re-routed onto land members or the old
    /// outlet rather than silently dropped.
    pub fn remap(&mut self, grid: &Grid, previous: &Self) {
        for (i, new) in self.state.stores.iter_mut().enumerate() {
            let old = &previous.state.stores[i];
            new.soil_mm = 0.0;
            if self.bed_m[i] >= 0.0 && previous.bed_m[i] >= 0.0 {
                new.soil_mm = old.soil_mm.min(self.soil_capacity_mm[i]);
                new.snow_mm = old.snow_mm;
                new.groundwater_mm = old.groundwater_mm;
                new.recharge_mm = old.recharge_mm + old.soil_mm - new.soil_mm;
                new.runoff_mm = old.runoff_mm;
                if self.lake_id[i].is_none() {
                    new.channel_mm = old.channel_mm;
                } else {
                    new.runoff_mm += old.channel_mm;
                }
            }
        }
        for (id, lake) in previous.lakes.iter().enumerate() {
            let mut remaining = previous.state.lake_m3[id];
            if remaining <= 0.0 {
                continue;
            }
            let level = lake.level(remaining);
            for &tile in &lake.members {
                let i = tile as usize;
                let volume = remaining.min((level - previous.bed_m[i]).max(0.0) * grid.area[i]);
                if self.bed_m[i] >= 0.0 {
                    self.state.stores[i].runoff_mm += volume * 1000.0 / grid.area[i];
                }
                remaining -= volume;
            }
            if self.bed_m[lake.outlet] >= 0.0 {
                self.state.stores[lake.outlet].runoff_mm +=
                    remaining * 1000.0 / grid.area[lake.outlet];
            }
        }
    }

    /// Apply one forcing interval to stores, ice and routing.
    ///
    /// Land cells partition rain into snow and liquid water, melt snow/ice, then
    /// infiltrate into soil, groundwater and channel buckets; lake cells add to
    /// lake volume and evaporate from the lake surface. Ocean cells only record
    /// precipitation. Routing then moves water downstream, so mass is conserved.
    pub fn advance(&mut self, grid: &Grid, input: WaterForcing, ice: &mut [f64]) {
        let days = input.seconds / DAY_SECONDS;
        let drainage_decay = (-input.seconds / SOIL_TAU).exp();
        let ice_relaxation = -(-input.seconds / (ICE_RESPONSE_YEARS * YEAR_SECONDS)).exp_m1();
        for (i, ice) in ice.iter_mut().enumerate() {
            let store = &mut self.state.stores[i];
            store.precipitation_mm = input.rain_mm[i];
            store.drainage_mm = 0.0;
            store.overflow_mm = 0.0;
            store.evaporation_mm = 0.0;
            self.ice_deposit_mm[i] = 0.0;
            self.excess_melt_mm[i] = 0.0;
            if self.bed_m[i] < 0.0 {
                continue;
            }

            let temperature_c = input.temperature_c[i];
            let rain = input.rain_mm[i];
            let frozen = frozen_fraction(temperature_c);
            store.snow_mm += rain * frozen;
            let melt_capacity = temperature_c.max(0.0) * 3.2 * days;
            let melt = store.snow_mm.min(melt_capacity);
            store.snow_mm -= melt;
            let ice_deposit = (store.snow_mm - 1400.0).max(0.0);
            store.snow_mm -= ice_deposit;
            let excess_melt = (melt_capacity - melt).max(0.0);
            self.ice_deposit_mm[i] = ice_deposit;
            self.excess_melt_mm[i] = excess_melt;
            let ice_melt = (*ice).min(excess_melt + *ice * ice_relaxation);
            *ice += ice_deposit - ice_melt;
            let rain_melt = rain * (1.0 - frozen) + melt + ice_melt;
            let demand = input.evaporation_mm[i];
            if self.wet[i] {
                let lake = self.lake_id[i].unwrap();
                let area = grid.area[i];
                self.state.lake_m3[lake] += rain_melt * area / 1000.0;
                let depth = (self.lakes[lake].level(self.state.lake_m3[lake]) - self.bed_m[i])
                    .max(0.0)
                    * 1000.0;
                store.evaporation_mm = demand.min(depth);
                self.state.lake_m3[lake] -= store.evaporation_mm * area / 1000.0;
                continue;
            }

            let wet = if melt + ice_melt > 0.0 {
                input.seconds
            } else {
                input.rain_seconds
            };
            let infiltrated = rain_melt.min(10.0 * wet / 3600.0 * self.infiltration[i]);
            let roots = (demand - store.soil_mm - infiltrated)
                .max(0.0)
                .min(0.5 * days);
            let groundwater = roots.min(store.groundwater_mm);
            store.groundwater_mm -= groundwater;
            let bank = if self.drainage.upstream_land_cells[i] >= 12 {
                (roots - groundwater).min(store.channel_mm)
            } else {
                0.0
            };
            store.channel_mm -= bank;
            evolve_bucket(
                store,
                BucketInput {
                    infiltrated,
                    runoff: rain_melt - infiltrated,
                    capacity: self.soil_capacity_mm[i],
                    root_water: groundwater + bank,
                    demand,
                    seconds: input.seconds,
                    drainage_decay,
                },
            );
            store.recharge_mm += store.drainage_mm;
            store.runoff_mm += store.overflow_mm;
        }
        self.route(grid, input.seconds);
    }

    fn route(&mut self, grid: &Grid, dt: f64) {
        self.incoming_mm.fill(0.0);
        self.lake_incoming_m3.fill(0.0);
        let ground_x = dt / GROUND_TAU;
        let channel_x = dt / CHANNEL_TAU;
        let ground_response = -(-ground_x).exp_m1();
        let channel_response = -(-channel_x).exp_m1();
        for &tile in &self.drainage.upstream_first {
            let i = tile as usize;
            let area = grid.area[i];
            let store = &mut self.state.stores[i];
            let next_ground = store.groundwater_mm * (1.0 - ground_response)
                + store.recharge_mm * ground_response / ground_x;
            let supply = store.groundwater_mm + store.recharge_mm - next_ground
                + store.runoff_mm
                + self.incoming_mm[i];
            store.groundwater_mm = next_ground;
            store.recharge_mm = 0.0;
            store.runoff_mm = 0.0;
            let out = if let Some(id) = self.lake_id[i] {
                let lake = &self.lakes[id];
                self.lake_incoming_m3[id] += supply * area / 1000.0;
                if i != lake.outlet {
                    store.discharge_m3_s = 0.0;
                    continue;
                }
                let water = &mut self.state.lake_m3[id];
                *water += self.lake_incoming_m3[id];
                let out = (*water - lake.capacity_m3).max(0.0);
                *water -= out;
                out * 1000.0 / area
            } else if self.bed_m[i] < 0.0 {
                store.discharge_m3_s = supply * area / (1000.0 * dt);
                continue;
            } else {
                let total = store.channel_mm + supply;
                let next = store.channel_mm * (1.0 - channel_response)
                    + supply * channel_response / channel_x;
                store.channel_mm = next;
                (total - next).max(0.0)
            };
            store.discharge_m3_s = out * area / (1000.0 * dt);
            if let Some(target) = self.drainage.receiver[i] {
                let j = target as usize;
                self.incoming_mm[j] += out * area / grid.area[j];
            } else {
                store.channel_mm += out;
            }
        }
        self.refresh_lakes();
    }

    /// Rooting potential in `[0.75, 1]`, higher on gentle, infiltrating ground.
    pub fn rooting(&self, i: usize) -> f64 {
        0.75 + 0.25 * self.infiltration[i]
    }

    /// Lake depth at `i` in metres, or zero outside a lake.
    pub fn lake_depth_m(&self, i: usize) -> f64 {
        self.lake_id[i].map_or(0.0, |id| (self.level_m[id] - self.bed_m[i]).max(0.0))
    }

    /// Recompute each lake level and mark member cells below it as wet.
    fn refresh_lakes(&mut self) {
        for (id, lake) in self.lakes.iter().enumerate() {
            let level = lake.level(self.state.lake_m3[id]);
            self.level_m[id] = level;
            for &i in &lake.members {
                self.wet[i as usize] = self.bed_m[i as usize] < level;
            }
        }
    }
}

/// One water forcing interval applied by [`SurfaceWater::advance`].
pub(super) struct WaterForcing<'a> {
    /// Rain over the interval, mm.
    pub rain_mm: &'a [f64],
    /// Potential evaporation demand over the interval, mm.
    pub evaporation_mm: &'a [f64],
    /// Temperature over the interval, °C.
    pub temperature_c: &'a [f64],
    /// Interval length, seconds.
    pub seconds: f64,
    /// Length of the rain window inside the interval, seconds.
    pub rain_seconds: f64,
}

struct BucketInput {
    infiltrated: f64,
    runoff: f64,
    capacity: f64,
    root_water: f64,
    demand: f64,
    seconds: f64,
    drainage_decay: f64,
}

/// Evolve the soil bucket for one interval, producing drainage and overflow.
///
/// Water first fills soil to field capacity (48 % of capacity) without draining;
/// beyond that it drains with the 5-day soil timescale and spills any excess.
/// The piecewise solution keeps the store continuous when the interval crosses
/// field capacity.
fn evolve_bucket(s: &mut Store, input: BucketInput) {
    let BucketInput {
        infiltrated,
        runoff,
        capacity,
        root_water,
        demand,
        seconds,
        drainage_decay,
    } = input;
    s.overflow_mm = runoff;
    s.evaporation_mm = demand.min(s.soil_mm + infiltrated + root_water);
    let net = infiltrated + root_water - s.evaporation_mm;
    s.soil_mm = (s.soil_mm + net.min(0.0)).max(0.0);
    let water = net.max(0.0);
    let field_capacity = 0.48 * capacity;
    if water == 0.0 && s.soil_mm <= field_capacity {
        return;
    }
    let mut storage = s.soil_mm;
    let mut rate = water / seconds;
    let mut remaining = seconds;
    if storage < field_capacity {
        let to_field = (field_capacity - storage) / rate;
        if to_field >= remaining {
            s.soil_mm += water;
            return;
        }
        storage = field_capacity;
        remaining -= to_field;
        rate = (water - rate * to_field) / remaining;
    }
    let equilibrium = rate * SOIL_TAU;
    let excess = (storage - field_capacity).max(0.0);
    let cap_excess = capacity - field_capacity;
    if equilibrium > cap_excess {
        let ratio = (cap_excess - equilibrium) / (excess - equilibrium);
        if ratio > 0.0 && ratio <= 1.0 {
            let saturates = -SOIL_TAU * ratio.ln();
            if saturates < remaining {
                let before = equilibrium + (excess - equilibrium) * (-saturates / SOIL_TAU).exp();
                let stored_before = field_capacity + before.min(cap_excess);
                let drainage_before = storage + rate * saturates - stored_before;
                let after = remaining - saturates;
                s.overflow_mm += (rate - cap_excess / SOIL_TAU).max(0.0) * after;
                s.soil_mm = capacity;
                s.drainage_mm = drainage_before.max(0.0) + cap_excess / SOIL_TAU * after;
                return;
            }
        }
    }
    let decay = if remaining == seconds {
        drainage_decay
    } else {
        (-remaining / SOIL_TAU).exp()
    };
    let end_excess = equilibrium + (excess - equilibrium) * decay;
    s.soil_mm = field_capacity + cap_excess.min(end_excess.max(0.0));
    let spill = (end_excess - cap_excess).max(0.0);
    s.overflow_mm += spill;
    s.drainage_mm = (storage + rate * remaining - s.soil_mm - spill).max(0.0);
}
