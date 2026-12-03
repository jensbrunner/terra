use std::sync::Arc;

use glam::DVec3;

use crate::{PLANET_RADIUS_M, mesh::Icosphere};

pub(super) struct Grid {
    pub mesh: Arc<Icosphere>,
    pub area: Vec<f64>,
    pub position: Vec<DVec3>,
    pub east: Vec<DVec3>,
    pub north: Vec<DVec3>,
    pub neighbor: Vec<usize>,
    pub conductance: Vec<f64>,
    gradient_east: Vec<f64>,
    gradient_north: Vec<f64>,
}

impl Grid {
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
