//! The river network as smooth curves, binned on the maps grid for the terrain shader.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::{
    PLANET_RADIUS_M, cube, noise,
    sphere::{Cells, Padded},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec3, Vec3};
use rayon::prelude::*;

use crate::carve::Flow;

/// Rain-weighted km² (roughly a million m³ of rain a year) needed for a drawn stream.
const SPRING: f32 = 160.0;
/// Most cells of the maps that may hold a river; the graphics card stores them all.
const STREAMS: usize = 1_100_000;
/// Fewest and most straight pieces per curve.
const PIECES: [usize; 2] = [6, 56];
/// Rain-weighted km² from which a stream starts to have large meanders, and has them in full.
/// Below, the shader's small loops do; there are too many streams to give each a fine course.
const GROWN: [f32; 2] = [700.0, 1600.0];
/// Wavelengths of the bends a river takes across a plain, metres. Shorter ones are the shader's.
const BENDS_M: [f64; 3] = [19e3, 8.3e3, 4.1e3];
/// How far the shader's meander warp can shift a lookup, metres.
const MEANDER_M: f64 = 900.0;
/// Years in which the loops of a river wander down the valley by one of their own length, and in which
/// lazy stretches become straight ones.
const WANDERS: f64 = 40e3;
const LOOPS: f64 = 60e3;

/// Mirror of `Reach` in `terrain.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Reach {
    /// Endpoints on the sphere, metres from the planet's centre.
    a: [f32; 3],
    /// Water level at `a`, metres above the sea.
    level_a: f32,
    pub b: [f32; 3],
    level_b: f32,
    /// Channel width at each end, metres.
    pub width: [f32; 2],
    /// Distance from the river at which the land is no longer shaped by it, metres.
    valley: f32,
    spare: f32,
}

#[cfg(test)]
impl Reach {
    pub fn falls(&self) -> bool {
        self.level_b <= self.level_a
    }
}

#[derive(Default)]
pub struct Rivers {
    pub reaches: Vec<Reach>,
    /// Start of each maps cell's list in `lists`; one extra entry closes the last.
    pub bins: Vec<u32>,
    pub lists: Vec<u32>,
}

impl Reach {
    /// The middle of it, the level of its water and its width, if it lies in a lake.
    pub fn lake(&self) -> Option<(DVec3, f32, f32)> {
        let width = self.width[0].min(self.width[1]);
        let still = (self.level_a - self.level_b).abs() < 0.3 && width > 500.0;
        let [a, b] = [self.a, self.b].map(|p| DVec3::from_array(p.map(f64::from)));
        still.then(|| ((a + b).normalize(), self.level_a, width))
    }
}

impl Rivers {
    /// Note in every cell of the maps which reaches can influence it. A cell left out is torn off from
    /// its neighbours, so the points tested lie closer together than cells do.
    pub(crate) fn file(&mut self, size: usize) {
        const ACROSS: usize = 4;
        const POINTS: usize = ACROSS * ACROSS;
        let cells = Cells(size);
        let touched: Vec<([u32; POINTS], usize)> = self
            .reaches
            .par_iter()
            .map(|reach| {
                let (a, b) = (
                    Vec3::from(reach.a).as_dvec3(),
                    Vec3::from(reach.b).as_dvec3(),
                );
                let center = (a + b) * 0.5;
                let radius = (a - b).length() * 0.5 + f64::from(reach.valley) + MEANDER_M;
                let (east, north) = cube::tangent(center.normalize());
                let mut held = [0; POINTS];
                let mut count = 0;
                for k in 0..POINTS {
                    let [x, y] = [k % ACROSS, k / ACROSS]
                        .map(|v| v as f64 / (ACROSS - 1) as f64 * 2.0 - 1.0);
                    let cell = cells.index(center + (east * x + north * y) * radius) as u32;
                    if !held[..count].contains(&cell) {
                        held[count] = cell;
                        count += 1;
                    }
                }
                (held, count)
            })
            .collect();
        let counts: Vec<AtomicU32> = (0..=cells.count()).map(|_| AtomicU32::new(0)).collect();
        touched.par_iter().for_each(|(cells, count)| {
            for &cell in &cells[..*count] {
                counts[cell as usize + 1].fetch_add(1, Relaxed);
            }
        });
        let mut bins: Vec<u32> = counts.into_iter().map(AtomicU32::into_inner).collect();
        for i in 1..bins.len() {
            bins[i] += bins[i - 1];
        }
        let next: Vec<AtomicU32> = bins.iter().map(|&b| AtomicU32::new(b)).collect();
        let listed = *bins.last().expect("bins are never empty") as usize;
        let lists: Vec<AtomicU32> = (0..listed).map(|_| AtomicU32::new(0)).collect();
        touched
            .par_iter()
            .enumerate()
            .for_each(|(i, (cells, count))| {
                for &cell in &cells[..*count] {
                    lists[next[cell as usize].fetch_add(1, Relaxed) as usize]
                        .store(i as u32, Relaxed);
                }
            });
        let mut lists: Vec<u32> = lists.into_iter().map(AtomicU32::into_inner).collect();
        // Threads came in any order; the same land must always have the same lists.
        let mut rest = &mut lists[..];
        let mut shares = Vec::new();
        for ends in bins.windows(2) {
            let (share, more) = rest.split_at_mut((ends[1] - ends[0]) as usize);
            if share.len() > 1 {
                shares.push(share);
            }
            rest = more;
        }
        shares.into_par_iter().for_each(<[u32]>::sort_unstable);
        (self.bins, self.lists) = (bins, lists);
    }
}

/// How wide a lake of a given depth is drawn, metres.
fn lake_m(depth: f32) -> f32 {
    (depth * 34.0).min(3600.0)
}

fn width_m(flow: f32) -> f32 {
    // About twice nature's proportions, so rivers still read from the air.
    // Streams start as a trickle, not as a full channel.
    (1.1 * flow.sqrt() * ((flow - SPRING) / (2.5 * SPRING)).clamp(0.0, 1.0)).clamp(1.5, 2600.0)
}

fn grown(flow: f32) -> f64 {
    f64::from(((flow - GROWN[0]) / (GROWN[1] - GROWN[0])).clamp(0.0, 1.0))
}

/// Leave out points that hardly change the line. The ends stay, so curves still join.
fn simplify(points: &[Knot], kept: &mut Vec<Knot>) {
    let (first, last) = (points[0], points[points.len() - 1]);
    let chord = last.at - first.at;
    let mut worst = (0.0, 0);
    for (k, p) in points.iter().enumerate().skip(1).take(points.len() - 2) {
        let t = ((p.at - first.at).dot(chord) / chord.length_squared()).clamp(0.0, 1.0);
        let off = (p.at - first.at - chord * t).length() * PLANET_RADIUS_M;
        if off > worst.0 {
            worst = (off, k);
        }
    }
    if worst.0 > 22.0 + 0.07 * f64::from(width_m(first.flow)) {
        simplify(&points[..=worst.1], kept);
        simplify(&points[worst.1..], kept);
    } else {
        kept.push(last);
    }
}

fn valley_m(flow: f32) -> f32 {
    (3000.0 + 7.0 * flow.sqrt()).min(5200.0)
}

#[derive(Clone, Copy)]
struct Knot {
    at: DVec3,
    level: f32,
    flow: f32,
    /// Least width, metres: that of the lake it runs through.
    lake: f32,
}

impl Knot {
    fn width(self) -> f32 {
        width_m(self.flow).max(self.lake)
    }
}

/// How a river swings at a point: loops since the mouth, and how far to each side.
#[derive(Clone, Copy, Default)]
struct Sway {
    turns: f64,
    reach_m: f64,
}

impl Sway {
    fn between(self, other: Sway) -> Sway {
        Sway {
            turns: (self.turns + other.turns) * 0.5,
            reach_m: (self.reach_m + other.reach_m) * 0.5,
        }
    }
}

impl Knot {
    fn between(self, other: Knot) -> Knot {
        Knot {
            at: (self.at + other.at) * 0.5,
            level: (self.level + other.level) * 0.5,
            flow: (self.flow + other.flow) * 0.5,
            lake: (self.lake + other.lake) * 0.5,
        }
    }
}

/// Drained area, scaled down where a planet is so wet that it would be all rivers.
fn thin_out(height: &[f32], drained: &[f32]) -> Vec<f32> {
    let mut most: Vec<f32> = (0..height.len())
        .into_par_iter()
        .filter(|&i| height[i] > 0.0 && drained[i] > SPRING)
        .map(|i| drained[i])
        .collect();
    let mut ease = 1.0;
    if most.len() > STREAMS {
        let (_, least, _) = most.select_nth_unstable_by(STREAMS, |a, b| b.total_cmp(a));
        ease = SPRING / *least;
    }
    drained.par_iter().map(|d| d * ease).collect()
}

pub(crate) fn trace(
    size: usize,
    height: &[f32],
    surface: &[f32],
    flow: &Flow,
    ice: &[f32],
    lakes: &[f32],
    years: f64,
) -> Rivers {
    let cells = Cells(size);
    let padded = Padded(size);
    let drained = thin_out(height, &flow.drained);
    // Under ice water runs unseen, and a river begins at the snout.
    let wet = |i: usize| height[i] > 0.0 && drained[i] > SPRING && ice[i] < 30.0;
    // Rivers wander inside their cell instead of joining cell centres.
    let place = |i: usize| {
        let d = cells.direction(i);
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
    // How even the country is over some 10 km: 0 in mountains, 1 on a plain.
    let evenness = |i: usize| {
        let at = cells.direction(i);
        let (east, north) = cube::tangent(at);
        let around = [east, -east, north, -north]
            .map(|way| padded.sample(surface, (at + way * (5e3 / PLANET_RADIUS_M)).normalize()));
        let relief = around.iter().copied().fold(f32::MIN, f32::max)
            - around.iter().copied().fold(f32::MAX, f32::min);
        let t = ((relief - 60.0) / 500.0).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    };
    let even: Vec<f32> = (0..cells.count()).into_par_iter().map(evenness).collect();
    let even = padded.pad(&even);
    let flatness = |at: DVec3| f64::from(padded.sample(&even, at));
    // A shift that depends on the place alone, so rivers that meet still meet. It stays gentle
    // enough not to fold the map over, or a river would cross itself.
    let wander = |at: DVec3| {
        let strength = 0.15 + 0.85 * flatness(at);
        let mut shift = DVec3::ZERO;
        for (k, wave) in BENDS_M.into_iter().enumerate() {
            let p = at * (PLANET_RADIUS_M / wave);
            let n = |k: u32| f64::from(noise::noise(p, k));
            let seed = 900 + 10 * k as u32;
            shift += DVec3::new(n(seed), n(seed + 1), n(seed + 2)) * wave * 0.42;
        }
        shift -= at * shift.dot(at);
        (at + shift * (strength / PLANET_RADIUS_M)).normalize()
    };
    let mut level = vec![f32::INFINITY; height.len()];
    let mut main = vec![u32::MAX; height.len()];
    let sampled: Vec<f32> = (0..height.len())
        .into_par_iter()
        .map(|i| {
            if wet(i) {
                // Where the river will run, not where it would without its bends.
                padded.sample(surface, wander(place(i)))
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
        if best == u32::MAX || drained[best as usize] < drained[here] {
            main[next] = i;
        }
    }
    let knot = |i: usize| Knot {
        at: place(i),
        level: if height[i] > 0.0 { level[i] } else { 0.0 },
        flow: drained[i],
        lake: lake_m(lakes[i]),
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
    // Meanders: every river swings from side to side along its own length. Turns are counted from
    // the mouth, so they run on from one curve to the next.
    let mut sway = vec![Sway::default(); height.len()];
    let calm: Vec<f64> = (0..height.len())
        .into_par_iter()
        .map(|i| {
            if !wet(i) {
                return 0.0;
            }
            let at = place(i);
            // Some stretches are lazier than others.
            // They grow and are cut off again.
            let age = DVec3::splat(years / LOOPS);
            let mood = noise::noise(at * (PLANET_RADIUS_M / 31e3) + age, 77);
            flatness(at) * f64::from((0.8 + mood).clamp(0.25, 1.25))
        })
        .collect();
    for &i in &flow.order {
        let here = i as usize;
        if !wet(here) {
            continue;
        }
        let next = flow.receiver[here] as usize;
        let far = (place(here) - place(next)).length() * PLANET_RADIUS_M;
        let mood = noise::noise(place(here) * (PLANET_RADIUS_M / 23e3), 78);
        let wave = (f64::from(width_m(drained[here])) * 14.0).clamp(4200.0, 11e3)
            * (1.0 + 0.6 * f64::from(mood));
        sway[here] = Sway {
            turns: sway[next].turns + far / wave,
            reach_m: 0.25 * wave * calm[here] * grown(drained[here]),
        };
    }
    let swing = |i: usize, t: f64| {
        let here = sway[i];
        let start = match main[i] {
            u32::MAX => here,
            donor => here.between(sway[donor as usize]),
        };
        let end = here.between(sway[flow.receiver[i] as usize]);
        let s = 1.0 - t;
        let mix = |a: f64, b: f64, c: f64| a * s * s + b * 2.0 * s * t + c * t * t;
        Sway {
            turns: mix(start.turns, here.turns, end.turns),
            reach_m: mix(start.reach_m, here.reach_m, end.reach_m),
        }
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
            level,
            flow: mix(a.flow, b.flow, c.flow),
            lake: mix(a.lake, b.lake, c.lake),
        }
    };
    // A point of the river as drawn, `share` of its swing kept.
    let bend = |i: usize, t: f64, share: f64| {
        let knots = course(i);
        let mut point = curve(knots, t);
        let along = ((knots[1].at - knots[0].at) * (1.0 - t) + (knots[2].at - knots[1].at) * t)
            .normalize_or_zero();
        let sway = swing(i, t);
        // Loops wander down the valley.
        let turns = sway.turns + years / WANDERS;
        let (reach, angle) = (sway.reach_m * share, turns * std::f64::consts::TAU);
        // The second term leans the loops over until they nearly close.
        let shift = point.at.cross(along) * angle.sin() + along * (0.21 * (2.0 * angle).sin());
        point.at = wander((point.at + shift * (reach / PLANET_RADIUS_M)).normalize());
        // Sink into hollows between knots where that still runs downhill.
        point.level = point
            .level
            .min(padded.sample(surface, point.at) - 1.5)
            .max(knots[2].level.min(point.level));
        point
    };
    let reaches: Vec<Reach> = (0..height.len())
        .into_par_iter()
        .filter(|&i| wet(i))
        .flat_map_iter(|i| {
            let next = flow.receiver[i] as usize;
            let turns = (swing(i, 0.0).turns - swing(i, 1.0).turns).abs();
            let pieces = if calm[i] * grown(drained[i]) > 0.05 {
                ((turns * 18.0) as usize).clamp(8, PIECES[1])
            } else {
                PIECES[0]
            };
            let mouth = height[next] <= 0.0;
            let joins = !mouth && main[next] != i as u32;
            let mut points: Vec<Knot> = (0..=pieces)
                .map(|k| {
                    let t = k as f64 / pieces as f64;
                    // Calm down before the sea or a larger river.
                    let share = if mouth || joins { 1.0 - t * t } else { 1.0 };
                    bend(i, t, share)
                })
                .collect();
            if mouth {
                points.push(Knot {
                    level: 0.0,
                    flow: drained[i],
                    ..knot(next)
                });
            } else if joins {
                // A tributary runs on to meet the main stem.
                points.push(Knot {
                    flow: drained[i],
                    ..bend(next, 0.5, 1.0)
                });
            }
            let mut kept = vec![points[0]];
            simplify(&points, &mut kept);
            let points = kept;
            (1..points.len())
                .map(|k| {
                    let (a, b) = (points[k - 1], points[k]);
                    let at = |p: Knot| (p.at * PLANET_RADIUS_M).as_vec3().to_array();
                    Reach {
                        a: at(a),
                        level_a: a.level,
                        b: at(b),
                        level_b: b.level.min(a.level),
                        width: [a.width(), b.width()],
                        valley: valley_m(a.flow) + a.lake * 0.5,
                        spare: 0.0,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let mut rivers = Rivers {
        reaches,
        ..Default::default()
    };
    rivers.file(size);
    rivers
}
