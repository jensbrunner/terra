use std::{
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, VecDeque},
    sync::Arc,
};

use terra_core::PLANET_RADIUS_M;

use crate::TileKey;

pub const LEVEL: u8 = 8;
const SEGMENTS: usize = 64;
const HALO: usize = 10;
const STRIDE: usize = SEGMENTS + 2 * HALO + 1;
const VERTICES: usize = STRIDE * STRIDE;
const CACHE_SIZE: usize = 72;

#[derive(Default)]
pub struct Regions {
    cached: VecDeque<(TileKey, Arc<Region>)>,
}

impl Regions {
    pub fn get(&mut self, key: TileKey, base: impl Fn(glam::DVec3) -> f64) -> Arc<Region> {
        if let Some(index) = self.cached.iter().position(|(id, _)| *id == key) {
            let entry = self.cached.remove(index).unwrap();
            let region = Arc::clone(&entry.1);
            self.cached.push_back(entry);
            return region;
        }
        let region = Arc::new(Region::new(key, base));
        if self.cached.len() == CACHE_SIZE {
            self.cached.pop_front();
        }
        self.cached.push_back((key, Arc::clone(&region)));
        region
    }
}

pub struct Region {
    key: TileKey,
    delta_m: Vec<f32>,
    route: Vec<Option<usize>>,
    flow: Vec<f32>,
    grade_m: Vec<f32>,
    spacing_m: f64,
}

#[derive(Default)]
pub struct Sample {
    pub delta_m: f64,
    pub stream: Option<(f64, f64)>,
}

impl Region {
    fn new(key: TileKey, base: impl Fn(glam::DVec3) -> f64) -> Self {
        let step = key
            .sample(SEGMENTS as u32, 0, SEGMENTS as u32 / 2)
            .distance(key.sample(SEGMENTS as u32, 1, SEGMENTS as u32 / 2))
            * PLANET_RADIUS_M;
        let initial: Vec<_> = (0..VERTICES)
            .map(|i| {
                base(key.sample_halo(
                    SEGMENTS as u32,
                    (i % STRIDE) as i64 - HALO as i64,
                    (i / STRIDE) as i64 - HALO as i64,
                ))
            })
            .collect();
        let mut bed = initial.clone();
        let mut sediment = vec![0.0_f64; VERTICES];
        let mut transfer = vec![0.0_f64; VERTICES];
        for pass in 0..3 {
            let routing = Route::build(&bed);
            transfer.fill(0.0);
            for &i in routing.order.iter().rev() {
                let Some(j) = routing.receiver[i] else {
                    continue;
                };
                let distance = step * grid_distance(i, j);
                if bed[i] < 2.0 || bed[i] <= bed[j] {
                    continue;
                }
                let runoff = (routing.area[i] / 20.0).sqrt();
                let incision = (0.27 * runoff).min(0.9);
                let target = (bed[i] + incision * bed[j].max(0.0)) / (1.0 + incision);
                let slope = (bed[i] - bed[j]) / distance;
                let deepen = (bed[i] - target).min(34.0 / (1.0 + pass as f64) * runoff.min(1.0));
                let removed = deepen * smoothstep(slope / 0.05);
                transfer[i] -= removed;
                sediment[i] = removed;
            }
            for &i in &routing.order {
                if let Some(j) = routing.receiver[i] {
                    let slope = (bed[i] - bed[j]).max(0.0) / (step * grid_distance(i, j));
                    let capacity = 190.0 * slope * (routing.area[i] / 12.0).sqrt();
                    let moved = sediment[i].min(capacity);
                    transfer[i] += sediment[i] - moved;
                    sediment[j] += moved;
                } else {
                    transfer[i] += sediment[i];
                }
                sediment[i] = 0.0;
            }
            for (h, delta) in bed.iter_mut().zip(&transfer) {
                *h += delta;
            }
            transfer.fill(0.0);
            for i in 0..VERTICES {
                if is_edge(i) {
                    continue;
                }
                let mut pair = (i, 0.0_f64);
                for j in neighbors(i) {
                    let excess = bed[i] - bed[j] - 0.25 * step * grid_distance(i, j);
                    if excess > pair.1 {
                        pair = (j, excess);
                    }
                }
                let volume = 0.11 * pair.1.min(42.0);
                transfer[i] -= volume;
                transfer[pair.0] += volume;
            }
            for (h, delta) in bed.iter_mut().zip(&transfer) {
                *h += delta;
            }
        }
        let route = Route::build(&bed);
        let delta_m = bed
            .iter()
            .zip(initial)
            .map(|(&end, start)| (end - start).clamp(-150.0, 150.0) as f32)
            .collect();
        Self {
            key,
            delta_m,
            route: route.receiver,
            flow: route.area.into_iter().map(|v| v as f32).collect(),
            grade_m: bed.into_iter().map(|v| v as f32).collect(),
            spacing_m: step,
        }
    }

    pub fn at(&self, point: glam::DVec3) -> Sample {
        let Some((u, v)) = self.key.local_coordinates(point) else {
            return Sample::default();
        };
        // The broad parent relief is shared across pages. Fade the inferred regional delta
        // at their boundaries, independently of tile residency and camera position.
        let falloff = smoothstep(u.min(v).min(1.0 - u).min(1.0 - v) * 28.0);
        if falloff <= 1e-12 {
            return Sample::default();
        }
        let x = u * SEGMENTS as f64 + HALO as f64;
        let y = v * SEGMENTS as f64 + HALO as f64;
        let ix = x as usize;
        let iy = y as usize;
        let fx = x.fract();
        let fy = y.fract();
        let i = iy * STRIDE + ix;
        let sample = |a: usize, b: usize, t: f64| {
            f64::from(self.delta_m[a]) * (1.0 - t) + f64::from(self.delta_m[b]) * t
        };
        let delta = (1.0 - fy) * sample(i, i + 1, fx) + fy * sample(i + STRIDE, i + STRIDE + 1, fx);
        let mut stream = None;
        for i in std::iter::once(i).chain(neighbors(i)) {
            let Some(j) = self.route[i] else { continue };
            let flow = f64::from(self.flow[i]);
            if flow < 42.0 || self.grade_m[i] < 1.0 || self.grade_m[j] >= self.grade_m[i] {
                continue;
            }
            let a = glam::DVec2::new((i % STRIDE) as f64, (i / STRIDE) as f64);
            let b = glam::DVec2::new((j % STRIDE) as f64, (j / STRIDE) as f64);
            let delta = b - a;
            let p = glam::DVec2::new(x, y);
            let t = ((p - a).dot(delta) / delta.length_squared()).clamp(0.0, 1.0);
            let lateral_m = p.distance(a + delta * t) * self.spacing_m;
            let width_m = (flow.sqrt() * 1.55).clamp(10.0, 75.0);
            if lateral_m < width_m {
                let strength = smoothstep(1.0 - lateral_m / width_m) * falloff;
                if stream.is_none_or(|(previous, _)| strength > previous) {
                    stream = Some((strength, width_m));
                }
            }
        }
        Sample {
            delta_m: delta * falloff,
            stream,
        }
    }
}

struct Route {
    receiver: Vec<Option<usize>>,
    order: Vec<usize>,
    area: Vec<f64>,
}

#[derive(Clone, Copy, Debug)]
struct Flood {
    height: f64,
    vertex: usize,
}

impl Ord for Flood {
    fn cmp(&self, other: &Self) -> Ordering {
        self.height
            .total_cmp(&other.height)
            .then(self.vertex.cmp(&other.vertex))
    }
}
impl Eq for Flood {}
impl PartialOrd for Flood {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Flood {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Route {
    fn build(bed: &[f64]) -> Self {
        let mut seen = vec![false; VERTICES];
        let mut receiver = vec![None; VERTICES];
        let mut filled = bed.to_vec();
        let mut area: Vec<_> = bed
            .iter()
            .map(|&h| if h > 0.0 { 1.0 } else { 0.0 })
            .collect();
        let mut queue = BinaryHeap::new();
        let mut order = Vec::with_capacity(VERTICES);
        for (i, &h) in bed.iter().enumerate() {
            if h <= 0.0 || is_edge(i) {
                queue.push(Reverse(Flood {
                    height: h,
                    vertex: i,
                }));
                seen[i] = true;
            }
        }
        while let Some(Reverse(Flood { height, vertex })) = queue.pop() {
            order.push(vertex);
            for j in neighbors(vertex) {
                if !seen[j] {
                    receiver[j] = Some(vertex);
                    seen[j] = true;
                    filled[j] = bed[j].max(height);
                    queue.push(Reverse(Flood {
                        height: filled[j],
                        vertex: j,
                    }));
                }
            }
        }
        for &i in order.iter().rev() {
            if let Some(mut outlet) = receiver[i] {
                let mut slope = 0.0;
                for j in neighbors(i) {
                    let drop = (filled[i] - filled[j]) / grid_distance(i, j);
                    if drop > slope {
                        slope = drop;
                        outlet = j;
                    }
                }
                receiver[i] = Some(outlet);
                area[outlet] += area[i];
            }
        }
        order.reverse();
        Self {
            receiver,
            order,
            area,
        }
    }
}

fn is_edge(i: usize) -> bool {
    let (x, y) = (i % STRIDE, i / STRIDE);
    x == 0 || y == 0 || x + 1 == STRIDE || y + 1 == STRIDE
}

fn neighbors(i: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % STRIDE, i / STRIDE);
    (y.saturating_sub(1)..=(y + 1).min(STRIDE - 1)).flat_map(move |j| {
        (x.saturating_sub(1)..=(x + 1).min(STRIDE - 1)).filter_map(move |k| {
            let next = j * STRIDE + k;
            (next != i).then_some(next)
        })
    })
}

fn grid_distance(i: usize, j: usize) -> f64 {
    if i % STRIDE == j % STRIDE || i / STRIDE == j / STRIDE {
        1.0
    } else {
        std::f64::consts::SQRT_2
    }
}

fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
