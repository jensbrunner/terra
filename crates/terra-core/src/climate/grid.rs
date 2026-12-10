//! Derived finite-volume grid for climate transport.
//!
//! [`Grid`] adds to the physical mesh the cell area, a local east/north tangent
//! frame, three edge neighbours and an edge conductance (edge length / centre
//! distance, dimensionless). [`Grid::gradient`] is a least-squares tangential
//! gradient over the three edge neighbours, in field units per metre along
//! east/north. Areas are m² and positions are unit directions.
//!
//! This is the climate grid, not cube-sphere addressing; it has one entry per
//! physical [`crate::mesh::Icosphere`] cell.

use std::sync::Arc;

use glam::DVec3;

use crate::{PLANET_RADIUS_M, mesh::Icosphere};

/// One entry per physical cell: geometry, neighbours and edge conductance.
pub(super) struct Grid {
    /// Physical mesh this grid was built from.
    pub mesh: Arc<Icosphere>,
    /// Cell area in m², in physical cell order.
    pub area: Vec<f64>,
    /// Unit cell-centre directions.
    pub position: Vec<DVec3>,
    /// Unit east tangent at each cell (`Z × p`, or `+Y` at the poles).
    pub east: Vec<DVec3>,
    /// Unit north tangent at each cell (`p × east`).
    pub north: Vec<DVec3>,
    /// Three edge neighbours per cell, flattened as `3 * cell + edge`.
    pub neighbor: Vec<usize>,
    /// Edge length / centre distance, flattened like `neighbor`.
    pub conductance: Vec<f64>,
    /// Least-squares east-gradient coefficients, flattened like `neighbor`.
    gradient_east: Vec<f64>,
    /// Least-squares north-gradient coefficients, flattened like `neighbor`.
    gradient_north: Vec<f64>,
}

impl Grid {
    /// Build the grid and precompute edge geometry from a valid mesh.
    pub fn new(mesh: Arc<Icosphere>) -> Self {
        let count = mesh.cells().len();
        let position: Vec<_> = mesh.cells().iter().map(|cell| cell.center).collect();
        let east: Vec<_> = position
            .iter()
            .map(|p| {
                let horizontal = p.x.hypot(p.y);
                if horizontal > 1e-12 {
                    DVec3::new(-p.y, p.x, 0.0) / horizontal
                } else {
                    DVec3::Y
                }
            })
            .collect();
        let north: Vec<_> = position
            .iter()
            .zip(&east)
            .map(|(p, east)| p.cross(*east))
            .collect();
        let mut grid = Self {
            area: mesh.cells().iter().map(|cell| cell.area_m2).collect(),
            position,
            east,
            north,
            neighbor: Vec::with_capacity(3 * count),
            conductance: Vec::with_capacity(3 * count),
            gradient_east: Vec::with_capacity(3 * count),
            gradient_north: Vec::with_capacity(3 * count),
            mesh,
        };
        for (i, cell) in grid.mesh.cells().iter().enumerate() {
            let mut x = [0.0; 3];
            let mut y = [0.0; 3];
            let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
            for (edge, &neighbor) in cell.edge_neighbors().iter().enumerate() {
                let j = neighbor as usize;
                grid.neighbor.push(j);
                let offset = (grid.position[j] - grid.position[i]) * PLANET_RADIUS_M;
                x[edge] = offset.dot(grid.east[i]);
                y[edge] = offset.dot(grid.north[i]);
                xx += x[edge] * x[edge];
                xy += x[edge] * y[edge];
                yy += y[edge] * y[edge];
                let a = grid.mesh.vertices()[cell.corners[edge] as usize];
                let b = grid.mesh.vertices()[cell.corners[(edge + 1) % 3] as usize];
                grid.conductance.push(
                    a.cross(b).length().atan2(a.dot(b)) * PLANET_RADIUS_M
                        / grid.mesh.distance_m(i, j),
                );
            }
            let determinant = xx * yy - xy * xy;
            for edge in 0..3 {
                grid.gradient_east
                    .push((yy * x[edge] - xy * y[edge]) / determinant);
                grid.gradient_north
                    .push((xx * y[edge] - xy * x[edge]) / determinant);
            }
        }
        grid
    }

    /// Least-squares east/north gradient of a per-cell field at `tile`.
    ///
    /// Returns `(d/d_east, d/d_north)` in field units per metre. The stencil uses
    /// only the three edge neighbours, matching the diffusion operator.
    pub fn gradient(&self, field: &[f64], tile: usize) -> (f64, f64) {
        let (mut east, mut north) = (0.0, 0.0);
        for i in 3 * tile..3 * tile + 3 {
            let delta = field[self.neighbor[i]] - field[tile];
            east += self.gradient_east[i] * delta;
            north += self.gradient_north[i] * delta;
        }
        (east, north)
    }
}
