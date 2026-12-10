//! Structural and erosional processes called by `Tectonics::step`.
//!
//! These methods mutate plate-local columns and the derived view. Order matters:
//! overlap consumption runs before gap filling, contacts run after projection,
//! and deformation runs after the view is refreshed. Erosion is scheduled by
//! `step` roughly every 2 Myr and routes sediment from the drainage graph.
//!
//! Units: metres for thickness and height, Myr for ages and rates, mm/year for
//! runoff, m³ for volumes. Random draws use the seeded legacy generator; their
//! order is part of the world-determinism contract.
//!
//! Handbook: `docs/03-simulation-core.md` §4.

use glam::DVec3;

use crate::hydrology::Drainage;

use super::{Boundary, Column, Footprint, Plate, Random, SURFACE_AREA_M2, Tectonics, transfer};

impl Tectonics {
    /// Resolve columns that a stronger plate has covered for long enough.
    ///
    /// Each column accumulates overlap time while it is weaker than the local
    /// coverage and supported at `>= 0.79`; the threshold is 3.5 Myr for
    /// continental-continental overlap and 1.5 Myr otherwise. When it expires,
    /// the weaker column transfers 50 % (continental) or 85 % (oceanic) of its
    /// buoyant material to the receiver, 20 % to receiver margin neighbours, and
    /// the remainder; the donor column is then removed.
    pub(super) fn consume_overlaps(&mut self) {
        let mut displaced = Vec::new();
        let dt = self.dt_myr();
        for index in 0..self.plates.len() {
            for source in 0..self.view.len() {
                let Some(mut column) = self.plates[index].columns[source] else {
                    continue;
                };
                let point = self.plates[index].rotation * self.center(source);
                let world_cell = self.tile_at(point);
                let other = self.view[world_cell].plate;
                let strength = self.strength(index, column);
                column.overlap_myr = if self.covered[world_cell] && other != index {
                    let target = self.tile_at(self.plates[other].rotation.conjugate() * point);
                    if let Some(over) = self.plates[other].columns[target]
                        && self.strength(other, over) > strength
                        && self.support(other, point) >= 0.79
                    {
                        let threshold = if column.is_continental() && over.is_continental() {
                            3.5
                        } else {
                            1.5
                        };
                        if column.overlap_myr + dt >= threshold {
                            displaced.push((strength, index, source, other, target));
                        }
                        column.overlap_myr + dt
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                self.plates[index].columns[source] = Some(column);
            }
        }
        displaced.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, from, source, to, target) in displaced {
            let Some(mut donor) = self.plates[from].columns[source] else {
                continue;
            };
            let Some(receiver) = self.plates[to].columns[target].as_mut() else {
                continue;
            };
            if donor.buoyant_m() > 0.0 {
                let source_area = self.mesh.cells()[source].area_m2;
                let target_area = self.mesh.cells()[target].area_m2;
                let fraction = if receiver.is_continental() || donor.is_continental() {
                    0.50
                } else {
                    0.85
                };
                transfer(&mut donor, source_area, receiver, target_area, fraction);
                for &j in self.mesh.cells()[target].edge_neighbors() {
                    let j = j as usize;
                    if let Some(margin) = self.plates[to].columns[j].as_mut() {
                        transfer(
                            &mut donor,
                            source_area,
                            margin,
                            self.mesh.cells()[j].area_m2,
                            0.20,
                        );
                    }
                }
                let receiver = self.plates[to].columns[target].as_mut().unwrap();
                transfer(&mut donor, source_area, receiver, target_area, 1.0);
            }
            self.plates[from].columns[source] = None;
        }
    }

    /// Create new oceanic crust where coverage is missing and support is low.
    ///
    /// Adjacent shelves donate 10 % while a plate is younger than 30 Myr, 4 %
    /// for partly continental margins, and nothing for nearly full continental
    /// columns. New crust gets a deterministic relief pattern from its direction.
    pub(super) fn fill_gaps(&mut self) {
        let mut additions = Vec::new();
        let myr = self.year_myr();
        for (i, cell) in self.mesh.cells().iter().enumerate() {
            if self.covered[i] {
                continue;
            }
            let index = self.view[i].plate;
            let plate = &self.plates[index];
            let source = self.tile_at(plate.rotation.conjugate() * cell.center);
            if plate.columns[source].is_some() {
                continue;
            }
            let point = plate.rotation * self.center(source);
            let support = (0..self.plates.len())
                .map(|other| self.support(other, point))
                .sum::<f64>();
            if support <= 0.35
                && self.mesh.cells()[source]
                    .edge_neighbors()
                    .iter()
                    .any(|&i| plate.columns[i as usize].is_some())
            {
                additions.push((index, source));
            }
        }
        for (index, source) in additions {
            let cell = &self.mesh.cells()[source];
            let plate = &mut self.plates[index];
            if plate.columns[source].is_some() {
                continue;
            }
            let mut crust = Column {
                ocean_formed_myr: myr,
                continent_formed_myr: myr,
                relief_m: 85.0 * (147.0 * cell.center.y + 95.0 * cell.center.z).sin(),
                ..Default::default()
            };
            for &neighbor in cell.edge_neighbors() {
                let i = neighbor as usize;
                let Some(shelf) = plate.columns[i].as_mut() else {
                    continue;
                };
                let fraction = shelf.continental_fraction();
                let stretching = if fraction < 0.10 {
                    0.0
                } else if plate.born_myr >= 0.0 && myr - plate.born_myr < 30.0 {
                    0.10
                } else if fraction <= 0.95 {
                    0.04
                } else {
                    0.0
                };
                if stretching > 0.0 {
                    transfer(
                        shelf,
                        self.mesh.cells()[i].area_m2,
                        &mut crust,
                        cell.area_m2,
                        stretching,
                    );
                }
            }
            plate.columns[source] = Some(crust);
        }
    }

    /// Classify every cross-plate edge and accumulate boundary effects.
    ///
    /// `closure < -0.0015` is **Spreading** (plates separate, pulling torque).
    /// `closure > 0.0015` is **Collision** when both sides are continental
    /// (resistive torque), otherwise **Subduction**: the weaker/colder side
    /// sinks, the overriding margin uplifts inland, and the sinking side gets
    /// negative vertical displacement. Anything weaker is **Transform**. The
    /// strongest incident boundary is stored per cell together with vertical
    /// offset and uplift rate; these feed `Geology` and the landscape
    /// conditioning fields.
    pub(super) fn contacts(&mut self) {
        self.boundary.fill(Boundary::Interior);
        self.boundary_strength.fill(0.0);
        self.vertical_m.fill(0.0);
        self.uplift_m_per_myr.fill(0.0);
        let myr = self.year_myr();
        for a in 0..self.view.len() {
            let neighbors: [u32; 3] = self.mesh.cells()[a].edge_neighbors().try_into().unwrap();
            for (side, b) in neighbors.into_iter().enumerate() {
                let b = b as usize;
                let ia = self.view[a].plate;
                let ib = self.view[b].plate;
                if b <= a || ia == ib {
                    continue;
                }
                let col_a = self.column(a);
                let col_b = self.column(b);
                let edge = self.edges[a][side];
                let closure = (self.plates[ia].omega - self.plates[ib].omega).dot(edge.axis);
                let (boundary, magnitude) = if closure < -0.0015 {
                    let push = edge.axis * (-0.10 * closure * edge.load);
                    self.mechanics[ia].torque -= push;
                    self.mechanics[ib].torque += push;
                    (Boundary::Spreading, -closure)
                } else if closure > 0.0015 && col_a.is_continental() && col_b.is_continental() {
                    let resistance = edge.axis * (3.2 * closure * edge.load);
                    self.mechanics[ia].torque -= resistance;
                    self.mechanics[ib].torque += resistance;
                    (Boundary::Collision, closure)
                } else if closure > 0.0015 {
                    let a_sinks = self.strength(ia, col_a) < self.strength(ib, col_b);
                    let (sinking, overriding, sign) =
                        if a_sinks { (a, b, 1.0) } else { (b, a, -1.0) };
                    let cold = (myr - self.column(sinking).ocean_formed_myr).clamp(0.0, 140.0);
                    let pull =
                        edge.axis * (sign * (0.0008 + 0.24 * closure) * cold / 140.0 * edge.load);
                    self.mechanics[self.view[sinking].plate].torque += pull;
                    self.mechanics[self.view[overriding].plate].torque += pull * 0.22;
                    let intensity = (closure / 0.012).min(1.0);
                    self.vertical_m[sinking] = self.vertical_m[sinking].min(-1150.0 * intensity);
                    for &inland in self.mesh.cells()[overriding].edge_neighbors() {
                        let n = inland as usize;
                        if self.view[n].plate == self.view[overriding].plate
                            && (self.center(n) - self.center(overriding)).dot(edge.outward) * sign
                                > edge.width * 0.30
                        {
                            self.uplift_m_per_myr[n] =
                                self.uplift_m_per_myr[n].max(165.0 * intensity);
                        }
                    }
                    (Boundary::Subduction, closure)
                } else {
                    (Boundary::Transform, 0.0015)
                };
                for i in [a, b] {
                    if magnitude > self.boundary_strength[i] {
                        self.boundary[i] = boundary;
                        self.boundary_strength[i] = magnitude;
                    }
                }
            }
        }
    }

    /// Relax columns toward isostatic and thermal equilibrium.
    ///
    /// Continental relief relaxes toward [`Column::relaxed_root_offset`] (24 Myr
    /// subsidence, 220 Myr recovery); oceanic relief decays with a 155 Myr
    /// timescale; arcs decay with 34 Myr. Sediment above 3,500 m spreads to lower
    /// neighbours, thick crust above 65 km spreads outward, and subduction uplift
    /// accumulates into `arc_m` up to about 4.1 km.
    pub(super) fn deform(&mut self) {
        let dt = self.dt_myr();
        let myr = self.year_myr();
        let floor_relaxation = (-dt / 155.0).exp();
        let relief_recovery = -(-dt / 220.0).exp_m1();
        let root_subsidence = -(-dt / 24.0).exp_m1();
        let arc_relaxation = (-dt / 34.0).exp();
        let spread_myr = 12.0 * 24_500.0 / self.view.len() as f64;
        let sediment_spreading = -(-dt / spread_myr).exp_m1() / 3.0;
        for p in 0..self.plates.len() {
            for i in 0..self.view.len() {
                let Some(mut column) = self.plates[p].columns[i] else {
                    continue;
                };
                if column.is_continental() {
                    let target = column.relaxed_root_offset();
                    let adjustment = if target < 0.0 && column.relief_m > target {
                        root_subsidence
                    } else {
                        relief_recovery
                    };
                    column.relief_m += (target - column.relief_m) * adjustment;
                } else {
                    column.relief_m *= floor_relaxation;
                }
                column.arc_m *= arc_relaxation;
                if column.buoyant_m() > 65_000.0 {
                    self.spread_thick_crust(p, i, &mut column);
                }
                let area = self.mesh.cells()[i].area_m2;
                let neighbors = self.mesh.cells()[i].edge_neighbors();
                let columns = &mut self.plates[p].columns;
                if column.sediment_m > 3500.0 {
                    for &j in neighbors {
                        let j = j as usize;
                        let Some(next) = columns[j].as_mut() else {
                            continue;
                        };
                        let excess = column.sediment_m - next.sediment_m.max(3500.0);
                        if excess > 0.0 && column.elevation_m(myr) > next.elevation_m(myr) {
                            let target_area = self.mesh.cells()[j].area_m2;
                            let volume = excess * sediment_spreading * area.min(target_area);
                            column.sediment_m -= volume / area;
                            next.sediment_m += volume / target_area;
                        }
                    }
                }
                if column.buoyant_m() >= 39_000.0 {
                    for &j in neighbors {
                        let j = j as usize;
                        let Some(next) = columns[j].as_mut() else {
                            continue;
                        };
                        let excess = (column.buoyant_m()
                            - (next.buoyant_m() + 2500.0).max(36_000.0))
                        .max(0.0);
                        let fraction = 0.047 * dt * excess / column.buoyant_m();
                        if fraction > 0.0 {
                            transfer(
                                &mut column,
                                area,
                                next,
                                self.mesh.cells()[j].area_m2,
                                fraction,
                            );
                        }
                    }
                }
                columns[i] = Some(column);
            }
        }
        for (i, &uplift) in self.uplift_m_per_myr.iter().enumerate() {
            if uplift > 0.0 && self.covered[i] {
                let ch = self.view[i];
                if self.tile_at(self.plates[ch.plate].rotation * self.center(ch.source)) == i {
                    let column = self.plates[ch.plate].columns[ch.source].as_mut().unwrap();
                    column.arc_m += uplift * dt * (1.0 - column.arc_m / 4100.0).max(0.0);
                }
            }
        }
    }

    fn advance_stamp(&mut self) -> u32 {
        self.visit = self.visit.wrapping_add(1);
        if self.visit == 0 {
            self.visited.fill(0);
            self.visit = 1;
        }
        self.visit
    }

    fn start_walk(&mut self, source: usize) -> u32 {
        let stamp = self.advance_stamp();
        self.crust_queue.clear();
        self.crust_queue.push(source as u32);
        self.visited[source] = stamp;
        stamp
    }

    fn enqueue_neighbors(&mut self, tile: usize, stamp: u32, plate: Option<usize>) {
        for &neighbor in self.mesh.cells()[tile].edge_neighbors() {
            let i = neighbor as usize;
            if self.visited[i] != stamp && plate.is_none_or(|p| self.plates[p].columns[i].is_some())
            {
                self.visited[i] = stamp;
                self.crust_queue.push(neighbor);
            }
        }
    }

    fn spread_thick_crust(&mut self, plate: usize, source: usize, column: &mut Column) {
        let source_m2 = self.mesh.cells()[source].area_m2;
        let stamp = self.start_walk(source);
        let mut head = 0;
        while head < self.crust_queue.len() && column.buoyant_m() > 65_000.000_1 {
            let i = self.crust_queue[head] as usize;
            head += 1;
            if i != source {
                self.transfer_excess(column, source_m2, Footprint { plate, source: i });
            }
            self.enqueue_neighbors(i, stamp, Some(plate));
        }
        if column.buoyant_m() <= 65_000.000_1 {
            return;
        }
        let center = self.tile_at(self.plates[plate].rotation * self.center(source));
        let stamp = self.start_walk(center);
        let mut head = 0;
        while head < self.crust_queue.len() && column.buoyant_m() > 65_000.000_1 {
            let tile = self.crust_queue[head] as usize;
            head += 1;
            let target = self.view[tile];
            if target.plate != plate || target.source != source {
                self.transfer_excess(column, source_m2, target);
            }
            self.enqueue_neighbors(tile, stamp, None);
        }
    }

    fn transfer_excess(&mut self, donor: &mut Column, source_m2: f64, target: Footprint) {
        let receiver_m2 = self.mesh.cells()[target.source].area_m2;
        if let Some(receiver) = self.plates[target.plate].columns[target.source].as_mut() {
            let room_m3 = (52_000.0 - receiver.buoyant_m()).max(0.0) * receiver_m2;
            let moved_m3 = room_m3.min((donor.buoyant_m() - 65_000.0) * source_m2);
            if moved_m3 > 0.0 {
                let fraction = moved_m3 / (donor.buoyant_m() * source_m2);
                transfer(donor, source_m2, receiver, receiver_m2, fraction);
            }
        }
    }

    /// Merge minor crustal fragments into a neighbouring plate.
    ///
    /// Runs every ~8 Myr after a plate is older than 24 Myr. Fragments no larger
    /// than `max(2, 0.15 % of cells)` are voted to the neighbouring plate they
    /// touch most; unclaimed fragments stay put. Transferred columns keep their
    /// material, age and relief, and overloaded receivers spread excess crust.
    pub(super) fn accrete_fragments(&mut self) {
        let count = self.view.len();
        let smallest = 2.max((count as f64 * 0.0015) as usize);
        let mut overloaded = Vec::new();
        let myr = self.year_myr();
        for p in 0..self.plates.len() {
            if myr - self.plates[p].born_myr < 24.0 {
                continue;
            }
            let stamp = self.advance_stamp();
            let mut votes = vec![0; self.plates.len()];
            for start in 0..count {
                if self.plates[p].columns[start].is_none() || self.visited[start] == stamp {
                    continue;
                }
                self.crust_queue.clear();
                self.crust_queue.push(start as u32);
                self.visited[start] = stamp;
                let mut head = 0;
                while head < self.crust_queue.len() {
                    let tile = self.crust_queue[head] as usize;
                    head += 1;
                    self.enqueue_neighbors(tile, stamp, Some(p));
                }
                if self.crust_queue.len() > smallest {
                    continue;
                }
                votes.fill(0);
                let rotation = self.plates[p].rotation;
                for &local in &self.crust_queue {
                    let tile = self.tile_at(rotation * self.center(local as usize));
                    votes[self.view[tile].plate] += 1;
                    for &n in self.mesh.cells()[tile].edge_neighbors() {
                        votes[self.view[n as usize].plate] += 1;
                    }
                }
                votes[p] = 0;
                let (recipient, &preferred) = votes
                    .iter()
                    .enumerate()
                    .max_by_key(|(index, vote)| (**vote, std::cmp::Reverse(*index)))
                    .unwrap();
                if preferred == 0 {
                    continue;
                }
                let rotation = self.plates[recipient].rotation.conjugate() * rotation;
                for &local in &self.crust_queue {
                    let source = local as usize;
                    let target = self.tile_at(rotation * self.center(source));
                    let mut column = self.plates[p].columns[source].take().unwrap();
                    let source_area = self.mesh.cells()[source].area_m2;
                    let target_area = self.mesh.cells()[target].area_m2;
                    let target_column = &mut self.plates[recipient].columns[target];
                    if let Some(existing) = target_column.as_mut() {
                        transfer(&mut column, source_area, existing, target_area, 1.0);
                    } else {
                        let height = column.elevation_m(myr);
                        column.continental_m *= source_area / target_area;
                        column.sediment_m *= source_area / target_area;
                        column.overlap_myr = 0.0;
                        column.relief_m += height - column.elevation_m(myr);
                        *target_column = Some(column);
                    }
                    if target_column.is_some_and(|column| column.buoyant_m() > 65_000.0) {
                        overloaded.push((recipient, target));
                    }
                }
            }
        }
        for (p, i) in overloaded {
            if let Some(mut column) = self.plates[p].columns[i]
                && column.buoyant_m() > 65_000.0
            {
                self.spread_thick_crust(p, i, &mut column);
                self.plates[p].columns[i] = Some(column);
            }
        }
    }

    /// Split a large old plate along a deterministic fracture line.
    ///
    /// Runs every ~4 Myr. A plate must be at least 70 Myr old, cover at least
    /// 5.5 % of the world and hold at least 2.5 % continental mass; a seeded
    /// susceptibility draw decides whether a rift starts. The selected side must
    /// be at least 1.3 % of the world, and the new fragment separates at
    /// 0.0074 rad/Myr. Only one rift is attempted per call.
    pub(super) fn try_rift(&mut self) {
        let tick_hash = (self.tick ^ (self.tick >> 32)) as i32;
        let mut random = Random::from_seed(self.seed ^ tick_hash.wrapping_mul(0x5aa7));
        let myr = self.year_myr();
        let count = self.view.len() as f64;
        let mean_area_m2 = SURFACE_AREA_M2 / count;
        for (p, plate) in self.plates.iter().enumerate() {
            let stats = &self.mechanics[p];
            if myr - plate.born_myr < 70.0 || stats.cell_area < count * 0.055 {
                continue;
            }
            let continental: Vec<_> = plate
                .columns
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_some_and(Column::is_continental))
                .map(|(i, _)| i)
                .collect();
            let mass = continental
                .iter()
                .map(|&i| self.mesh.cells()[i].area_m2)
                .sum::<f64>()
                / mean_area_m2;
            if mass < count * 0.025 {
                continue;
            }
            let susceptibility = (mass / (count * 0.060)).min(4.0)
                * ((myr - plate.born_myr - 55.0) / 135.0).clamp(0.0, 2.6);
            if random.range(0.0, 1.0) >= -(-4.0 * susceptibility / 360.0).exp_m1() {
                continue;
            }
            let anchor = plate.rotation.conjugate() * stats.center;
            let farthest = |p: DVec3| {
                *continental
                    .iter()
                    .min_by(|&&a, &&b| self.center(a).dot(p).total_cmp(&self.center(b).dot(p)))
                    .unwrap()
            };
            let first = farthest(anchor);
            let opposite = farthest(self.center(first));
            let axis = (self.center(first) - self.center(opposite)).normalize_or_zero();
            let mut projection: Vec<_> = continental
                .iter()
                .map(|&i| self.center(i).dot(axis))
                .collect();
            let middle = projection.len() / 2;
            let (_, median, _) = projection.select_nth_unstable_by(middle, f64::total_cmp);
            let selected = self.rift_side(plate, first, axis, *median);
            let total = plate.columns.iter().filter(|c| c.is_some()).count();
            if (selected.len() as f64) < count * 0.013
                || ((total - selected.len()) as f64) < count * 0.013
            {
                continue;
            }
            let pole = plate.rotation * anchor.cross(axis);
            if pole.length() < 0.1 {
                continue;
            }
            let separation = pole.normalize() * 0.0074;
            let mut fragment = Plate {
                id: self.next_plate_id,
                rotation: plate.rotation,
                omega: plate.omega + separation,
                born_myr: myr,
                columns: vec![None; self.view.len()],
            };
            self.next_plate_id += 1;
            let old = &mut self.plates[p];
            for i in selected {
                fragment.columns[i] = old.columns[i].take();
            }
            old.omega -= separation;
            old.born_myr = myr;
            self.plates.push(fragment);
            return;
        }
    }

    fn rift_side(&self, plate: &Plate, start: usize, axis: DVec3, offset: f64) -> Vec<usize> {
        let mut seen = vec![false; self.view.len()];
        seen[start] = true;
        let mut selected = vec![start];
        let mut head = 0;
        while head < selected.len() {
            let tile = selected[head];
            head += 1;
            for &next in self.mesh.cells()[tile].edge_neighbors() {
                let i = next as usize;
                if seen[i] || plate.columns[i].is_none() {
                    continue;
                }
                let p = self.center(i);
                let fracture = p.dot(axis)
                    + 0.055 * (13.0 * p.x + 9.0 * p.y).sin()
                    + 0.025 * (21.0 * p.y - 17.0 * p.z).sin();
                if fracture > offset {
                    selected.push(i);
                    seen[i] = true;
                }
            }
        }
        selected
    }

    /// Incise the newly displaced relief with preceding runoff, conserving transported solids.
    ///
    /// Recomputes heights and drainage from the current ocean volume, then walks
    /// `upstream_first`: each land cell loses the smallest of a height limit, a
    /// slope/discharge stream-power term, and a buoyant-thickness limit. Sediment
    /// is routed downstream with a capacity and finally deposited in fans, with
    /// per-event and per-cell caps. Leftover sediment stays at the source.
    ///
    /// # Panics
    ///
    /// Panics if `runoff_mm_per_year` does not match the mesh cell count, or if
    /// the current bed is non-finite (drainage construction expects a finite bed).
    pub fn erode(&mut self, runoff_mm_per_year: &[f64], years: u64, ocean_m3: f64) {
        assert_eq!(runoff_mm_per_year.len(), self.view.len());
        let heights = self.heights(ocean_m3);
        let ocean: Vec<_> = heights.iter().map(|&height| height < 0.0).collect();
        let drainage = Drainage::build(&self.mesh, &heights, &ocean).expect("finite bed");
        let mut discharge: Vec<_> = runoff_mm_per_year
            .iter()
            .zip(self.mesh.cells())
            .map(|(&rain, cell)| rain * cell.area_m2)
            .collect();
        let mut sediment = vec![0.0; heights.len()];
        let height_limit = -(-(years as f64) / 35e6).exp_m1();
        let thickness_limit = -(-(years as f64) / 330e6).exp_m1();
        for &tile in &drainage.upstream_first {
            let i = tile as usize;
            let Some(next) = drainage.receiver[i].map(|j| j as usize) else {
                continue;
            };
            if heights[i] <= 0.0 {
                continue;
            }
            discharge[next] += discharge[i];
            let slope =
                ((heights[i] - heights[next].max(0.0)) / self.mesh.distance_m(i, next)).max(0.0);
            let area_m2 = self.mesh.cells()[i].area_m2;
            let climate = (discharge[i] / (area_m2 * 350.0).max(1e-8)).sqrt().min(5.0);
            let spot = self.view[i];
            if self.covered[i]
                && self.tile_at(self.plates[spot.plate].rotation * self.center(spot.source)) == i
            {
                let column = self.plates[spot.plate].columns[spot.source]
                    .as_mut()
                    .unwrap();
                let removed = (heights[i] * height_limit)
                    .min(slope * climate * years as f64 * 0.021)
                    .min(column.buoyant_m() * thickness_limit);
                let soil = column.sediment_m.min(removed);
                column.sediment_m -= soil;
                column.continental_m -= removed - soil;
                sediment[i] += removed * self.mesh.cells()[spot.source].area_m2;
            }
            let capacity = slope * climate * years as f64 * 0.18 * area_m2;
            let routed = capacity.min(sediment[i]);
            sediment[next] += routed;
            sediment[i] -= routed;
        }
        let mut deposited = vec![0.0; heights.len()];
        for (i, &volume) in sediment.iter().enumerate() {
            if volume > 0.0 {
                self.deposit_fan(
                    i,
                    volume,
                    &heights,
                    &mut deposited,
                    75.0 * years as f64 / 2e6,
                );
            }
        }
        self.refresh_view();
    }

    fn deposit_fan(
        &mut self,
        source: usize,
        mut remaining_m3: f64,
        heights: &[f64],
        deposited: &mut [f64],
        event_limit: f64,
    ) {
        let stamp = self.start_walk(source);
        let grade = (heights[source] + 150.0).max(220.0);
        let mean_area_m2 = SURFACE_AREA_M2 / self.view.len() as f64;
        let mut head = 0;
        while head < self.crust_queue.len() && remaining_m3 > 1e-9 * mean_area_m2 {
            let tile = self.crust_queue[head] as usize;
            head += 1;
            let spot = self.view[tile];
            if self.covered[tile] && heights[tile] <= grade {
                let area = self.mesh.cells()[spot.source].area_m2;
                let column = self.plates[spot.plate].columns[spot.source]
                    .as_mut()
                    .unwrap();
                let limit = if heights[tile] < 0.0 { 3500.0 } else { 2000.0 };
                let room = (event_limit - deposited[tile])
                    .min(limit - column.sediment_m)
                    .max(0.0);
                let amount = remaining_m3.min(room * area);
                let depth = amount / area;
                deposited[tile] += depth;
                column.sediment_m += depth;
                remaining_m3 -= amount;
            }
            self.enqueue_neighbors(tile, stamp, None);
        }
        if remaining_m3 > 0.0 {
            let spot = self.view[source];
            let mut column = self.plates[spot.plate].columns[spot.source].unwrap();
            column.sediment_m += remaining_m3 / self.mesh.cells()[spot.source].area_m2;
            if column.buoyant_m() > 65_000.0 {
                self.spread_thick_crust(spot.plate, spot.source, &mut column);
            }
            self.plates[spot.plate].columns[spot.source] = Some(column);
        }
    }
}
