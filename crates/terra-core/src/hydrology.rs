//! Depression-filled drainage routing on the physical mesh.
//!
//! [`Drainage::build`] returns a complete downhill graph:
//!
//! 1. Priority-Flood filling starts from ocean cells, or from the lowest cell of
//!    a closed all-land world, and raises depressions to their spill level.
//! 2. Each flood receiver is replaced by the neighbour with the steepest
//!    positive filled slope.
//! 3. Significant depressions (at least 4 cells and 150 m deep) are discovered
//!    and their interior receivers are rerouted through the spill outlet.
//! 4. A topological sweep produces `upstream_first`, then propagates upstream
//!    land area and cell counts downstream.
//!
//! Ocean cells and the closed world's terminal cell have no receiver; every
//! other cell drains to one of them. `build` asserts that the filled graph is
//! acyclic and that every cell appears in [`Drainage::upstream_first`]. Heights
//! are metres, areas are m², and cell IDs are physical mesh IDs.
//!
//! Routing follows all of a cell's edge and vertex neighbours, so fans include
//! diagonal contact.
//!
//! Handbook: `docs/03-simulation-core.md` §5.

mod basins;

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, VecDeque};

use crate::mesh::Icosphere;

/// Complete drainage graph for one bed state.
#[derive(Debug)]
pub struct Drainage {
    /// Downstream cell; `None` for ocean cells and the closed world's terminal cell.
    pub receiver: Vec<Option<u32>>,
    /// Bed after Priority-Flood filling, in metres; always `>=` the input bed.
    pub filled_m: Vec<f64>,
    /// Every cell exactly once, upstream cells before their receivers.
    pub upstream_first: Vec<u32>,
    /// Upstream land area including the cell itself, in m².
    pub land_area_m2: Vec<f64>,
    /// Upstream land-cell count including the cell itself.
    pub upstream_land_cells: Vec<u32>,
    /// Significant depressions with spill levels and outlets.
    pub basins: Vec<Basin>,
    /// Lowest bed cell when there is no ocean; `None` when any ocean cell exists.
    pub closed_root: Option<u32>,
}

/// A depression large enough to be treated as a lake basin candidate.
#[derive(Debug)]
pub struct Basin {
    /// Cells inside the depression.
    pub members: Vec<u32>,
    /// Spill elevation in metres.
    pub spill_m: f64,
    /// Cell at the spill outlet through which the basin drains.
    pub outlet: u32,
}

#[derive(Clone, Copy, Debug)]
struct Frontier {
    height: f64,
    cell: u32,
}

impl Ord for Frontier {
    fn cmp(&self, other: &Self) -> Ordering {
        self.height
            .total_cmp(&other.height)
            .then(self.cell.cmp(&other.cell))
    }
}

impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Frontier {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Frontier {}

impl Drainage {
    /// Priority-Flood routes depressions via their spillways, then follows the
    /// steepest filled slope.
    ///
    /// `bed_m` and `ocean` must be parallel to `mesh.cells()`. Returns `None` if
    /// their lengths differ or any bed value is non-finite. The input arrays are
    /// not modified.
    ///
    /// # Panics
    ///
    /// Panics if the filled graph is cyclic and some cell never reaches the
    /// topological order. That indicates an internal invariant violation rather
    /// than bad input.
    pub fn build(mesh: &Icosphere, bed_m: &[f64], ocean: &[bool]) -> Option<Self> {
        let cells = mesh.cells();
        let count = cells.len();
        if count != bed_m.len() || count != ocean.len() || bed_m.iter().any(|h| !h.is_finite()) {
            return None;
        }
        let closed_root = if ocean.contains(&true) {
            None
        } else {
            bed_m
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i as u32)
        };
        let mut frontier = BinaryHeap::new();
        let mut visited = vec![false; count];
        let mut filled_m = bed_m.to_vec();
        let mut receiver = vec![None; count];
        for (i, cell) in cells.iter().enumerate() {
            let closed_outlet = Some(i as u32) == closed_root;
            if ocean[i] || closed_outlet {
                visited[i] = true;
                if closed_outlet || cell.neighbors().iter().any(|&n| !ocean[n as usize]) {
                    frontier.push(Reverse(Frontier {
                        height: filled_m[i],
                        cell: i as u32,
                    }));
                }
            }
        }
        while let Some(Reverse(Frontier { height, cell })) = frontier.pop() {
            for &neighbor in cells[cell as usize].neighbors() {
                let i = neighbor as usize;
                if !visited[i] {
                    visited[i] = true;
                    receiver[i] = Some(cell);
                    filled_m[i] = bed_m[i].max(height);
                    frontier.push(Reverse(Frontier {
                        height: filled_m[i],
                        cell: neighbor,
                    }));
                }
            }
        }

        for (i, outlet) in receiver.iter_mut().enumerate() {
            if let Some(flood_receiver) = *outlet {
                let mut chosen = flood_receiver;
                let mut steepest = 0.0;
                for &neighbor in cells[i].neighbors() {
                    let j = neighbor as usize;
                    let drop = filled_m[i] - filled_m[j];
                    if drop > 0.0 {
                        let slope = drop / mesh.distance_m(i, j);
                        if slope > steepest {
                            steepest = slope;
                            chosen = neighbor;
                        }
                    }
                }
                *outlet = Some(chosen);
            }
        }
        let basins = if let Some(outlet) = closed_root {
            vec![Basin {
                members: (0..count as u32).collect(),
                spill_m: f64::INFINITY,
                outlet,
            }]
        } else {
            basins::find(mesh, bed_m, &filled_m, &mut receiver)
        };
        let mut incoming = vec![0_u8; count];
        for &receiver in receiver.iter().flatten() {
            incoming[receiver as usize] += 1;
        }
        let mut ready: VecDeque<_> = incoming
            .iter()
            .enumerate()
            .filter(|(_, count)| **count == 0)
            .map(|(i, _)| i as u32)
            .collect();
        let mut upstream_first = Vec::with_capacity(count);
        let mut land_area_m2: Vec<_> = cells
            .iter()
            .zip(ocean)
            .map(|(cell, &wet)| if wet { 0.0 } else { cell.area_m2 })
            .collect();
        let mut upstream_land_cells: Vec<_> = ocean.iter().map(|&wet| u32::from(!wet)).collect();
        while let Some(cell) = ready.pop_front() {
            upstream_first.push(cell);
            let i = cell as usize;
            if let Some(outlet) = receiver[i] {
                let j = outlet as usize;
                land_area_m2[j] += land_area_m2[i];
                upstream_land_cells[j] += upstream_land_cells[i];
                incoming[j] -= 1;
                if incoming[j] == 0 {
                    ready.push_back(outlet);
                }
            }
        }
        assert_eq!(
            upstream_first.len(),
            count,
            "the filled drainage graph is acyclic"
        );
        Some(Self {
            receiver,
            filled_m,
            upstream_first,
            land_area_m2,
            upstream_land_cells,
            closed_root,
            basins,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::SURFACE_AREA_M2;

    #[test]
    fn closed_planet_carries_all_area_to_lowest_cell() {
        let mesh = Icosphere::new(2).unwrap();
        let mut bed_m = vec![100.0; mesh.cells().len()];
        bed_m[17] = 12.0;
        let drainage = Drainage::build(&mesh, &bed_m, &vec![false; bed_m.len()]).unwrap();
        assert_eq!(drainage.closed_root, Some(17));
        assert_eq!(drainage.upstream_first.last(), Some(&17));
        assert!((drainage.land_area_m2[17] / SURFACE_AREA_M2 - 1.0).abs() < 1e-12);
        assert_eq!(
            drainage.upstream_land_cells[17] as usize,
            mesh.cells().len()
        );
    }
}
