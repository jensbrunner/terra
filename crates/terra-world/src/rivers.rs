//! The river network as smooth curves, binned on the maps grid for the terrain shader.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::{
    PLANET_RADIUS_M, cube, meander, noise,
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
/// Straight pieces per curve of a stream.
const PIECES: usize = 6;
/// Rain-weighted km² from which a stream starts to live as in `meander.rs`, and does so in full.
/// Below, the shader's small loops do; there are too many streams to give each a fine course.
const GROWN: [f32; 2] = [900.0, 1900.0];
/// Wavelengths of the bends a river takes across a plain, metres. Shorter ones are the shader's.
const BENDS_M: [f64; 3] = [19e3, 8.3e3, 4.1e3];
/// How far the shader's meander warp can shift a lookup, metres.
const MEANDER_M: f64 = 900.0;
/// Width of the river in `meander.rs`, metres, when laid along narrow and along wide ones.
const LOOP_M: [f64; 2] = [150.0, 600.0];
/// Most cells of the maps a living stretch runs through; its ends lie still.
const STRETCH: usize = 30;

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
    /// 1 where its loops are those of `meander.rs`, so that it needs none of the shader's.
    lives: f32,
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
    /// Both ends, metres from the planet's centre, and the level of the water there.
    pub(crate) fn ends(&self) -> ([[f32; 3]; 2], [f32; 2]) {
        ([self.a, self.b], [self.level_a, self.level_b])
    }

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
fn simplify(points: &[Knot], kept: &mut Vec<Knot>, [least, share]: [f64; 2]) {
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
    if worst.0 > least + share * f64::from(width_m(first.flow)) {
        simplify(&points[..=worst.1], kept, [least, share]);
        simplify(&points[worst.1..], kept, [least, share]);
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

/// A living river: its points, how many cells down each lies, and the lakes it has left.
type Stretch = (Vec<Knot>, Vec<f64>, Vec<Vec<Knot>>);

/// The way a stretch of river takes without its loops, along which they are laid.
struct Guide {
    /// Sixteen points a cell of the maps: where, which way is left, how far down in loops' widths, and how many
    /// metres such a width is there to the side.
    points: Vec<(DVec3, DVec3, f64, f64)>,
}

impl Guide {
    const FINE: usize = 16;

    fn new(run: &[usize], still: impl Fn(usize, f64) -> Knot, free: &[f64]) -> Self {
        let raw: Vec<(DVec3, f64, f64)> = (0..=run.len() * Self::FINE)
            .map(|k| {
                let cell = (k / Self::FINE).min(run.len() - 1);
                let along = k as f64 / Self::FINE as f64 - cell as f64;
                let point = still(run[cell], along);
                let width = f64::from(point.width());
                let unit = width.clamp(LOOP_M[0], LOOP_M[1]);
                (
                    point.at,
                    unit,
                    free[run[cell]] * unit * (unit / width).powi(2).min(1.0),
                )
            })
            .collect();
        // Loops laid along sharp bends would cross, so those are smoothed, but not at the ends.
        let last = raw.len() - 1;
        let smooth: Vec<(DVec3, f64, f64)> = (0..raw.len())
            .map(|k| {
                let r = k.min(last - k).min(7);
                let of = &raw[k - r..=k + r];
                let share = 1.0 / of.len() as f64;
                let at: DVec3 = of.iter().map(|p| p.0).sum();
                let unit: f64 = of.iter().map(|p| p.1).sum();
                let side: f64 = of.iter().map(|p| p.2).sum();
                (at.normalize(), unit * share, side * share)
            })
            .collect();
        let mut far = 0.0;
        let points = (0..raw.len())
            .map(|k| {
                let (at, unit, side) = smooth[k];
                let (a, b) = (smooth[k.saturating_sub(3)].0, smooth[(k + 3).min(last)].0);
                if k > 0 {
                    far += (at - smooth[k - 1].0).length() * PLANET_RADIUS_M / unit;
                }
                (at, at.cross(b - a).normalize_or_zero(), far, side)
            })
            .collect();
        Self { points }
    }

    fn long(&self) -> f64 {
        self.points[self.points.len() - 1].2
    }

    /// Where a point of the river of `meander.rs` comes to lie, and how many cells down the stretch.
    fn lay(&self, p: DVec2) -> (DVec3, f64) {
        let x = p.x.clamp(0.0, self.long());
        let k = self
            .points
            .partition_point(|g| g.2 < x)
            .clamp(1, self.points.len() - 1);
        let (a, b) = (self.points[k - 1], self.points[k]);
        let t = ((x - a.2) / (b.2 - a.2).max(1e-9)).clamp(0.0, 1.0);
        let near = (x.min(self.long() - x) / 14.0).min(1.0);
        let fade = near * near * (3.0 - 2.0 * near);
        let side = a.1.lerp(b.1, t) * (p.y * fade * (a.3 + (b.3 - a.3) * t));
        let at = a.0.lerp(b.0, t) + side / PLANET_RADIUS_M;
        (at.normalize(), (k as f64 - 1.0 + t) / Self::FINE as f64)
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
    // How freely a river moves: large ones on level ground do, some stretches more than others.
    let free: Vec<f64> = (0..height.len())
        .into_par_iter()
        .map(|i| {
            if !wet(i) || lakes[i] > 0.0 {
                return 0.0;
            }
            let at = place(i);
            let mood = noise::noise(at * (PLANET_RADIUS_M / 31e3), 77);
            flatness(at) * f64::from((0.8 + mood).clamp(0.25, 1.0)) * grown(drained[i])
        })
        .collect();
    let lives = |i: usize| free[i] > 0.05 && height[flow.receiver[i] as usize] > 0.0;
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
    // A point of the river as it would run without loops.
    let still = |i: usize, t: f64| {
        let knots = course(i);
        let mut point = curve(knots, t);
        point.at = wander(point.at);
        // Sink into hollows between knots where that still runs downhill.
        point.level = point
            .level
            .min(padded.sample(surface, point.at) - 1.5)
            .max(knots[2].level.min(point.level));
        point
    };
    // The cells of each living stretch of a river, from the top down.
    let runs: Vec<Vec<usize>> = (0..height.len())
        .into_par_iter()
        .filter(|&i| lives(i) && (main[i] == u32::MAX || !lives(main[i] as usize)))
        .map(|first| {
            let mut run = vec![first];
            loop {
                let here = run[run.len() - 1];
                let next = flow.receiver[here] as usize;
                if main[next] as usize != here || !lives(next) {
                    return run;
                }
                run.push(next);
            }
        })
        .collect();
    let runs: Vec<&[usize]> = runs.iter().flat_map(|run| run.chunks(STRETCH)).collect();
    let mut stretches: Vec<Stretch> = runs
        .par_iter()
        .map(|run| {
            let guide = Guide::new(run, still, &free);
            let luck = |k: u32| {
                let h = (run[0] as u32 ^ k).wrapping_mul(0x9e37_79b9);
                f64::from((h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d) >> 8) / f64::from(1 << 24)
            };
            let river = meander::after(years, luck(1));
            let begin = meander::begin(guide.long(), luck(2));
            let end = begin + guide.long();
            let knot = |&(at, along): &(DVec3, f64)| {
                let cell = (along as usize).min(run.len() - 1);
                let point = curve(course(run[cell]), along - cell as f64);
                Knot { at, ..point }
            };
            let first = river.course.partition_point(|p| p.x < begin - 40.0);
            let first = first
                + river.course[first..]
                    .iter()
                    .position(|p| p.x >= begin)
                    .unwrap_or(0);
            let last = river
                .course
                .iter()
                .rposition(|p| p.x <= end)
                .unwrap_or(first)
                .max(first + 1);
            let line: Vec<(DVec3, f64)> = [DVec2::new(begin, 0.0)]
                .iter()
                .chain(&river.course[first..last])
                .chain(&[DVec2::new(end, 0.0)])
                .map(|p| guide.lay(DVec2::new(p.x - begin, p.y)))
                .collect();
            let mut points: Vec<Knot> = line.iter().map(knot).collect();
            // Water never climbs, and lies in the ground where that still runs downhill.
            let least = points[points.len() - 1].level;
            let mut level = f32::INFINITY;
            for p in &mut points {
                let ground = padded.sample(surface, p.at) - 1.5;
                level = level.min(p.level).min(ground.max(least));
                p.level = level;
            }
            let left = river
                .lakes
                .iter()
                .filter(|(_, lake)| {
                    lake.iter()
                        .all(|p| (begin + 15.0..end - 15.0).contains(&p.x))
                })
                .map(|(full, lake)| {
                    let mut points: Vec<Knot> = lake
                        .iter()
                        .map(|p| knot(&guide.lay(DVec2::new(p.x - begin, p.y))))
                        .collect();
                    let level = points.iter().map(|p| p.level).fold(f32::MAX, f32::min);
                    // It silts up from its ends, and narrows as it ages.
                    let last = (points.len() - 1) as f64;
                    for (k, p) in points.iter_mut().enumerate() {
                        let in_ = (k as f64 / last * (1.0 - k as f64 / last) * 4.0).sqrt();
                        let share = (0.15 + 0.75 * full) * in_.max(0.05);
                        p.level = level;
                        p.lake = (f64::from(width_m(p.flow)) * share) as f32;
                        p.flow = 0.0;
                    }
                    points
                })
                .collect();
            (points, line.iter().map(|p| p.1).collect(), left)
        })
        .collect();
    // Which stretch runs through a cell, and how far down it that is.
    let mut within = vec![(u32::MAX, 0_u32); height.len()];
    for (id, run) in (0..).zip(&runs) {
        for (k, &cell) in (0..).zip(*run) {
            within[cell] = (id, k);
        }
    }
    // Side streams meet a river where it really runs. From the sea up, for that may move them too.
    let joins = |i: usize| {
        let next = flow.receiver[i] as usize;
        let (id, k) = within[i];
        let ends = id == u32::MAX || k as usize + 1 == runs[id as usize].len();
        wet(i) && height[next] > 0.0 && main[next] != i as u32 && ends
    };
    // The middle of its cell, its end, and the middle of the next cell, without loops.
    let ways: Vec<(u32, [DVec3; 3])> = flow
        .order
        .par_iter()
        .filter(|i| joins(**i as usize))
        .map(|&i| {
            let next = flow.receiver[i as usize] as usize;
            let i = i as usize;
            (
                i as u32,
                [still(i, 0.5).at, still(i, 1.0).at, still(next, 0.5).at],
            )
        })
        .collect();
    let mut moved = vec![DVec3::ZERO; height.len()];
    for (i, [from, end, meeting]) in ways {
        let i = i as usize;
        let next = flow.receiver[i] as usize;
        let id = within[i].0;
        let goal = match within[next] {
            (u32::MAX, _) => meeting + moved[next] * 0.25,
            (river, k) => {
                let (points, along, _) = &stretches[river as usize];
                let k = f64::from(k);
                let begin = along.partition_point(|a| *a < k - 0.5);
                let end = along.partition_point(|a| *a < k + 1.5).max(begin + 1);
                let far = |p: &&Knot| p.at.distance_squared(from);
                let near = points[begin.min(points.len() - 1)..end.min(points.len())]
                    .iter()
                    .min_by(|a, b| far(a).total_cmp(&far(b)));
                near.map_or(meeting, |p| p.at)
            }
        };
        moved[i] = goal - end;
        if id != u32::MAX {
            // The last of it leans over to the place where they meet, step by step.
            let (points, along, _) = &mut stretches[id as usize];
            let whole = runs[id as usize].len() as f64;
            for (p, along) in points.iter_mut().zip(along) {
                let t = (1.0 - (whole - *along)).max(0.0);
                p.at = (p.at + moved[i] * (t * t)).normalize();
            }
        }
    }
    let reach = |a: Knot, b: Knot, lives: bool| {
        let at = |p: Knot| (p.at * PLANET_RADIUS_M).as_vec3().to_array();
        Reach {
            a: at(a),
            level_a: a.level,
            b: at(b),
            level_b: b.level.min(a.level),
            width: [a.width(), b.width()],
            valley: valley_m(a.flow) + a.lake * 0.5,
            lives: f32::from(u8::from(lives)),
        }
    };
    let drawn = |points: &[Knot], lives: bool| -> Vec<Reach> {
        let off = if lives { [9.0, 0.07] } else { [22.0, 0.07] };
        let mut kept = vec![points[0]];
        // In portions, for it calls itself for every point it keeps.
        let mut begin = 0;
        while begin + 1 < points.len() {
            let end = (begin + 64).min(points.len() - 1);
            simplify(&points[begin..=end], &mut kept, off);
            begin = end;
        }
        kept.windows(2).map(|p| reach(p[0], p[1], lives)).collect()
    };
    let mut reaches: Vec<Reach> = (0..height.len())
        .into_par_iter()
        .filter(|&i| wet(i) && within[i].0 == u32::MAX)
        .flat_map_iter(|i| {
            let next = flow.receiver[i] as usize;
            let mut points: Vec<Knot> = (0..=PIECES)
                .map(|k| {
                    let t = k as f64 / PIECES as f64;
                    let mut point = still(i, t);
                    point.at = (point.at + moved[i] * (t * t)).normalize();
                    point
                })
                .collect();
            if height[next] <= 0.0 {
                points.push(Knot {
                    level: 0.0,
                    flow: drained[i],
                    ..knot(next)
                });
            }
            drawn(&points, false)
        })
        .collect();
    let living: Vec<Reach> = stretches
        .par_iter()
        .flat_map_iter(|(points, _, left)| {
            let mut all = drawn(points, true);
            all.extend(left.iter().flat_map(|lake| drawn(lake, true)));
            all
        })
        .collect();
    reaches.extend(living);

    let mut rivers = Rivers {
        reaches,
        ..Default::default()
    };
    rivers.file(size);
    rivers
}
