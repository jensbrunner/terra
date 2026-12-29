//! How cells lie on the sphere: six square faces of `n` cells a side (`cube.rs`), numbered face by
//! face, row by row. Every field of the planet is a list in this order.
//!
//! [`Cells`] numbers the cells alone. [`Padded`] adds a gutter of [`GUTTER`] cells around each
//! face, filled from the neighbouring faces, so that filtered lookups never see a seam: the form in
//! which fields go to the graphics card.

use glam::{DVec2, DVec3};
use rayon::prelude::*;

use crate::{PLANET_RADIUS_M, cube};

/// Cells outside each face edge of a padded field.
pub const GUTTER: usize = 2;

/// The eight neighbours of a cell: four across edges, then four across corners.
pub const STEPS: [(isize, isize); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

/// The cells of a sphere with so many along a face edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells(pub usize);

impl Cells {
    pub fn count(self) -> usize {
        6 * self.0 * self.0
    }

    /// Face, column and row of a cell.
    pub fn split(self, i: usize) -> (usize, usize, usize) {
        let n = self.0;
        (i / (n * n), i % n, i / n % n)
    }

    pub fn at(self, face: usize, x: usize, y: usize) -> usize {
        (face * self.0 + y) * self.0 + x
    }

    /// Face coordinate, -1..1 across the face, of the middle of a column or row. Columns beyond the
    /// face have coordinates beyond it.
    pub fn coordinate(self, column: isize) -> f64 {
        (column as f64 + 0.5) / self.0 as f64 * 2.0 - 1.0
    }

    /// The middle of the cell at a column and row of a face, or beyond its edges.
    pub fn direction_at(self, face: usize, x: isize, y: isize) -> DVec3 {
        cube::direction(face, DVec2::new(self.coordinate(x), self.coordinate(y)))
    }

    pub fn direction(self, i: usize) -> DVec3 {
        let (face, x, y) = self.split(i);
        self.direction_at(face, x as isize, y as isize)
    }

    /// Column or row of a face coordinate.
    fn column(self, t: f64) -> usize {
        (((t * 0.5 + 0.5) * self.0 as f64) as usize).min(self.0 - 1)
    }

    /// The cell a face coordinate lies in.
    pub fn on_face(self, face: usize, uv: DVec2) -> usize {
        self.at(face, self.column(uv.x), self.column(uv.y))
    }

    /// The cell a direction points into.
    pub fn index(self, d: DVec3) -> usize {
        let (face, uv) = cube::locate(d);
        self.on_face(face, uv)
    }

    /// Neighbour `k` of [`STEPS`], across face edges too.
    pub fn neighbor(self, i: usize, k: usize) -> usize {
        let (face, x, y) = self.split(i);
        let (x, y) = (x as isize + STEPS[k].0, y as isize + STEPS[k].1);
        let n = self.0 as isize;
        if x >= 0 && y >= 0 && x < n && y < n {
            return self.at(face, x as usize, y as usize);
        }
        self.index(self.direction_at(face, x, y))
    }

    /// A cell of average size, square kilometres.
    pub fn mean_km2(self) -> f32 {
        let radius = PLANET_RADIUS_M / 1000.0;
        (4.0 * std::f64::consts::PI * radius.powi(2) / self.count() as f64) as f32
    }

    /// Metres along the side of a cell at the middle of a face.
    pub fn width_m(self) -> f64 {
        PLANET_RADIUS_M * std::f64::consts::FRAC_PI_2 / self.0 as f64
    }

    /// Average of each block of four cells, on a sphere of half as many along an edge.
    pub fn halve(self, field: &[f32]) -> Vec<f32> {
        let half = Cells(self.0 / 2);
        (0..half.count())
            .into_par_iter()
            .map(|i| {
                let (face, x, y) = half.split(i);
                let at = |dx: usize, dy: usize| field[self.at(face, 2 * x + dx, 2 * y + dy)];
                (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) * 0.25
            })
            .collect()
    }

    /// A smooth field, taken at the cells of a finer or coarser sphere.
    pub fn resize(self, field: &[f32], to: Cells) -> Vec<f32> {
        let padded = Padded(self.0);
        let map = padded.pad(field);
        (0..to.count())
            .into_par_iter()
            .map(|i| padded.sample(&map, to.direction(i)))
            .collect()
    }
}

/// The same cells with a gutter around every face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Padded(pub usize);

impl Padded {
    /// Cells along a face edge, gutter and all.
    pub fn stride(self) -> usize {
        self.0 + 2 * GUTTER
    }

    pub fn count(self) -> usize {
        6 * self.stride() * self.stride()
    }

    /// Where the cell at a column and row of a face is stored; the gutter has negative ones.
    pub fn at(self, face: usize, x: isize, y: isize) -> usize {
        let s = self.stride() as isize;
        ((face as isize * s + y + GUTTER as isize) * s + x + GUTTER as isize) as usize
    }

    /// Face, column and row of a stored cell.
    pub fn split(self, i: usize) -> (usize, isize, isize) {
        let s = self.stride();
        let inside = |v: usize| v as isize - GUTTER as isize;
        (i / (s * s), inside(i % s), inside(i / s % s))
    }

    /// Where the cell a face coordinate lies in is stored.
    pub fn on_face(self, face: usize, uv: DVec2) -> usize {
        let cell = Cells(self.0);
        self.at(face, cell.column(uv.x) as isize, cell.column(uv.y) as isize)
    }

    /// Pad a field, taking the gutter from the cells of the faces next door.
    pub fn gather<T: Copy + Send + Sync>(self, field: &[T]) -> Vec<T> {
        let cells = Cells(self.0);
        (0..self.count())
            .into_par_iter()
            .map(|i| {
                let (face, x, y) = self.split(i);
                let n = self.0 as isize;
                if x >= 0 && y >= 0 && x < n && y < n {
                    field[cells.at(face, x as usize, y as usize)]
                } else {
                    field[cells.index(cells.direction_at(face, x, y))]
                }
            })
            .collect()
    }

    /// Pad a smooth field: the gutter is interpolated on the faces next door.
    pub fn pad(self, field: &[f32]) -> Vec<f32> {
        let cells = Cells(self.0);
        let n = self.0 as f64;
        (0..self.count())
            .into_par_iter()
            .map(|i| {
                let (face, x, y) = self.split(i);
                let inside = |v: isize| v >= 0 && v < self.0 as isize;
                if inside(x) && inside(y) {
                    return field[cells.at(face, x as usize, y as usize)];
                }
                let (face, uv) = cube::locate(cells.direction_at(face, x, y));
                let p = ((uv * 0.5 + 0.5) * n - 0.5).clamp(DVec2::ZERO, DVec2::splat(n - 1.0));
                let b = p.floor().min(DVec2::splat(n - 2.0));
                let f = (p - b).as_vec2();
                let at = |dx: usize, dy: usize| {
                    field[cells.at(face, b.x as usize + dx, b.y as usize + dy)]
                };
                let row = |dy| at(0, dy) * (1.0 - f.x) + at(1, dy) * f.x;
                row(0) * (1.0 - f.y) + row(1) * f.y
            })
            .collect()
    }

    /// The cells without their gutter.
    pub fn strip<T: Copy + Send + Sync>(self, padded: &[T]) -> Vec<T> {
        let cells = Cells(self.0);
        (0..cells.count())
            .into_par_iter()
            .map(|i| {
                let (face, x, y) = cells.split(i);
                padded[self.at(face, x as isize, y as isize)]
            })
            .collect()
    }

    /// Uniform cubic B-spline of a padded field; smooth to the second derivative.
    pub fn sample(self, field: &[f32], d: DVec3) -> f32 {
        let (face, uv) = cube::locate(d);
        let stride = self.stride();
        let p = (uv * 0.5 + 0.5) * self.0 as f64 - 0.5;
        let base = p.floor();
        let f = (p - base).as_vec2();
        let weights = |t: f32| {
            let s = 1.0 - t;
            [
                s * s * s / 6.0,
                (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
                (3.0 * s * s * s - 6.0 * s * s + 4.0) / 6.0,
                t * t * t / 6.0,
            ]
        };
        let (wx, wy) = (weights(f.x), weights(f.y));
        let mut sum = 0.0;
        for (j, wy) in wy.iter().enumerate() {
            for (i, wx) in wx.iter().enumerate() {
                let x = (base.x as isize - 1 + i as isize + GUTTER as isize)
                    .clamp(0, stride as isize - 1) as usize;
                let y = (base.y as isize - 1 + j as isize + GUTTER as isize)
                    .clamp(0, stride as isize - 1) as usize;
                sum += wx * wy * field[(face * stride + y) * stride + x];
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_and_their_neighbours_find_each_other() {
        let cells = Cells(8);
        for i in 0..cells.count() {
            assert_eq!(cells.index(cells.direction(i)), i);
            for k in 0..4 {
                let j = cells.neighbor(i, k);
                assert!((0..4).any(|k| cells.neighbor(j, k) == i), "{i} {j}");
            }
        }
    }

    #[test]
    fn a_padded_field_strips_back_to_itself() {
        let cells = Cells(8);
        let padded = Padded(8);
        let field: Vec<f32> = (0..cells.count())
            .map(|i| cells.direction(i).z as f32)
            .collect();
        let whole = padded.pad(&field);
        assert_eq!(padded.strip(&whole), field);
        assert_eq!(padded.strip(&padded.gather(&field)), field);
        // The gutter carries on where the face ends.
        let beyond = whole[padded.at(0, 8, 3)];
        let edge = whole[padded.at(0, 7, 3)];
        assert!((beyond - edge).abs() < 0.3);
        let sampled = padded.sample(&whole, cells.direction(5));
        assert!((sampled - field[5]).abs() < 0.1);
    }
}
