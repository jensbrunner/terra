//! Cells of a cube sphere, about equal in size, with neighbours across face edges.

use glam::{DVec2, Vec3};
use rayon::prelude::*;

use crate::cube;

pub struct Grid {
    /// Cells along a face edge.
    pub n: usize,
    pub out: Vec<Vec3>,
    /// Steradians.
    pub area: Vec<f32>,
    /// Four edge neighbours, then four corner neighbours.
    pub next: Vec<[u32; 8]>,
}

const STEPS: [(isize, isize); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

/// Arc tangent of `|x| <= 1` in units of a quarter pi, to about 1e-5.
fn slant(x: f32) -> f32 {
    let s = x * x;
    x * (1.273_069_2
        + s * (-0.420_550_4 + s * (0.229_362_6 + s * (-0.108_436_2 + s * 0.026_528_2))))
}

fn face_of(d: Vec3) -> (usize, f32, f32) {
    let a = d.abs();
    let (face, x, y, z) = if a.x >= a.y && a.x >= a.z {
        if d.x < 0.0 {
            (1, -d.y, d.z, a.x)
        } else {
            (0, d.y, d.z, a.x)
        }
    } else if a.y >= a.z {
        if d.y < 0.0 {
            (3, d.x, d.z, a.y)
        } else {
            (2, -d.x, d.z, a.y)
        }
    } else if d.z < 0.0 {
        (5, d.y, d.x, a.z)
    } else {
        (4, d.y, -d.x, a.z)
    };
    (face, slant(x / z), slant(y / z))
}

impl Grid {
    pub fn new(n: usize) -> Self {
        let place = |i: isize| (i as f64 + 0.5) / n as f64 * 2.0 - 1.0;
        let split = |i: usize| (i / (n * n), i / n % n, i % n);
        let count = 6 * n * n;
        let out: Vec<Vec3> = (0..count)
            .map(|i| {
                let (face, y, x) = split(i);
                cube::direction(face, DVec2::new(place(x as isize), place(y as isize))).as_vec3()
            })
            .collect();
        let mut grid = Self {
            n,
            out,
            area: Vec::new(),
            next: Vec::new(),
        };
        grid.next = (0..count)
            .into_par_iter()
            .map(|i| {
                let (face, y, x) = split(i);
                STEPS.map(|(dx, dy)| {
                    let (x, y) = (x as isize + dx, y as isize + dy);
                    let inside = |v: isize| v >= 0 && v < n as isize;
                    if inside(x) && inside(y) {
                        ((face * n + y as usize) * n + x as usize) as u32
                    } else {
                        let d = cube::direction(face, DVec2::new(place(x), place(y)));
                        grid.index(d.as_vec3()) as u32
                    }
                })
            })
            .collect();
        grid.area = (0..count)
            .map(|i| {
                let (_, y, x) = split(i);
                let t = |v: usize| (place(v as isize) * std::f64::consts::FRAC_PI_4).tan();
                let (a, b) = (t(x), t(y));
                let step = std::f64::consts::FRAC_PI_2 / n as f64;
                ((1.0 + a * a) * (1.0 + b * b) / (1.0 + a * a + b * b).powf(1.5) * step * step)
                    as f32
            })
            .collect();
        grid
    }

    pub fn len(&self) -> usize {
        self.out.len()
    }

    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// Width of a cell in radians.
    pub fn step(&self) -> f32 {
        std::f32::consts::FRAC_PI_2 / self.n as f32
    }

    pub fn index(&self, d: Vec3) -> usize {
        let (face, u, v) = face_of(d);
        let at = |t: f32| (((t * 0.5 + 0.5) * self.n as f32) as usize).min(self.n - 1);
        (face * self.n + at(v)) * self.n + at(u)
    }

    /// The four cells around a direction and their bilinear weights.
    pub fn around(&self, d: Vec3) -> [(usize, f32); 4] {
        let (face, u, v) = face_of(d);
        let n = self.n as f32;
        let (x, y) = ((u * 0.5 + 0.5) * n - 0.5, (v * 0.5 + 0.5) * n - 0.5);
        let (bx, by) = (x.floor(), y.floor());
        let (fx, fy) = (x - bx, y - by);
        let last = self.n as isize - 1;
        let at = |dx: isize, dy: isize| {
            let (x, y) = (bx as isize + dx, by as isize + dy);
            let (cx, cy) = (x.clamp(0, last), y.clamp(0, last));
            let home = (face * self.n + cy as usize) * self.n + cx as usize;
            let step = (x - cx, y - cy);
            if step == (0, 0) {
                return home;
            }
            let k = STEPS.iter().position(|s| *s == step).unwrap_or(0);
            self.next[home][k] as usize
        };
        [
            (at(0, 0), (1.0 - fx) * (1.0 - fy)),
            (at(1, 0), fx * (1.0 - fy)),
            (at(0, 1), (1.0 - fx) * fy),
            (at(1, 1), fx * fy),
        ]
    }

    pub fn sample(&self, field: &[f32], d: Vec3) -> f32 {
        self.around(d).iter().map(|&(i, w)| field[i] * w).sum()
    }

    /// Even out a field, moving only between cells `open` allows. Keeps the total.
    pub fn spread(&self, field: &mut Vec<f32>, passes: usize, open: impl Fn(usize) -> bool + Sync) {
        for _ in 0..passes {
            *field = (0..self.len())
                .into_par_iter()
                .map(|i| {
                    if !open(i) {
                        return field[i];
                    }
                    let gain: f32 = self.next[i][..4]
                        .iter()
                        .map(|&j| j as usize)
                        .filter(|&j| open(j))
                        .map(|j| field[j] - field[i])
                        .sum();
                    field[i] + gain * 0.2
                })
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_find_themselves_and_cover_the_sphere() {
        let grid = Grid::new(24);
        for (i, d) in grid.out.iter().enumerate() {
            assert_eq!(grid.index(*d), i);
            let near: f32 = grid
                .around(*d)
                .iter()
                .filter(|c| c.0 == i)
                .map(|c| c.1)
                .sum();
            assert!(near > 0.98, "cell {i}: {near}");
        }
        let total: f32 = grid.area.iter().sum();
        assert!((total - 4.0 * std::f32::consts::PI).abs() < 0.01, "{total}");
    }

    #[test]
    fn neighbours_are_near_and_mutual() {
        let grid = Grid::new(16);
        for (i, next) in grid.next.iter().enumerate() {
            for &j in &next[..4] {
                assert!(grid.out[i].dot(grid.out[j as usize]) > (grid.step() * 1.6).cos());
                assert!(grid.next[j as usize].contains(&(i as u32)));
            }
        }
    }
}
