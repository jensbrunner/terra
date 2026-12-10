//! Plate tectonics, crust material and the sea-level datum.
//!
//! The globe's cells are only a view. Authoritative material lives in
//! plate-local `Plate` arrays of `Column` values, and each world cell samples
//! the strongest covering plate. This split lets plates rotate, overlap, rift
//! and accrete without moving mass between cells by accident.
//!
//! [`Tectonics::step`] runs, in order:
//!
//! 1. increment the tick and `move_plates` (mantle forcing, memory, boundary
//!    torque);
//! 2. `project` and `consume_overlaps` (stronger crust takes over weak crust);
//! 3. `fill_gaps` (new oceanic crust), prune empty plates, `refresh_view`;
//! 4. `deform` (relief/root relaxation, arcs, sediment and crust spreading);
//! 5. every ~8 Myr `accrete_fragments`, every ~4 Myr `try_rift`, then refresh;
//! 6. every ~2 Myr return the erosion interval in years.
//!
//! `dt` is the mesh's geological step (0.390625 Myr at frequency 35), so the
//! schedules are rounded tick counts, not exact million-year timers. Heights are
//! metres and ages are Myr since world generation (negative means inherited
//! before year zero). [`Tectonics::heights`] returns bed heights relative to the
//! sea datum solved from the requested liquid-ocean volume; sea level is a
//! derived datum, never stored as material.
//!
//! Conservation: `transfer` moves buoyant volume between columns and the
//! reference test asserts total buoyant volume is unchanged by a step. Ownership
//! ties are broken by plate ID; the plate/column layout and the `Random` draw
//! order are legacy parity contracts.
//!
//! Handbook: `docs/03-simulation-core.md` §4.

mod crust;
mod processes;

use std::{
    f64::consts::{PI, TAU},
    sync::Arc,
};

use glam::{DQuat, DVec3};

use crate::{
    PLANET_RADIUS_M,
    mesh::{Icosphere, SURFACE_AREA_M2},
    random::Random,
    terrain::InitialTerrain,
};

use crust::{Column, Plate, transfer};

/// Relative motion across a plate boundary, classified by `contacts`.
///
/// Classification projects the relative angular velocity on the edge axis; the
/// strongest incident boundary wins per cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Boundary {
    /// Cell interior, or no relative motion beyond the threshold.
    #[default]
    Interior,
    /// Plates separating; new crust fills the gap.
    Spreading,
    /// At least one side oceanic; the weaker/colder plate sinks.
    Subduction,
    /// Both sides continental and closing; crust resists.
    Collision,
    /// Neither closing nor opening beyond the threshold.
    Transform,
}

/// Per-world-cell crust diagnostics for rendering and landscape conditioning.
#[derive(Clone, Copy, Debug)]
pub struct Geology {
    /// Owning plate ID (stable within a world).
    pub plate_id: u32,
    /// Strongest boundary type incident on this cell.
    pub boundary: Boundary,
    /// Continental material fraction in `[0, 1]`.
    pub continental_fraction: f64,
    /// Crust thickness in metres (buoyant material plus oceanic crust).
    pub thickness_m: f64,
    /// Age in Myr of the relevant continental or oceanic material.
    pub crust_age_myr: f64,
    /// Plate surface speed in cm/year.
    pub speed_cm_per_year: f64,
    /// Motion bearing in degrees clockwise from north (`0` = north).
    pub heading_degrees: f64,
}

#[derive(Default)]
struct Mechanics {
    cell_area: f64,
    ocean_age_myr: f64,
    center: DVec3,
    minimum_dot: f64,
    torque: DVec3,
}

#[derive(Clone, Copy)]
struct Footprint {
    plate: usize,
    source: usize,
}

#[derive(Clone, Copy)]
struct Edge {
    outward: DVec3,
    axis: DVec3,
    load: f64,
    width: f64,
}

/// Mutable plate-local material and the derived per-cell view.
///
/// Construct with [`Tectonics::new`] or restore from a checkpoint. The mesh is
/// shared with the simulation; plates own the columns, and `view` maps every
/// world cell to a `(plate, local cell)` pair.
pub struct Tectonics {
    mesh: Arc<Icosphere>,
    seed: i32,
    plates: Vec<Plate>,
    next_plate_id: u32,
    tick: u64,
    view: Vec<Footprint>,
    covered: Vec<bool>,
    priority: Vec<f64>,
    mechanics: Vec<Mechanics>,
    edges: Vec<[Edge; 3]>,
    boundary: Vec<Boundary>,
    boundary_strength: Vec<f64>,
    vertical_m: Vec<f64>,
    uplift_m_per_myr: Vec<f64>,
    sea_level_m: f64,
    ocean_volume_m3: f64,
    max_cell_chord: f64,
    crust_queue: Vec<u32>,
    visited: Vec<u32>,
    visit: u32,
}

impl Tectonics {
    /// Build the initial plate set from generated terrain.
    ///
    /// Chooses up to 11 well-separated nuclei and assigns every cell to the
    /// nearest nucleus; the initial ocean volume is the volume below datum zero.
    ///
    /// # Panics
    ///
    /// Panics if the terrain arrays do not match the mesh cell count.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    /// use terra_core::mesh::Icosphere;
    /// use terra_core::tectonics::Tectonics;
    /// use terra_core::terrain::{InitialTerrain, TerrainSettings};
    ///
    /// let mesh = Arc::new(Icosphere::new(1).unwrap());
    /// let terrain =
    ///     InitialTerrain::generate(&mesh, 31742, TerrainSettings::default()).unwrap();
    /// let mut tectonics = Tectonics::new(mesh, 31742, terrain);
    /// let ocean = tectonics.ocean_volume_m3();
    /// assert_eq!(tectonics.heights(ocean).len(), 20);
    /// ```
    pub fn new(mesh: Arc<Icosphere>, seed: i32, terrain: InitialTerrain) -> Self {
        let count = mesh.cells().len();
        assert_eq!(terrain.height_m.len(), count);
        assert_eq!(terrain.continental_fraction.len(), count);
        let plates = initialize_plates(&mesh, seed, terrain);
        let next_plate_id = 1 + plates.iter().map(|plate| plate.id).max().unwrap();
        let mut state = Self::from_columns(
            mesh,
            seed,
            GeologyCheckpoint {
                plates,
                next_plate_id,
                tick: 0,
                sea_level_m: 0.0,
                ocean_volume_m3: 0.0,
            },
        );
        state.ocean_volume_m3 = state
            .bed_elevations()
            .iter()
            .zip(state.mesh.cells())
            .map(|(&bed, cell)| (-bed).max(0.0) * cell.area_m2)
            .sum();
        state
    }

    fn from_columns(mesh: Arc<Icosphere>, seed: i32, checkpoint: GeologyCheckpoint) -> Self {
        let count = mesh.cells().len();
        let mean_spacing = (4.0 * PI / count as f64).sqrt();
        let GeologyCheckpoint {
            plates,
            tick,
            next_plate_id,
            sea_level_m,
            ocean_volume_m3,
        } = checkpoint;
        let mut max_cell_chord: f64 = 0.0;
        let edges = mesh
            .cells()
            .iter()
            .map(|cell| {
                std::array::from_fn(|i| {
                    let first = mesh.vertices()[cell.corners[i] as usize];
                    let second = mesh.vertices()[cell.corners[(i + 1) % 3] as usize];
                    max_cell_chord = max_cell_chord.max((cell.center - first).length());
                    let cross = first.cross(second);
                    let across =
                        mesh.cells()[cell.edge_neighbors()[i] as usize].center - cell.center;
                    let outward =
                        cross.normalize() * if cross.dot(across) > 0.0 { 1.0 } else { -1.0 };
                    let axis = (first + second).normalize().cross(outward);
                    Edge {
                        outward,
                        axis,
                        load: cross.length().atan2(first.dot(second)) / mean_spacing,
                        width: across.length(),
                    }
                })
            })
            .collect();
        let mut state = Self {
            mesh,
            seed,
            plates,
            next_plate_id,
            tick,
            edges,
            view: vec![
                Footprint {
                    plate: 0,
                    source: 0
                };
                count
            ],
            covered: vec![false; count],
            priority: vec![0.0; count],
            mechanics: Vec::new(),
            boundary: vec![Boundary::Interior; count],
            boundary_strength: vec![0.0; count],
            vertical_m: vec![0.0; count],
            uplift_m_per_myr: vec![0.0; count],
            sea_level_m,
            ocean_volume_m3,
            max_cell_chord,
            crust_queue: Vec::with_capacity(count),
            visited: vec![0; count],
            visit: 0,
        };
        state.refresh_view();
        state
    }

    /// Year of the next geological step: `(tick + 1) × step years`.
    pub fn next_step_year(&self) -> u64 {
        (self.tick + 1) * self.mesh.geological_step_years()
    }

    /// Number of geological steps completed since world generation.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Current sea datum as an absolute radius offset in metres.
    pub fn sea_level_m(&self) -> f64 {
        self.sea_level_m
    }

    /// Liquid ocean volume used by the last sea-level solve, in m³.
    pub fn ocean_volume_m3(&self) -> f64 {
        self.ocean_volume_m3
    }

    fn dt_myr(&self) -> f64 {
        self.mesh.geological_step_years() as f64 / 1e6
    }

    fn year_myr(&self) -> f64 {
        self.tick as f64 * self.dt_myr()
    }

    fn center(&self, cell: usize) -> DVec3 {
        self.mesh.cells()[cell].center
    }

    fn tile_at(&self, direction: DVec3) -> usize {
        self.mesh.locate(direction).expect("unit plate direction").0
    }

    fn refresh_view(&mut self) {
        self.project();
        self.contacts();
    }

    /// Advance one tectonic step and return the scheduled erosion interval in years.
    ///
    /// The order is deliberate: motion, projection, overlap consumption and gap
    /// filling settle ownership; `deform` then relaxes the resulting columns and
    /// `contacts` (inside `refresh_view`) recomputes boundary effects. Accretion
    /// and rifting run on rounded tick counts for roughly 8 and 4 Myr periods.
    ///
    /// Returns `Some(years)` on an erosion tick (roughly every 2 Myr), otherwise
    /// `None`. The caller passes those years to [`Tectonics::erode`].
    pub fn step(&mut self) -> Option<u64> {
        self.tick += 1;
        self.move_plates();
        self.project();
        self.consume_overlaps();
        self.fill_gaps();
        self.prune_empty_plates();
        self.refresh_view();
        self.deform();
        if self
            .tick
            .is_multiple_of((8.0 / self.dt_myr()).round() as u64)
        {
            self.accrete_fragments();
        }
        if self
            .tick
            .is_multiple_of((4.0 / self.dt_myr()).round() as u64)
        {
            self.try_rift();
        }
        self.prune_empty_plates();
        self.refresh_view();
        let erosion_steps = (2.0 / self.dt_myr()).round() as u64;
        self.tick
            .is_multiple_of(erosion_steps)
            .then(|| erosion_steps * self.mesh.geological_step_years())
    }

    fn prune_empty_plates(&mut self) {
        self.plates
            .retain(|plate| plate.columns.iter().any(Option::is_some));
    }

    fn summarize(&self, plate: &Plate) -> Mechanics {
        let myr = self.year_myr();
        let mut total_area = 0.0;
        let mut ocean_age = 0.0;
        let mut ocean_area = 0.0;
        let mut center = DVec3::ZERO;
        let mean_area_m2 = SURFACE_AREA_M2 / self.view.len() as f64;
        for (column, cell) in plate.columns.iter().zip(self.mesh.cells()) {
            let Some(column) = column else { continue };
            let area = cell.area_m2 / mean_area_m2;
            total_area += area;
            center += cell.center * area;
            if !column.is_continental() {
                ocean_area += area;
                ocean_age += (myr - column.ocean_formed_myr).min(180.0) * area;
            }
        }
        let direction = if center.length() > 1e-8 {
            center.normalize()
        } else {
            DVec3::Z
        };
        let minimum_dot = if total_area > 0.0 {
            plate
                .columns
                .iter()
                .zip(self.mesh.cells())
                .filter(|(column, _)| column.is_some())
                .map(|(_, cell)| cell.center.dot(direction))
                .fold(1.0, f64::min)
                - self.max_cell_chord
                - 1e-10
        } else {
            -1.0
        };
        Mechanics {
            cell_area: total_area,
            ocean_age_myr: ocean_age / ocean_area.max(1e-8),
            center: plate.rotation * direction,
            minimum_dot,
            torque: DVec3::ZERO,
        }
    }

    /// Blend inherited mantle forcing, plate memory and boundary torque.
    ///
    /// Forcing period is 230–630 Myr; inherited motion decays over 34 Myr;
    /// boundary torque scales with plate area. The area-weighted world-frame
    /// drift is removed, speed is capped at 0.014 rad/Myr, and the rotation is
    /// advanced by `omega × dt`.
    fn move_plates(&mut self) {
        let myr = self.year_myr();
        let dt = self.dt_myr();
        let targets: Vec<_> = self
            .plates
            .iter()
            .zip(&self.mechanics)
            .map(|(plate, stats)| {
                let forcing = mantle(self.seed, plate.id, myr);
                let inherited = (-(myr - plate.born_myr).max(0.0) / 34.0).exp() * 0.86;
                forcing * (1.0 - inherited)
                    + plate.omega * inherited
                    + stats.torque * (0.32 / stats.cell_area.max(12.0).sqrt())
            })
            .collect();
        let world_area = self
            .mechanics
            .iter()
            .map(|stats| stats.cell_area)
            .sum::<f64>();
        let frame = targets
            .iter()
            .zip(&self.mechanics)
            .map(|(&target, stats)| target * (stats.cell_area / world_area))
            .sum::<DVec3>();
        let response = -(-dt / 14.0).exp_m1();
        for (plate, target) in self.plates.iter_mut().zip(targets) {
            let updated = plate.omega + (target - frame - plate.omega) * response;
            plate.omega = updated * (0.014 / updated.length().max(1e-12)).min(1.0);
            plate.rotation =
                (DQuat::from_scaled_axis(plate.omega * dt) * plate.rotation).normalize();
        }
    }

    /// Ownership score for a plate's column covering one world cell.
    ///
    /// `2 × continental_fraction + 2 if continental + 0.85 × (1 - ocean_age/180)
    /// + 0.07 × ln(1 + normalized_area) + plate_id × 1e-7`. The plate-ID term only
    /// breaks ties deterministically; higher scores win in `project`.
    fn strength(&self, index: usize, column: Column) -> f64 {
        let stats = &self.mechanics[index];
        2.0 * column.continental_fraction()
            + if column.is_continental() { 2.0 } else { 0.0 }
            + 0.85 * (1.0 - stats.ocean_age_myr / 180.0)
            + 0.07 * (1.0 + stats.cell_area).ln()
            + f64::from(self.plates[index].id) * 1e-7
    }

    /// Recompute world-cell ownership from the plate columns.
    ///
    /// For each plate, inverse-rotate every world cell into the plate frame,
    /// sample that plate's column and keep the highest `strength`. Cells not
    /// covered by any plate borrow a neighbouring display column by edge-first
    /// BFS without creating material, so the visible world stays complete while
    /// material remains plate-local.
    fn project(&mut self) {
        self.mechanics = self
            .plates
            .iter()
            .map(|plate| self.summarize(plate))
            .collect();
        self.covered.fill(false);
        self.priority.fill(f64::NEG_INFINITY);
        for (index, plate) in self.plates.iter().enumerate() {
            let shape = &self.mechanics[index];
            let inverse = plate.rotation.conjugate();
            for (i, cell) in self.mesh.cells().iter().enumerate() {
                let point = cell.center;
                if shape.minimum_dot > -1.0 && point.dot(shape.center) < shape.minimum_dot {
                    continue;
                }
                let source = self.tile_at(inverse * point);
                let Some(column) = plate.columns[source] else {
                    continue;
                };
                let score = self.strength(index, column);
                if score > self.priority[i] {
                    self.priority[i] = score;
                    self.view[i] = Footprint {
                        plate: index,
                        source,
                    };
                    self.covered[i] = true;
                }
            }
        }

        // Missing world samples borrow a display column without creating material.
        let mut queue: Vec<_> = self
            .covered
            .iter()
            .enumerate()
            .filter(|(_, has_crust)| **has_crust)
            .map(|(i, _)| i)
            .collect();
        assert!(!queue.is_empty(), "the planet must have crust");
        for i in 0..self.view.len() {
            if !self.covered[i] {
                self.view[i].plate = usize::MAX;
            }
        }
        let mut head = 0;
        while head < queue.len() {
            let i = queue[head];
            head += 1;
            for &next in self.mesh.cells()[i].edge_neighbors() {
                let j = next as usize;
                if self.view[j].plate == usize::MAX {
                    self.view[j] = self.view[i];
                    queue.push(j);
                }
            }
        }
    }

    fn support(&self, index: usize, world_direction: DVec3) -> f64 {
        let plate = &self.plates[index];
        self.mesh
            .interpolate(plate.rotation.conjugate() * world_direction, |i| {
                f64::from(plate.columns[i].is_some() as u8)
            })
            .unwrap()
    }

    fn column(&self, world_cell: usize) -> Column {
        let spot = self.view[world_cell];
        self.plates[spot.plate].columns[spot.source].unwrap()
    }

    fn bed_elevations(&self) -> Vec<f64> {
        let myr = self.year_myr();
        self.mesh
            .cells()
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let spot = self.view[i];
                let plate = &self.plates[spot.plate];
                let fallback = plate.columns[spot.source].unwrap().elevation_m(myr);
                if self.tick == 0 {
                    return fallback;
                }
                let height = if self.covered[i] {
                    self.mesh
                        .interpolate(plate.rotation.conjugate() * cell.center, |i| {
                            plate.columns[i].map_or(fallback, |column| column.elevation_m(myr))
                        })
                        .unwrap()
                } else {
                    fallback
                };
                height + self.vertical_m[i]
            })
            .collect()
    }

    /// Recompute the sea datum from the requested liquid ocean inventory.
    ///
    /// Clamps negative volumes to zero, solves the spherical-cap datum whose
    /// capacity matches `ocean_volume_m3`, and returns bed heights in metres
    /// relative to that datum. The simulation passes total water minus retained
    /// lake, ice and vapour water so the liquid inventory is conserved.
    pub fn heights(&mut self, ocean_volume_m3: f64) -> Vec<f64> {
        self.ocean_volume_m3 = ocean_volume_m3.max(0.0);
        let mut bed_m = self.bed_elevations();
        self.sea_level_m = water_level(&self.mesh, &bed_m, self.ocean_volume_m3);
        for height in &mut bed_m {
            *height -= self.sea_level_m;
        }
        bed_m
    }

    /// Per-world-cell crust diagnostics derived from the current view.
    ///
    /// Speed and heading come from the owning plate's angular velocity; crust
    /// age uses continental or oceanic formation time depending on the column.
    pub fn geology(&self) -> Vec<Geology> {
        self.view
            .iter()
            .enumerate()
            .map(|(i, spot)| {
                let p = self.center(i);
                let plate = &self.plates[spot.plate];
                let column = self.column(i);
                let velocity = plate.omega.cross(p);
                let horizontal = p.x.hypot(p.y);
                let east = if horizontal > 1e-9 {
                    DVec3::new(-p.y, p.x, 0.0) / horizontal
                } else {
                    DVec3::Y
                };
                let bearing = velocity.dot(east).atan2(velocity.dot(p.cross(east)));
                Geology {
                    plate_id: plate.id,
                    boundary: self.boundary[i],
                    continental_fraction: column.continental_fraction(),
                    thickness_m: column.thickness_m(),
                    crust_age_myr: self.year_myr()
                        - if column.is_continental() {
                            column.continent_formed_myr
                        } else {
                            column.ocean_formed_myr
                        },
                    speed_cm_per_year: velocity.length() * PLANET_RADIUS_M / 10_000.0,
                    heading_degrees: (bearing.to_degrees() + 360.0) % 360.0,
                }
            })
            .collect()
    }

    /// Total buoyant solid volume in m³.
    ///
    /// Transfers and erosion preserve this apart from area scaling; the
    /// reference test checks it is unchanged across a step.
    pub fn buoyant_volume_m3(&self) -> f64 {
        self.plates
            .iter()
            .map(|plate| {
                plate
                    .columns
                    .iter()
                    .zip(self.mesh.cells())
                    .filter_map(|(column, cell)| column.map(|c| c.buoyant_m() * cell.area_m2))
                    .sum::<f64>()
            })
            .sum()
    }
}

fn water_level(mesh: &Icosphere, bed_m: &[f64], volume_m3: f64) -> f64 {
    if volume_m3 == 0.0 {
        return bed_m.iter().copied().fold(0.0, f64::min);
    }
    let mut level: f64 = 0.0;
    loop {
        let mut area: f64 = 0.0;
        let mut capacity = 0.0;
        for (&height, cell) in bed_m.iter().zip(mesh.cells()) {
            let depth = level - height;
            if depth > 0.0 {
                capacity += depth * cell.area_m2;
                area += cell.area_m2;
            }
        }
        let next = if area > 0.0 {
            level + (volume_m3 - capacity) / area
        } else {
            bed_m.iter().copied().fold(f64::NEG_INFINITY, f64::max) + volume_m3 / SURFACE_AREA_M2
        };
        if (next - level).abs() < (level.abs() * 1e-12).max(1e-7) {
            return level;
        }
        level = next;
    }
}

fn initialize_plates(mesh: &Icosphere, seed: i32, terrain: InitialTerrain) -> Vec<Plate> {
    let count = mesh.cells().len();
    let mut random = Random::from_seed(seed ^ 0x6619fe);
    let mut nuclei: Vec<usize> = Vec::new();
    let mut biases = Vec::new();
    for _ in 0..11.min(count / 3) {
        let mut best = (0, f64::NEG_INFINITY);
        for (i, cell) in mesh.cells().iter().enumerate() {
            if nuclei.contains(&i) {
                continue;
            }
            let spacing = nuclei
                .iter()
                .map(|&n| 1.0 - cell.center.dot(mesh.cells()[n].center))
                .reduce(f64::min)
                .unwrap_or_default();
            let score = spacing + 0.19 * random.range(0.0, 1.0);
            if score > best.1 {
                best = (i, score);
            }
        }
        nuclei.push(best.0);
        biases.push(random.range(-0.13, 0.13));
    }
    let mut plates: Vec<_> = (0..nuclei.len() as u32)
        .map(|id| Plate {
            id,
            rotation: DQuat::IDENTITY,
            omega: mantle(seed, id, 0.0),
            born_myr: -80.0 * random.range(0.0, 1.0),
            columns: vec![None; count],
        })
        .collect();

    for (i, cell) in mesh.cells().iter().enumerate() {
        let mut best = (0, f64::NEG_INFINITY);
        for (plate, (&nucleus, &bias)) in nuclei.iter().zip(&biases).enumerate() {
            let score = cell.center.dot(mesh.cells()[nucleus].center) + bias;
            if score > best.1 {
                best = (plate, score);
            }
        }
        let plate = best.0;
        let fraction = terrain.continental_fraction[i];
        let height = terrain.height_m[i];
        let dot = cell.center.dot(mesh.cells()[nuclei[plate]].center);
        let age = 17.0
            + (105.0 - 86.0 * (1.0 - dot).min(1.0))
                * (0.82 + 0.18 * (8.0 * cell.center.z + 5.0 * cell.center.x).sin());
        let mut column = Column {
            continental_m: fraction * (33_000.0 + (height - 280.0).max(0.0) * 2.7),
            ocean_formed_myr: -age,
            continent_formed_myr: -700.0 - 9.0 * age,
            ..Default::default()
        };
        let offshore = ((-height - 120.0) / 390.0).clamp(0.0, 1.0);
        let margin = ((1.0 - fraction) / 0.3).clamp(0.0, 1.0);
        let basin =
            offshore.powi(2) * (3.0 - 2.0 * offshore) * margin.powi(2) * (3.0 - 2.0 * margin);
        column.relief_m = height - column.elevation_m(0.0)
            + basin * (column.ocean_floor_m(0.0) - height).min(0.0);
        plates[plate].columns[i] = Some(column);
    }
    plates.retain(|plate| plate.columns.iter().any(Option::is_some));
    plates
}

fn mantle(seed: i32, id: u32, time_myr: f64) -> DVec3 {
    let mut random = Random::from_seed(seed ^ id.wrapping_mul(0x199e37) as i32);
    let mut component = || {
        let phase = random.range(0.0, TAU);
        let period = random.range(230.0, 630.0);
        0.0055 * (phase + time_myr * TAU / period).sin()
            + 0.004 * (2.0 * phase - time_myr * TAU / (period * 1.7)).sin()
    };
    DVec3::new(component(), component(), component())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::TerrainSettings;

    #[test]
    fn reference_crust_initial_and_first_step() {
        let fixtures = [
            (
                31742,
                1,
                include_str!("../../../../tests/fixtures/legacy/31742-f1-y0.csv"),
                include_str!("../../../../tests/fixtures/legacy/31742-f1-y500000.csv"),
            ),
            (
                60821,
                2,
                include_str!("../../../../tests/fixtures/legacy/60821-f2-y0.csv"),
                include_str!("../../../../tests/fixtures/legacy/60821-f2-y500000.csv"),
            ),
        ];
        for (seed, frequency, initial, advanced) in fixtures {
            let mesh = Arc::new(Icosphere::new(frequency).unwrap());
            let terrain =
                InitialTerrain::generate(&mesh, seed, TerrainSettings::default()).unwrap();
            let mut model = Tectonics::new(mesh, seed, terrain);
            let volume = model.buoyant_volume_m3();
            for (step, fixture) in [initial, advanced].into_iter().enumerate() {
                let datum: f64 = fixture
                    .lines()
                    .nth(1)
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .strip_prefix("sea_m=")
                    .unwrap()
                    .parse()
                    .unwrap();
                let geology = model.geology();
                let heights = model.bed_elevations();
                for (i, line) in fixture.lines().skip(3).enumerate() {
                    let row: Vec<_> = line.split(',').collect();
                    let rust = heights[i] - datum;
                    let kotlin = row[13].parse::<f64>().unwrap();
                    assert!(
                        (rust - kotlin).abs() < 1e-7,
                        "{seed} {step} {i} ({rust} vs {kotlin})"
                    );
                    assert_eq!(geology[i].plate_id, row[15].parse::<u32>().unwrap());
                    assert!(
                        (geology[i].thickness_m - row[18].parse::<f64>().unwrap() * 1000.0).abs()
                            < 1e-7
                    );
                    assert!(
                        (geology[i].crust_age_myr - row[19].parse::<f64>().unwrap()).abs() < 1e-10
                    );
                }
                if step == 0 {
                    assert!(model.step().is_none());
                    assert!((model.buoyant_volume_m3() / volume - 1.0).abs() < 1e-12);
                }
            }
        }
    }
}

/// Serialized plate state; field order and types are part of checkpoint v1.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GeologyCheckpoint {
    plates: Vec<Plate>,
    tick: u64,
    next_plate_id: u32,
    sea_level_m: f64,
    ocean_volume_m3: f64,
}

impl Tectonics {
    pub(crate) fn checkpoint(&self) -> GeologyCheckpoint {
        GeologyCheckpoint {
            plates: self.plates.clone(),
            tick: self.tick,
            next_plate_id: self.next_plate_id,
            sea_level_m: self.sea_level_m,
            ocean_volume_m3: self.ocean_volume_m3,
        }
    }

    /// Validate a serialized plate state and rebuild the derived view.
    ///
    /// Rejects empty/oversized plate sets, duplicate or invalid IDs, a tick that
    /// disagrees with `years`, non-finite rotations/velocities/ages, non-normalized
    /// rotations, bad column lengths, negative or non-finite masses. Returns
    /// `None` on any violation.
    pub(crate) fn restore(
        mesh: Arc<Icosphere>,
        seed: i32,
        years: u64,
        checkpoint: GeologyCheckpoint,
    ) -> Option<Self> {
        let mut ids = std::collections::HashSet::new();
        let count = mesh.cells().len();
        if checkpoint.plates.is_empty()
            || checkpoint.plates.len() > count
            || checkpoint.tick != years / mesh.geological_step_years()
            || !checkpoint.sea_level_m.is_finite()
            || !checkpoint.ocean_volume_m3.is_finite()
            || checkpoint.ocean_volume_m3 < 0.0
            || !checkpoint.plates.iter().all(|p| {
                p.id < checkpoint.next_plate_id
                    && ids.insert(p.id)
                    && p.rotation.is_finite()
                    && p.rotation.is_normalized()
                    && p.omega.is_finite()
                    && p.born_myr.is_finite()
                    && p.columns.len() == count
                    && p.columns.iter().any(Option::is_some)
                    && p.columns.iter().flatten().all(|c| {
                        c.continental_m >= 0.0
                            && c.sediment_m >= 0.0
                            && [
                                c.continental_m,
                                c.sediment_m,
                                c.ocean_formed_myr,
                                c.continent_formed_myr,
                                c.relief_m,
                                c.arc_m,
                                c.overlap_myr,
                            ]
                            .into_iter()
                            .all(f64::is_finite)
                    })
            })
        {
            return None;
        }
        Some(Self::from_columns(mesh, seed, checkpoint))
    }
}
