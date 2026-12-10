//! Seasonal heat balance with a geometric multigrid preconditioner.
//!
//! Each cell's annual cycle is three harmonics: mean, cosine and sine
//! (`Harmonic`). The implicit operator couples diffusion between cells with a
//! storage term; [`Heat::solve`] assembles insolation, albedo and CO₂ forcing,
//! then solves all four seasons. `solar` is W/m² per cell per season from a
//! 1361 W/m² constant with daily-mean geometry and ±23.44° obliquity.
//!
//! Heat capacity is 1.4e7 J/m²/K on land and 1.46e8 over water; ocean heat
//! exchange is gated by sill depth. Longwave loss is 205 W/m² and CO₂ forcing is
//! `5.35 × ln(ppm / 280)`. The solver tolerates 0.025 W/m² and asserts that
//! residual if it fails to converge. Coarsening halves the icosphere frequency
//! and stops at frequency 2.
//!
//! Handbook: `docs/03-simulation-core.md` §6.

use std::f64::consts::{PI, TAU};

use crate::mesh::Icosphere;

use super::{Grid, SEASON_SECONDS, SEASONS, SeasonBoundary, YEAR_SECONDS, solar_season};

const DAMPING: f64 = 2.1;
const TOLERANCE: f64 = 0.025;
/// Mean, cosine and sine coefficients of one annual harmonic.
type Harmonic = [f64; 3];

struct Operator {
    neighbors: Vec<usize>,
    offset: Vec<usize>,
    exchange: Vec<f64>,
    storage: Vec<f64>,
    diagonal: Vec<f64>,
    smoother: Vec<Harmonic>,
}

impl Operator {
    fn new(neighbors: Vec<usize>, offset: Vec<usize>) -> Self {
        let count = offset.len() - 1;
        Self {
            exchange: vec![0.0; neighbors.len()],
            neighbors,
            offset,
            storage: vec![0.0; count],
            diagonal: vec![0.0; count],
            smoother: vec![[0.0; 3]; count],
        }
    }

    fn rebuild_diagonal(&mut self) {
        for i in 0..self.storage.len() {
            let mut d = DAMPING;
            for &edge in &self.exchange[self.offset[i]..self.offset[i + 1]] {
                d += edge;
            }
            self.diagonal[i] = d;
            let w = self.storage[i];
            let norm = d * d + w * w;
            self.smoother[i] = [0.72 / d, 0.72 * d / norm, 0.72 * w / norm];
        }
    }

    fn apply(&self, field: &[Harmonic], result: &mut [Harmonic]) {
        for (i, out) in result.iter_mut().enumerate() {
            let [avg, cos, sin] = field[i];
            let d = self.diagonal[i];
            let mut m = d * avg;
            let mut c = d * cos;
            let mut s = d * sin;
            for edge in self.offset[i]..self.offset[i + 1] {
                let [a, b, f] = field[self.neighbors[edge]];
                let w = self.exchange[edge];
                m -= w * a;
                c -= w * b;
                s -= w * f;
            }
            *out = [m, c + self.storage[i] * sin, s - self.storage[i] * cos];
        }
    }

    fn smooth(&self, rhs: &[Harmonic], result: &mut [Harmonic]) {
        for ((out, &[mean, cos, sin]), &[a, b, c]) in result.iter_mut().zip(rhs).zip(&self.smoother)
        {
            *out = [a * mean, b * cos - c * sin, b * sin + c * cos];
        }
    }

    fn correct(&self, rhs: &[Harmonic], applied: &[Harmonic], result: &mut [Harmonic]) {
        for (((out, src), applied), &[a, b, c]) in
            result.iter_mut().zip(rhs).zip(applied).zip(&self.smoother)
        {
            let [mean, cos, sin] = difference(*src, *applied);
            out[0] += a * mean;
            out[1] += b * cos - c * sin;
            out[2] += b * sin + c * cos;
        }
    }
}

struct Level {
    operator: Operator,
    group: Vec<usize>,
    restriction: Vec<f64>,
    edge_targets: Vec<Option<usize>>,
    edge_weights: Vec<f64>,
    rhs: Vec<Harmonic>,
    solution: Vec<Harmonic>,
    applied: Vec<Harmonic>,
}

impl Level {
    fn new(
        mesh: &Icosphere,
        fine: &Icosphere,
        fine_area: &[f64],
        fine_operator: &Operator,
    ) -> (Self, Vec<f64>) {
        let count = mesh.cells().len();
        let group: Vec<_> = fine
            .cells()
            .iter()
            .map(|cell| mesh.locate(cell.center).unwrap().0)
            .collect();
        let mut neighbors = vec![Vec::new(); count];
        let mut area = vec![0.0; count];
        for (i, &g) in group.iter().enumerate() {
            area[g] += fine_area[i];
            for edge in fine_operator.offset[i]..fine_operator.offset[i + 1] {
                let j = group[fine_operator.neighbors[edge]];
                if g != j && !neighbors[g].contains(&j) {
                    neighbors[g].push(j);
                }
            }
        }
        let mut offset = Vec::with_capacity(count + 1);
        let mut edges = Vec::new();
        for neighbors in neighbors {
            offset.push(edges.len());
            edges.extend(neighbors);
        }
        offset.push(edges.len());
        let restriction: Vec<_> = group
            .iter()
            .enumerate()
            .map(|(i, &g)| fine_area[i] / area[g])
            .collect();
        let spacing_scale = f64::from(mesh.frequency()) / f64::from(fine.frequency());
        let mut edge_targets = vec![None; fine_operator.neighbors.len()];
        let mut edge_weights = vec![0.0; fine_operator.neighbors.len()];
        for (i, &g) in group.iter().enumerate() {
            for edge in fine_operator.offset[i]..fine_operator.offset[i + 1] {
                let j = group[fine_operator.neighbors[edge]];
                if g != j {
                    edge_targets[edge] =
                        (offset[g]..offset[g + 1]).find(|&index| edges[index] == j);
                    edge_weights[edge] = restriction[i] * spacing_scale;
                }
            }
        }
        let level = Self {
            operator: Operator::new(edges, offset),
            group,
            restriction,
            edge_targets,
            edge_weights,
            rhs: vec![[0.0; 3]; count],
            solution: vec![[0.0; 3]; count],
            applied: vec![[0.0; 3]; count],
        };
        (level, area)
    }

    fn rebuild(&mut self, fine: &Operator) {
        self.operator.storage.fill(0.0);
        self.operator.exchange.fill(0.0);
        for (i, &group) in self.group.iter().enumerate() {
            self.operator.storage[group] += fine.storage[i] * self.restriction[i];
        }
        for (i, &target) in self.edge_targets.iter().enumerate() {
            if let Some(target) = target {
                self.operator.exchange[target] += fine.exchange[i] * self.edge_weights[i];
            }
        }
        self.operator.rebuild_diagonal();
    }
}

struct Preconditioner {
    levels: Vec<Level>,
    applied: Vec<Harmonic>,
}

impl Preconditioner {
    fn new(grid: &Grid, op: &Operator) -> Self {
        let mut levels: Vec<Level> = Vec::new();
        let mut fine_area = grid.area.clone();
        let mut mesh = None;
        while mesh.as_ref().unwrap_or(grid.mesh.as_ref()).frequency() > 2 {
            let fine = mesh.as_ref().unwrap_or(grid.mesh.as_ref());
            let coarse = Icosphere::new(fine.frequency() / 2).unwrap();
            let fine_op = levels.last().map_or(op, |level| &level.operator);
            let (level, area) = Level::new(&coarse, fine, &fine_area, fine_op);
            mesh = Some(coarse);
            fine_area = area;
            levels.push(level);
        }
        Self {
            levels,
            applied: vec![[0.0; 3]; grid.area.len()],
        }
    }

    fn rebuild(&mut self, op: &Operator) {
        let mut fine = op;
        for level in &mut self.levels {
            level.rebuild(fine);
            fine = &level.operator;
        }
    }

    fn apply(&mut self, op: &Operator, rhs: &[Harmonic], result: &mut [Harmonic]) {
        op.smooth(rhs, result);
        if !self.levels.is_empty() {
            op.apply(result, &mut self.applied);
            Self::coarse_correct(&mut self.levels, rhs, &self.applied, result);
            op.apply(result, &mut self.applied);
            op.correct(rhs, &self.applied, result);
        }
    }

    fn coarse_correct(
        levels: &mut [Level],
        rhs: &[Harmonic],
        applied: &[Harmonic],
        result: &mut [Harmonic],
    ) {
        let (level, child) = levels.split_first_mut().unwrap();
        level.rhs.fill([0.0; 3]);
        for (i, &group) in level.group.iter().enumerate() {
            add(
                &mut level.rhs[group],
                difference(rhs[i], applied[i]),
                level.restriction[i],
            );
        }
        level.operator.smooth(&level.rhs, &mut level.solution);
        level.operator.apply(&level.solution, &mut level.applied);
        if child.is_empty() {
            for pass in 0..4 {
                level
                    .operator
                    .correct(&level.rhs, &level.applied, &mut level.solution);
                if pass < 3 {
                    level.operator.apply(&level.solution, &mut level.applied);
                }
            }
        } else {
            Self::coarse_correct(child, &level.rhs, &level.applied, &mut level.solution);
            level.operator.apply(&level.solution, &mut level.applied);
            level
                .operator
                .correct(&level.rhs, &level.applied, &mut level.solution);
        }
        for (i, &group) in level.group.iter().enumerate() {
            add(&mut result[i], level.solution[group], 1.0);
        }
    }
}

/// Seasonal heat solver and its reusable multigrid state.
pub(super) struct Heat {
    operator: Operator,
    preconditioner: Preconditioner,
    /// Daily-mean insolation in W/m² per cell per season.
    pub solar: Vec<[f64; SEASONS]>,
    rhs: Vec<Harmonic>,
    solution: Vec<Harmonic>,
    workspace: [Vec<Harmonic>; 7],
    /// Last solved energy-balance residual in W/m².
    pub residual: f64,
}

impl Heat {
    /// Build the operator, multigrid hierarchy and per-cell seasonal insolation.
    pub fn new(grid: &Grid) -> Self {
        let count = grid.area.len();
        let op = Operator::new(grid.neighbor.clone(), (0..=count).map(|i| i * 3).collect());
        let preconditioner = Preconditioner::new(grid, &op);
        let solar = grid
            .position
            .iter()
            .map(|p| {
                std::array::from_fn(|season| {
                    (0..3)
                        .map(|month| {
                            let phase =
                                (season as f64 + (f64::from(month) + 0.5) / 3.0) * SEASON_SECONDS;
                            let declination = 23.44_f64.to_radians().sin() * solar_season(phase);
                            1361.0 * daily_sun(p.z, p.x.hypot(p.y), declination) / 3.0
                        })
                        .sum()
                })
            })
            .collect();
        Self {
            operator: op,
            preconditioner,
            solar,
            rhs: vec![[0.0; 3]; count],
            solution: vec![[0.0; 3]; count],
            workspace: std::array::from_fn(|_| vec![[0.0; 3]; count]),
            residual: 0.0,
        }
    }

    /// Solve the seasonal heat balance and write temperatures in °C.
    ///
    /// `bed_m` is negative over ocean; `elevation_m` includes lakes and grounded
    /// ice; `boundary` supplies per-season albedo, evaporation and lake depth.
    /// The result adds a `-0.006 °C/m` lapse correction. The number of solver
    /// iterations scales with grid frequency (`10 + 5 × frequency`).
    ///
    /// # Panics
    ///
    /// Panics if the energy-balance residual does not fall to the 0.025 W/m²
    /// tolerance after the retry cycles.
    pub fn solve(
        &mut self,
        grid: &Grid,
        bed_m: &[f64],
        elevation_m: &[f64],
        boundary: &[SeasonBoundary; SEASONS],
        carbon_ppm: f64,
        temperatures: [&mut [f64]; SEASONS],
    ) {
        let forcing = 5.35 * (carbon_ppm / 280.0).ln();
        let phase: [_; SEASONS] =
            std::array::from_fn(|i| ((i as f64 + 0.5) * TAU / SEASONS as f64).sin_cos());
        for (i, &bed) in bed_m.iter().enumerate() {
            let wet = if bed < 0.0 {
                1.0
            } else {
                boundary
                    .iter()
                    .filter(|season| season.lake_depth_m[i] > 0.0)
                    .count() as f64
                    / SEASONS as f64
            };
            self.operator.storage[i] = TAU / YEAR_SECONDS * (1.4e7 + 1.46e8 * wet);
            for edge in 3 * i..3 * i + 3 {
                let sill = (-bed).min(-bed_m[grid.neighbor[edge]]);
                let ocean = 2.8e13 * (sill / 250.0).clamp(0.0, 1.0);
                self.operator.exchange[edge] =
                    (2.3e13 + ocean) * grid.conductance[edge] / grid.area[i];
            }
            let mut src = [0.0; 3];
            for (season, &(sin, cos)) in phase.iter().enumerate() {
                let absorbed = (1.0 - boundary[season].albedo[i]) * self.solar[i][season];
                src[0] += (absorbed - 205.0 + forcing) / SEASONS as f64;
                src[1] += 2.0 * absorbed * cos / SEASONS as f64;
                src[2] += 2.0 * absorbed * sin / SEASONS as f64;
            }
            self.rhs[i] = src;
        }
        self.operator.rebuild_diagonal();
        self.preconditioner.rebuild(&self.operator);
        self.solve_balance(10 + 5 * grid.mesh.frequency());
        for (season, temperature) in temperatures.into_iter().enumerate() {
            let (sin, cos) = phase[season];
            for (i, out) in temperature.iter_mut().enumerate() {
                let [mean, a, b] = self.solution[i];
                *out = mean + a * cos + b * sin - 0.006 * elevation_m[i];
            }
        }
    }

    fn solve_balance(&mut self, iterations: u32) {
        let op = &self.operator;
        let rhs = &self.rhs;
        let solution = &mut self.solution;
        let pc = &mut self.preconditioner;
        let [balance, residual, shadow, direction, image, next, update] = &mut self.workspace;
        let tolerance_squared = 3.0 * rhs.len() as f64 * TOLERANCE.powi(2);
        pc.apply(op, rhs, solution);
        op.apply(solution, balance);
        for _ in 0..3 {
            for (i, res) in residual.iter_mut().enumerate() {
                *res = difference(rhs[i], balance[i]);
            }
            shadow.copy_from_slice(residual);
            direction.fill([0.0; 3]);
            image.fill([0.0; 3]);
            let (mut previous, mut alpha, mut omega) = (1.0, 1.0, 1.0);
            let mut residual_squared = dot(residual, residual);
            let mut projection = residual_squared;
            for _ in 0..iterations {
                if residual_squared <= tolerance_squared {
                    break;
                }
                let beta = projection / previous * (alpha / omega);
                for i in 0..rhs.len() {
                    for k in 0..3 {
                        direction[i][k] =
                            residual[i][k] + beta * (direction[i][k] - omega * image[i][k]);
                    }
                }
                pc.apply(op, direction, update);
                op.apply(update, image);
                alpha = projection / dot(shadow, image);
                if !alpha.is_finite() {
                    break;
                }
                for i in 0..rhs.len() {
                    add(&mut solution[i], update[i], alpha);
                    next[i] = residual[i];
                    add(&mut next[i], image[i], -alpha);
                }
                if dot(next, next) <= tolerance_squared {
                    break;
                }
                pc.apply(op, next, update);
                op.apply(update, balance);
                omega = dot(balance, next) / dot(balance, balance);
                if !omega.is_finite() || omega == 0.0 {
                    break;
                }
                previous = projection;
                for i in 0..rhs.len() {
                    add(&mut solution[i], update[i], omega);
                    residual[i] = next[i];
                    add(&mut residual[i], balance[i], -omega);
                }
                projection = dot(shadow, residual);
                residual_squared = dot(residual, residual);
            }
            op.apply(solution, balance);
            let square_sum: f64 = rhs
                .iter()
                .zip(balance.iter())
                .map(|(&a, &b)| {
                    let d = difference(a, b);
                    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
                })
                .sum();
            self.residual = (square_sum / (3 * rhs.len()) as f64).sqrt();
            if self.residual <= TOLERANCE {
                return;
            }
        }
        assert!(
            self.residual <= TOLERANCE,
            "seasonal heat balance residual {} W/m²",
            self.residual
        );
    }
}

fn daily_sun(sin_lat: f64, cos_lat: f64, declination_sine: f64) -> f64 {
    let a = sin_lat * declination_sine;
    let b = cos_lat * (1.0 - declination_sine * declination_sine).max(0.0).sqrt();
    if b <= 1e-15 {
        return a.max(0.0);
    }
    let sunset = (-a / b).clamp(-1.0, 1.0).acos();
    ((sunset * a + b * sunset.sin()) / PI).max(0.0)
}

fn difference(a: Harmonic, b: Harmonic) -> Harmonic {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(result: &mut Harmonic, src: Harmonic, scale: f64) {
    for i in 0..3 {
        result[i] += scale * src[i];
    }
}

fn dot(a: &[Harmonic], b: &[Harmonic]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a[0] * b[0] + a[1] * b[1] + a[2] * b[2])
        .sum()
}
