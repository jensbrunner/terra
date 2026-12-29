//! The river network as smooth curves, binned on the bake grid for the terrain shader.

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec3};
use rayon::prelude::*;
use terra_core::PLANET_RADIUS_M;

use crate::{
    bake::{Flow, Map, direction_of, index_of},
    cube,
};

/// Rain-weighted km² (roughly a million m³ of rain a year) needed for a drawn stream.
const SPRING: f32 = 160.0;
/// Straight pieces per curve.
const PIECES: usize = 3;
/// How far the shader's meander warp can shift a lookup, metres.
const MEANDER_M: f64 = 900.0;

/// Mirror of `Reach` in `terrain.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Reach {
    /// Endpoints on the sphere, metres from the planet's centre.
    a: [f32; 3],
    /// Water level at `a`, metres above the sea.
    level_a: f32,
    b: [f32; 3],
    level_b: f32,
    /// Channel width at each end, metres.
    width: [f32; 2],
    /// Distance from the river at which the land is no longer shaped by it, metres.
    valley: f32,
    spare: f32,
}

#[derive(Default)]
pub struct Rivers {
    pub reaches: Vec<Reach>,
    /// Start of each bake cell's list in `lists`; one extra entry closes the last.
    pub bins: Vec<u32>,
    pub lists: Vec<u32>,
}

fn width_m(flow: f32) -> f32 {
    // About twice nature's proportions, so rivers still read from the air.
    // Streams start as a trickle, not as a full channel.
    (1.1 * flow.sqrt() * ((flow - SPRING) / (2.5 * SPRING)).clamp(0.0, 1.0)).clamp(1.5, 2600.0)
}

fn valley_m(flow: f32) -> f32 {
    (3000.0 + 7.0 * flow.sqrt()).min(5200.0)
}

#[derive(Clone, Copy)]
struct Knot {
    at: DVec3,
    level: f32,
    flow: f32,
}

impl Knot {
    fn between(self, other: Knot) -> Knot {
        Knot {
            at: (self.at + other.at) * 0.5,
            level: (self.level + other.level) * 0.5,
            flow: (self.flow + other.flow) * 0.5,
        }
    }
}

pub(crate) fn trace(size: usize, height: &[f32], surface: &Map, flow: &Flow) -> Rivers {
    let wet = |i: usize| height[i] > 0.0 && flow.drained[i] > SPRING;
    // Rivers wander inside their cell instead of joining cell centres.
    let place = |i: usize| {
        let d = direction_of(size, i);
        let (face, uv) = cube::locate(d);
        let hash = |k: u32| {
            let mut h = (i as u32).wrapping_mul(0x9e37_79b9) ^ k.wrapping_mul(0x85eb_ca6b);
            h ^= h >> 15;
            h = h.wrapping_mul(0x2c1b_3c6d);
            h ^= h >> 13;
            f64::from(h) / f64::from(u32::MAX) - 0.5
        };
        cube::direction(
            face,
            uv + DVec2::new(hash(1), hash(2)) * (2.0 / size as f64) * 0.72,
        )
    };
    let mut level = vec![f32::INFINITY; height.len()];
    let mut main = vec![u32::MAX; height.len()];
    let sampled: Vec<f32> = (0..height.len())
        .into_par_iter()
        .map(|i| {
            if wet(i) {
                surface.sample(place(i))
            } else {
                0.0
            }
        })
        .collect();
    // Upstream first, so water never climbs.
    for &i in flow.order.iter().rev() {
        let here = i as usize;
        if !wet(here) {
            continue;
        }
        level[here] = level[here].min(sampled[here] - 2.0).max(0.0);
        let next = flow.receiver[here] as usize;
        level[next] = level[next].min(level[here]);
        let best = main[next];
        if best == u32::MAX || flow.drained[best as usize] < flow.drained[here] {
            main[next] = i;
        }
    }
    let knot = |i: usize| Knot {
        at: place(i),
        level: if height[i] > 0.0 { level[i] } else { 0.0 },
        flow: flow.drained[i],
    };
    let course = |i: usize| {
        let here = knot(i);
        let start = match main[i] {
            u32::MAX => here,
            donor => Knot {
                flow: here.flow,
                ..knot(donor as usize).between(here)
            },
        };
        let end = Knot {
            flow: here.flow,
            ..here.between(knot(flow.receiver[i] as usize))
        };
        [start, here, end]
    };
    let curve = |[a, b, c]: [Knot; 3], t: f64| {
        let s = 1.0 - t;
        let at = (a.at * (s * s) + b.at * (2.0 * s * t) + c.at * (t * t)).normalize();
        let mix = |x: f32, y: f32, z: f32| {
            let (s, t) = (s as f32, t as f32);
            x * s * s + y * 2.0 * s * t + z * t * t
        };
        let level = mix(a.level, b.level, c.level);
        Knot {
            at,
            // Sink into hollows between knots where that still runs downhill.
            level: level.min(surface.sample(at) - 1.5).max(c.level.min(level)),
            flow: mix(a.flow, b.flow, c.flow),
        }
    };
    let reaches: Vec<Reach> = (0..height.len())
        .into_par_iter()
        .filter(|&i| wet(i))
        .flat_map_iter(|i| {
            let knots = course(i);
            let mut points: Vec<Knot> = (0..=PIECES)
                .map(|k| curve(knots, k as f64 / PIECES as f64))
                .collect();
            let next = flow.receiver[i] as usize;
            if height[next] <= 0.0 {
                points.push(Knot {
                    level: 0.0,
                    flow: flow.drained[i],
                    ..knot(next)
                });
            } else if main[next] != i as u32 {
                // A tributary runs on to meet the main stem.
                points.push(Knot {
                    flow: flow.drained[i],
                    ..curve(course(next), 0.5)
                });
            }
            (1..points.len())
                .map(|k| {
                    let (a, b) = (points[k - 1], points[k]);
                    let at = |p: Knot| (p.at * PLANET_RADIUS_M).as_vec3().to_array();
                    Reach {
                        a: at(a),
                        level_a: a.level,
                        b: at(b),
                        level_b: b.level.min(a.level),
                        width: [width_m(a.flow), width_m(b.flow)],
                        valley: valley_m(a.flow),
                        spare: 0.0,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    // Every cell a reach can influence keeps a pointer to it.
    let touched: Vec<([u32; 9], usize)> = reaches
        .par_iter()
        .map(|reach| {
            let (a, b) = (
                Vec3::from(reach.a).as_dvec3(),
                Vec3::from(reach.b).as_dvec3(),
            );
            let center = (a + b) * 0.5;
            let radius = (a - b).length() * 0.5 + f64::from(reach.valley) + MEANDER_M;
            let (east, north) = cube::tangent(center.normalize());
            let mut cells = [0; 9];
            let mut count = 0;
            for k in 0..9 {
                let [x, y] = [k % 3, k / 3].map(|v| f64::from(v) - 1.0);
                let cell = index_of(size, center + (east * x + north * y) * radius) as u32;
                if !cells[..count].contains(&cell) {
                    cells[count] = cell;
                    count += 1;
                }
            }
            (cells, count)
        })
        .collect();
    let mut bins = vec![0_u32; height.len() + 1];
    for (cells, count) in &touched {
        for &cell in &cells[..*count] {
            bins[cell as usize + 1] += 1;
        }
    }
    for i in 1..bins.len() {
        bins[i] += bins[i - 1];
    }
    let mut next = bins.clone();
    let mut lists = vec![0; *bins.last().expect("bins are never empty") as usize];
    for (i, (cells, count)) in touched.iter().enumerate() {
        for &cell in &cells[..*count] {
            lists[next[cell as usize] as usize] = i as u32;
            next[cell as usize] += 1;
        }
    }
    Rivers {
        reaches,
        bins,
        lists,
    }
}
