//! Icosphere topology and the cell-addressing contract.
//!
//! [`Icosphere::new`] subdivides each of the 20 icosahedron faces into
//! `frequency²` triangles: `20 × frequency²` cells and `10 × frequency² + 2`
//! vertices. Cell and vertex order intentionally matches the archived Kotlin
//! generator so legacy fixture CSVs compare cell-for-cell; do not renumber them.
//!
//! Each [`Cell`] stores three corner vertex IDs in outward winding, a normalized
//! centre direction, spherical area, and a neighbour list. The first three
//! neighbours are edge neighbours in the same winding order as the corners; any
//! further entries are cells that share a corner but no edge. Directions are
//! unit `DVec3` values in the planet-fixed right-handed frame with north on +Z;
//! lengths and areas use [`PLANET_RADIUS_M`].
//!
//! [`Icosphere::locate`] returns the containing cell and barycentric corner
//! weights. [`Icosphere::interpolate`] and [`Icosphere::visit_interpolation`]
//! are the single interpolation rule shared by climate, terrain and landscape
//! sampling, so changing either silently changes worlds.
//!
//! Handbook: `docs/03-simulation-core.md` §2.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::OnceLock;

use glam::DVec3;

use crate::PLANET_RADIUS_M;

/// Default physical grid frequency: 24,500 cells.
pub const DEFAULT_FREQUENCY: u32 = 35;
/// Highest accepted frequency; [`Icosphere::new`] rejects larger grids.
pub const MAX_FREQUENCY: u32 = 128;
const FACE_COUNT: usize = 20;
const FACE_LOOKUP_SIZE: usize = 20;

/// One spherical triangle of the physical mesh.
#[derive(Debug)]
pub struct Cell {
    /// Vertex IDs in outward winding; edge `i` joins corner `i` to `(i + 1) % 3`.
    pub corners: [u32; 3],
    /// Normalized cell-centre direction in the planet-fixed frame.
    pub center: DVec3,
    /// Spherical-excess area in m² at [`PLANET_RADIUS_M`].
    pub area_m2: f64,
    /// Edge neighbours in winding order, then additional vertex neighbours.
    neighbors: Box<[u32]>,
}

impl Cell {
    /// The three edge-adjacent cells, in the same winding order as `corners`.
    pub fn edge_neighbors(&self) -> &[u32] {
        &self.neighbors[..3]
    }

    /// All adjacent cells: three edge neighbours followed by vertex-only ones.
    pub fn neighbors(&self) -> &[u32] {
        &self.neighbors
    }
}

struct Face {
    corners: [usize; 3],
    weights: [DVec3; 3],
    normal: DVec3,
}

struct Icosahedron {
    vertices: Vec<DVec3>,
    faces: Vec<Face>,
    lookup: Box<[usize]>,
}

fn icosahedron() -> &'static Icosahedron {
    static BASE: OnceLock<Icosahedron> = OnceLock::new();
    BASE.get_or_init(|| {
        let phi = (1.0 + 5.0_f64.sqrt()) / 2.0;
        let mut vertices = Vec::with_capacity(12);
        for small in [-1.0, 1.0] {
            for large in [-phi, phi] {
                vertices.extend([
                    DVec3::new(0.0, small, large).normalize(),
                    DVec3::new(small, large, 0.0).normalize(),
                    DVec3::new(large, 0.0, small).normalize(),
                ]);
            }
        }
        let mut faces = Vec::with_capacity(FACE_COUNT);
        let adjacent = 1.0 / 5.0_f64.sqrt() - 1e-9;
        for (a, &p) in vertices.iter().enumerate() {
            for (b, &q) in vertices.iter().enumerate().skip(a + 1) {
                for (c, &r) in vertices.iter().enumerate().skip(b + 1) {
                    if p.dot(q).min(q.dot(r)).min(r.dot(p)) < adjacent {
                        continue;
                    }
                    let corners = if p.dot(q.cross(r)) > 0.0 {
                        [a, b, c]
                    } else {
                        [a, c, b]
                    };
                    let [p, q, r] = corners.map(|i| vertices[i]);
                    faces.push(Face {
                        corners,
                        weights: [q.cross(r), r.cross(p), p.cross(q)],
                        normal: (p + q + r).normalize(),
                    });
                }
            }
        }
        assert_eq!(faces.len(), FACE_COUNT);
        let size = FACE_LOOKUP_SIZE;
        let mut lookup = Vec::with_capacity(6 * size * size);
        for side in 0..6 {
            let sign = if side % 2 == 0 { 1.0 } else { -1.0 };
            for row in 0..size {
                let v = 2.0 * (row as f64 + 0.5) / size as f64 - 1.0;
                for col in 0..size {
                    let u = 2.0 * (col as f64 + 0.5) / size as f64 - 1.0;
                    let p = match side / 2 {
                        0 => DVec3::new(sign, u, v),
                        1 => DVec3::new(u, sign, v),
                        _ => DVec3::new(u, v, sign),
                    };
                    lookup.push(nearest_face(&faces, p));
                }
            }
        }
        Icosahedron {
            faces,
            vertices,
            lookup: lookup.into_boxed_slice(),
        }
    })
}

fn nearest_face(faces: &[Face], direction: DVec3) -> usize {
    let mut best = (0, f64::NEG_INFINITY);
    for (i, face) in faces.iter().enumerate() {
        let score = face.normal.dot(direction);
        if score > best.1 {
            best = (i, score);
        }
    }
    best.0
}

fn lookup_slot(p: DVec3) -> usize {
    let abs = p.abs();
    let (side, u, v, depth) = if abs.x >= abs.y && abs.x >= abs.z {
        (usize::from(p.x < 0.0), p.y, p.z, abs.x)
    } else if abs.y >= abs.z {
        (2 + usize::from(p.y < 0.0), p.x, p.z, abs.y)
    } else {
        (4 + usize::from(p.z < 0.0), p.x, p.y, abs.z)
    };
    let size = FACE_LOOKUP_SIZE;
    let index = |coord: f64| (((coord / depth + 1.0) * 0.5 * size as f64) as usize).min(size - 1);
    (side * size + index(v)) * size + index(u)
}

/// Frequency subdivision of an icosahedron, using the legacy cell and vertex order.
///
/// Build with [`Icosphere::new`]. The mesh is immutable; all simulation state is
/// stored in per-cell vectors indexed by cell ID.
#[derive(Debug)]
pub struct Icosphere {
    frequency: u32,
    cells: Vec<Cell>,
    vertices: Vec<DVec3>,
    incident: Vec<Vec<u32>>,
}

impl Icosphere {
    /// Build a mesh at `frequency`, or `None` if it is outside `1..=MAX_FREQUENCY`.
    ///
    /// Cell IDs run `0..20 × frequency²` in legacy face, row, column order.
    ///
    /// # Examples
    ///
    /// ```
    /// use terra_core::mesh::Icosphere;
    ///
    /// let mesh = Icosphere::new(2).unwrap();
    /// assert_eq!(mesh.cells().len(), 80);
    /// assert_eq!(mesh.vertices().len(), 42);
    /// assert!(Icosphere::new(0).is_none());
    /// assert!(Icosphere::new(terra_core::mesh::MAX_FREQUENCY + 1).is_none());
    /// ```
    pub fn new(frequency: u32) -> Option<Self> {
        if !(1..=MAX_FREQUENCY).contains(&frequency) {
            return None;
        }
        let base = icosahedron();
        let n = frequency as usize;
        let stride = n + 1;
        let count = FACE_COUNT * n * n;
        let mut vertices = Vec::with_capacity(count / 2 + 2);
        let mut shared = HashMap::new();
        let mut cells = Vec::with_capacity(count);

        for face in &base.faces {
            let [a, b, c] = face.corners;
            let [p, q, r] = face.corners.map(|i| base.vertices[i]);
            let mut lattice = vec![0; stride * stride];
            for row in 0..=n {
                for col in 0..=n - row {
                    let first = n - row - col;
                    let point = p * first as f64 + q * col as f64 + r * row as f64;
                    let key = match (first, col, row) {
                        (x, 0, 0) if x == n => Some(a),
                        (0, x, 0) if x == n => Some(b),
                        (0, 0, x) if x == n => Some(c),
                        (0, _, _) => Some(edge_key(b, c, row, n)),
                        (_, 0, _) => Some(edge_key(a, c, row, n)),
                        (_, _, 0) => Some(edge_key(a, b, col, n)),
                        _ => None,
                    };
                    let mut add_vertex = || {
                        let id = vertices.len() as u32;
                        vertices.push(point.normalize());
                        id
                    };
                    lattice[row * stride + col] = if let Some(key) = key {
                        *shared.entry(key).or_insert_with(add_vertex)
                    } else {
                        add_vertex()
                    };
                }
            }
            let mut add_cell = |corners: [u32; 3], u: f64, v: f64| {
                let center = (p * (n as f64 - u - v) + q * u + r * v).normalize();
                let [a, b, c] = corners.map(|i| vertices[i as usize]);
                let solid_angle = 2.0
                    * a.dot(b.cross(c))
                        .abs()
                        .atan2(1.0 + a.dot(b) + b.dot(c) + c.dot(a));
                cells.push(Cell {
                    corners,
                    center,
                    area_m2: solid_angle * PLANET_RADIUS_M.powi(2),
                    neighbors: Box::new([]),
                });
            };
            for row in 0..n {
                for col in 0..n - row {
                    let node = row * stride + col;
                    add_cell(
                        [lattice[node], lattice[node + 1], lattice[node + stride]],
                        col as f64 + 1.0 / 3.0,
                        row as f64 + 1.0 / 3.0,
                    );
                    if row + col < n - 1 {
                        add_cell(
                            [
                                lattice[node + stride + 1],
                                lattice[node + stride],
                                lattice[node + 1],
                            ],
                            col as f64 + 2.0 / 3.0,
                            row as f64 + 2.0 / 3.0,
                        );
                    }
                }
            }
        }
        let mut incident = vec![Vec::new(); vertices.len()];
        let mut edges: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
        let mut edge_neighbors = vec![[u32::MAX; 3]; count];
        for (i, cell) in cells.iter().enumerate() {
            for side in 0..3 {
                let a = cell.corners[side];
                let b = cell.corners[(side + 1) % 3];
                incident[a as usize].push(i as u32);
                let edge = (a.min(b), a.max(b));
                if let Some((other, other_side)) = edges.remove(&edge) {
                    edge_neighbors[i][side] = other as u32;
                    edge_neighbors[other][other_side] = i as u32;
                } else {
                    edges.insert(edge, (i, side));
                }
            }
        }
        assert!(edges.is_empty());
        for (i, cell) in cells.iter_mut().enumerate() {
            let mut neighbors = edge_neighbors[i].to_vec();
            for v in cell.corners {
                for &neighbor in &incident[v as usize] {
                    if neighbor != i as u32 && !neighbors.contains(&neighbor) {
                        neighbors.push(neighbor);
                    }
                }
            }
            cell.neighbors = neighbors.into_boxed_slice();
        }
        Some(Self {
            frequency,
            cells,
            vertices,
            incident,
        })
    }

    /// All cells in physical cell order.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// All shared vertices as unit directions.
    pub fn vertices(&self) -> &[DVec3] {
        &self.vertices
    }

    /// The subdivision frequency this mesh was built with.
    pub fn frequency(&self) -> u32 {
        self.frequency
    }

    /// Geological step length for this grid, in years.
    ///
    /// `min(500_000, 25_000_000 / round(sqrt(cells / 6)))`. At the default
    /// frequency 35 this is 390,625 years; smaller grids use coarser steps, so a
    /// step is not a fixed million years.
    pub fn geological_step_years(&self) -> u64 {
        (25_000_000 / (self.cells.len() as f64 / 6.0).sqrt().round() as u64).min(500_000)
    }

    /// Great-circle distance between two cell centres, in metres.
    pub fn distance_m(&self, first: usize, second: usize) -> f64 {
        let a = self.cells[first].center;
        let b = self.cells[second].center;
        a.cross(b).length().atan2(a.dot(b)) * PLANET_RADIUS_M
    }

    /// Find the containing triangle and its barycentric corner weights.
    ///
    /// The direction may be any finite nonzero vector; it is scaled internally,
    /// so its length does not matter. Returns `(cell_id, [w0, w1, w2])` where the
    /// weights correspond to `cells[cell_id].corners` and sum to 1. Face ties on
    /// the icosahedron are canonicalized. Returns `None` for a zero or
    /// non-finite direction.
    pub fn locate(&self, direction: DVec3) -> Option<(usize, [f64; 3])> {
        if direction == DVec3::ZERO || !direction.is_finite() {
            return None;
        }
        let p = direction / direction.abs().max_element();
        let base = icosahedron();
        let mut face = base.lookup[lookup_slot(p)];
        let mut weights = base.faces[face].weights.map(|axis| axis.dot(p));
        if weights.iter().any(|&weight| weight < -1e-12) {
            face = nearest_face(&base.faces, p);
            weights = base.faces[face].weights.map(|axis| axis.dot(p));
        }
        let n = self.frequency as usize;
        let inverse = n as f64 / weights.iter().sum::<f64>();
        let u = (weights[1] * inverse).clamp(0.0, n as f64);
        let v = (weights[2] * inverse).clamp(0.0, n as f64 - u);
        let row = (v as usize).min(n - 1);
        let col = (u as usize).min(n - 1 - row);
        let du = u - col as f64;
        let dv = v - row as f64;
        let flipped = col + row < n - 1 && du + dv > 1.0;
        let id = face * n * n + row * (2 * n - row) + 2 * col + usize::from(flipped);
        let barycentric = if flipped {
            [du + dv - 1.0, 1.0 - du, 1.0 - dv]
        } else {
            [1.0 - du - dv, du, dv]
        };
        Some((id, barycentric))
    }

    /// Sample an intensive (per-cell) field at `direction`.
    ///
    /// Blends the containing cell centre with shared corner averages, making the
    /// result continuous across cell edges. This is the interpolation rule used
    /// by climate, macro terrain, ice, picking and collision; do not introduce a
    /// second one. Returns `None` only for an invalid direction.
    pub fn interpolate(&self, direction: DVec3, cell_value: impl Fn(usize) -> f64) -> Option<f64> {
        let mut value = 0.0;
        self.visit_samples(direction, |i, weight| value += cell_value(i) * weight)?;
        Some(value)
    }

    pub(crate) fn visit_samples(
        &self,
        direction: DVec3,
        visit: impl FnMut(usize, f64),
    ) -> Option<()> {
        self.visit_interpolation(direction, visit).map(|_| ())
    }

    /// Visit the shared scalar interpolation weights and return the containing cell.
    ///
    /// Calls `visit(cell, weight)` for each contributing cell; weights are
    /// non-negative and sum to 1. [`Icosphere::interpolate`] is implemented on
    /// top of this, so both entry points must stay consistent.
    pub fn visit_interpolation(
        &self,
        direction: DVec3,
        mut visit: impl FnMut(usize, f64),
    ) -> Option<usize> {
        let (id, weights) = self.locate(direction)?;
        let center = weights.into_iter().fold(f64::INFINITY, f64::min).max(0.0);
        visit(id, 3.0 * center);
        for (weight, corner) in weights.into_iter().zip(self.cells[id].corners) {
            let share = (weight - center).max(0.0);
            if share > 0.0 {
                let cells = &self.incident[corner as usize];
                let weight = share / cells.len() as f64;
                for &i in cells {
                    visit(i as usize, weight);
                }
            }
        }
        Some(id)
    }
}

fn edge_key(a: usize, b: usize, weight_of_b: usize, n: usize) -> usize {
    let weight_of_higher = if b > a { weight_of_b } else { n - weight_of_b };
    12 + (a.min(b) * 12 + a.max(b)) * (n + 1) + weight_of_higher
}

/// Total surface area of the planet sphere, in m².
pub const SURFACE_AREA_M2: f64 = 4.0 * PI * PLANET_RADIUS_M * PLANET_RADIUS_M;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spherical_cells_close_and_locate() {
        for f in [1, 2, 8, 35] {
            let mesh = Icosphere::new(f).unwrap();
            let count = 20 * (f * f) as usize;
            assert_eq!(mesh.cells.len(), count);
            assert_eq!(mesh.vertices.len(), count / 2 + 2);
            let mut area_m2 = 0.0;
            for (i, cell) in mesh.cells.iter().enumerate() {
                let [a, b, c] = cell.corners.map(|vertex| mesh.vertices[vertex as usize]);
                assert!(a.dot(b.cross(c)) > 0.0);
                area_m2 += cell.area_m2;
                for &neighbor in cell.edge_neighbors() {
                    assert!(
                        mesh.cells[neighbor as usize]
                            .edge_neighbors()
                            .contains(&(i as u32))
                    );
                }
                assert_eq!(mesh.locate(cell.center).unwrap().0, i);
                assert!(
                    (mesh.interpolate(cell.center, |j| j as f64).unwrap() - i as f64).abs() < 1e-7
                );
            }
            assert!((area_m2 / SURFACE_AREA_M2 - 1.0).abs() < 1e-12);
        }
        assert_eq!(Icosphere::new(35).unwrap().geological_step_years(), 390_625);
    }
}
