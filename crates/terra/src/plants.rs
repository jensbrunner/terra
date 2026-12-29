//! Procedural models of trees, bushes, stones and grass, and the leaf textures they wear.

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3, vec3};

/// Mirror of `Corner` in the foliage shaders.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Corner {
    at: Vec3,
    u: f32,
    normal: Vec3,
    v: f32,
    skin: f32,
    /// Sky seen from here, 0..1.
    open: f32,
    sway: f32,
    spare: f32,
}

const BROAD: f32 = 0.0;
const NEEDLE: f32 = 1.0;
const BARK: f32 = 2.0;
const STONE: f32 = 3.0;
const BLADE: f32 = 4.0;

/// Repeatable random numbers.
struct Dice(u32);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let w = ((self.0 >> ((self.0 >> 28) + 4)) ^ self.0).wrapping_mul(277_803_737);
        ((w >> 22) ^ w) as f32 / u32::MAX as f32
    }
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.roll()
    }
    fn direction(&mut self) -> Vec3 {
        let z = self.between(-1.0, 1.0);
        let a = self.roll() * std::f32::consts::TAU;
        let r = (1.0 - z * z).sqrt();
        vec3(r * a.cos(), z, r * a.sin())
    }
}

#[derive(Default)]
pub struct Model {
    pub corners: Vec<Corner>,
    pub indices: Vec<u32>,
    pub height: f32,
    /// Bounding ball around the point at half height.
    pub reach: f32,
}

impl Model {
    fn finish(mut self, height: f32) -> Self {
        let middle = vec3(0.0, height * 0.5, 0.0);
        self.height = height;
        self.reach = self
            .corners
            .iter()
            .map(|c| c.at.distance(middle))
            .fold(0.0, f32::max);
        self
    }

    fn corner(&mut self, at: Vec3, normal: Vec3, uv: Vec2, skin: f32, open: f32, sway: f32) -> u32 {
        self.corners.push(Corner {
            at,
            u: uv.x,
            normal,
            v: uv.y,
            skin,
            open,
            sway,
            spare: 0.0,
        });
        self.corners.len() as u32 - 1
    }

    /// A leafy card spanned by `right` and `up` around `at`.
    fn card(
        &mut self,
        at: Vec3,
        right: Vec3,
        up: Vec3,
        normal: [Vec3; 2],
        skin: f32,
        open: [f32; 2],
    ) {
        let sway = 0.012 * at.y.max(0.0).sqrt();
        let c = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y): (f32, f32)| {
            let t = usize::from(y > 0.0);
            self.corner(
                at + right * x + up * y,
                normal[t],
                Vec2::new(x * 0.5 + 0.5, 0.5 - y * 0.5),
                skin,
                open[t],
                sway,
            )
        });
        self.indices.extend([c[0], c[1], c[2], c[0], c[2], c[3]]);
    }

    /// A tapering tube of bark through `points`.
    fn tube(&mut self, joints: &[Vec3], widths: [f32; 2], sides: u32) {
        // Round the joints: each corner becomes a short curve.
        let mut points = vec![joints[0]];
        for w in joints.windows(3) {
            let [a, b] = [w[1].lerp(w[0], 0.35), w[1].lerp(w[2], 0.35)];
            points.extend([a, (a + b) * 0.25 + w[1] * 0.5, b]);
        }
        points.push(joints[joints.len() - 1]);
        let first = self.corners.len() as u32;
        let last = points.len() - 1;
        let x = (points[last] - points[0])
            .normalize()
            .any_orthonormal_vector();
        let mut run = 0.0;
        for (k, &p) in points.iter().enumerate() {
            let along = (points[(k + 1).min(last)] - points[k.max(1) - 1]).normalize();
            let x = (x - along * x.dot(along)).normalize();
            let z = along.cross(x);
            let w = widths[0] + (widths[1] - widths[0]) * k as f32 / last as f32;
            if k > 0 {
                run += p.distance(points[k - 1]);
            }
            for i in 0..=sides {
                let (s, c) = (i as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
                let n = x * c + z * s;
                let uv = Vec2::new(i as f32 / sides as f32, run * 0.35);
                self.corner(p + n * w, n, uv, BARK, 0.45, 0.0);
            }
        }
        for k in 0..last as u32 {
            for i in 0..sides {
                let a = first + k * (sides + 1) + i;
                let b = a + sides + 1;
                self.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    }

    /// Leaf cards over a ball, lit as if the whole crown were one soft volume.
    fn puff(&mut self, dice: &mut Dice, at: Vec3, size: Vec3, cards: u32, leaf: f32, crown: Vec3) {
        for _ in 0..cards {
            let mut d = dice.direction();
            d.y = d.y * 0.8 + 0.15;
            let depth = dice.between(0.55, 1.0);
            let p = at + d * size * depth;
            let normal =
                ((p - crown).normalize_or(Vec3::Y) * 0.5 + d * 0.6 + Vec3::Y * 0.15).normalize();
            let facing = (d + dice.direction() * 0.9).normalize();
            let right = facing.any_orthonormal_vector();
            let (s, c) = (dice.roll() * std::f32::consts::TAU).sin_cos();
            let up = facing.cross(right);
            let (right, up) = (right * c + up * s, up * c - right * s);
            let l = leaf * dice.between(0.75, 1.25);
            let open = 0.30 + 0.70 * ((depth - 0.5) * 2.0) * (0.55 + 0.45 * d.y).max(0.1);
            self.card(p, right * l, up * l, [normal; 2], BROAD, [open; 2]);
        }
    }
}

fn spruce() -> Model {
    let mut m = Model::default();
    let mut dice = Dice(11);
    let height = 17.0;
    m.tube(
        &[Vec3::ZERO, Vec3::Y * 0.5, Vec3::Y * height * 0.97],
        [0.27, 0.015],
        7,
    );
    // Short sprays close to the trunk hide it.
    for k in 0..90 {
        let t = k as f32 / 90.0;
        let a = k as f32 * 2.399_963;
        let out = vec3(a.cos(), 0.0, a.sin());
        let at = out * (0.42 - 0.25 * t) + Vec3::Y * (1.2 + (height - 2.2) * t);
        let l = 0.75 - 0.35 * t;
        let up = (Vec3::Y + out * dice.between(0.1, 0.5)).normalize();
        m.card(
            at,
            out.cross(Vec3::Y) * l * 0.8,
            -up * l,
            [out; 2],
            NEEDLE,
            [0.12, 0.10],
        );
    }
    let count = 170;
    for k in 0..count {
        // Branches wind up the trunk, longest near the ground.
        let t = (k as f32 + dice.roll()) / count as f32;
        let y = 1.1 + (height - 1.5) * t.powf(1.12);
        let a = k as f32 * 2.399_963 + dice.between(-0.4, 0.4);
        let out = vec3(a.cos(), 0.0, a.sin());
        let l = ((2.9 * (1.0 - t).powf(0.8) + 0.28) * dice.between(0.62, 1.12)) * 0.5;
        let tilt = dice.between(-0.16, 0.16) + 0.75 * t * t - 0.38;
        let along = (out + Vec3::Y * tilt).normalize();
        let side = along.cross(Vec3::Y).normalize();
        let roll = dice.between(-0.35, 0.35);
        let side = (side + side.cross(along) * roll).normalize();
        let at = vec3(0.0, y, 0.0) + along * l;
        let normal = (out * 0.9 + Vec3::Y * 0.6).normalize();
        let inner = (out * 0.6 + Vec3::Y * 0.7).normalize();
        let w = l * 0.60 + 0.16;
        m.card(
            at,
            side * w,
            along * l,
            [inner, normal],
            NEEDLE,
            [0.10, 0.85],
        );
        // Twigs hang below the branch.
        let hang = along.cross(side) * w * 0.6;
        m.card(
            at + Vec3::Y * hang.y.abs() * -0.5,
            hang,
            along * l * 0.95,
            [inner, normal],
            NEEDLE,
            [0.08, 0.60],
        );
    }
    m.finish(height)
}

struct Habit {
    seed: u32,
    height: f32,
    spread: f32,
    /// Where the crown starts, as a share of the height.
    base: f32,
    limbs: u32,
    /// How steeply limbs climb.
    rise: f32,
    /// Height of a leaf cluster against its width.
    flat: f32,
    /// Leaf cards on each of a limb's three clusters.
    cards: u32,
    leaf: f32,
}

/// A broad-leaved tree: a bent trunk, limbs along it, each ending in clusters of leaves.
fn leafy(h: &Habit) -> Model {
    let mut m = Model::default();
    let mut dice = Dice(h.seed);
    let mut trunk = vec![Vec3::ZERO, Vec3::Y * h.height * 0.04];
    for k in 1..=6 {
        let t = k as f32 / 6.0;
        let bend = dice.direction() * h.height * 0.022;
        trunk.push(
            vec3(0.0, h.height * (0.04 + 0.82 * t), 0.0) + vec3(bend.x, 0.0, bend.z) * (1.0 + t),
        );
    }
    let thick = h.height * 0.021;
    m.tube(&trunk, [thick, thick * 0.12], 8);
    // Roots widen the foot.
    m.tube(
        &[Vec3::ZERO, Vec3::Y * h.height * 0.05],
        [thick * 1.45, thick * 0.96],
        8,
    );
    let on_trunk = |level: f32| {
        let s = ((level - 0.04) / 0.82 * 6.0).clamp(0.0, 5.99);
        let i = s as usize;
        trunk[i + 1].lerp(trunk[i + 2], s.fract())
    };
    let crown = vec3(0.0, h.height * (h.base + 1.0) * 0.5, 0.0);
    for k in 0..h.limbs {
        let t = (k as f32 + 0.5) / h.limbs as f32;
        let a = k as f32 * 2.399_963 + dice.between(-0.35, 0.35);
        let out = vec3(a.cos(), 0.0, a.sin());
        let r = h.spread
            * (1.0 - ((t - 0.28) / 0.80).powi(2)).max(0.05).sqrt()
            * dice.between(0.55, 0.88);
        let from = on_trunk(h.base * 0.85 + (0.84 - h.base * 0.85) * t);
        let lift = r * h.rise * dice.between(0.7, 1.2);
        let tip = from + out * r + Vec3::Y * lift;
        let tip = tip.with_y(tip.y.min(h.height * 0.95));
        let middle = from.lerp(tip, 0.5) + Vec3::Y * r * 0.10 + dice.direction() * r * 0.07;
        let w = thick * (0.46 - 0.30 * t);
        m.tube(&[from, middle, tip], [w, w * 0.22], 5);
        let ball = h.spread * dice.between(0.24, 0.36);
        for (share, turn) in [(1.0, 0.0), (0.62, 0.95), (0.66, -0.95)] {
            let start = if share < 0.64 {
                middle
            } else {
                from.lerp(tip, 0.55)
            };
            let at = if turn == 0.0 {
                tip
            } else {
                let b = a + turn * dice.between(0.8, 1.2);
                let at = middle + vec3(b.cos(), h.rise * 0.6, b.sin()) * r * 0.45;
                m.tube(&[start, at], [w * 0.4, w * 0.12], 4);
                at
            };
            let size = vec3(ball, ball * h.flat, ball) * dice.between(0.85, 1.15);
            m.puff(&mut dice, at, size, h.cards, h.leaf, crown);
        }
    }
    m.finish(h.height)
}

fn bush() -> Model {
    let mut m = Model::default();
    let mut dice = Dice(41);
    for k in 0..5 {
        let a = k as f32 * 2.4;
        let r = if k == 0 { 0.0 } else { 0.55 };
        let at = vec3(a.cos() * r, 0.55 + dice.between(-0.1, 0.25), a.sin() * r);
        m.puff(
            &mut dice,
            at,
            vec3(0.62, 0.55, 0.62),
            26,
            0.27,
            vec3(0.0, 0.3, 0.0),
        );
    }
    m.finish(1.4)
}

fn stone(seed: u32, shape: Vec3) -> Model {
    let mut m = Model::default();
    let mut dice = Dice(seed);
    // A sphere cut by random planes gives flat faces and worn edges.
    let cuts: Vec<(Vec3, f32)> = (0..13)
        .map(|_| (dice.direction(), dice.between(0.55, 0.86)))
        .collect();
    let surface = |d: Vec3| {
        let mut r = 1.0_f32;
        for (n, limit) in &cuts {
            let c = d.dot(*n);
            if c > 0.05 {
                let s = limit / c;
                // Smooth minimum rounds the arrises.
                let h = (0.5 + 0.5 * (r - s) / 0.07).clamp(0.0, 1.0);
                r = r + (s - r) * h - 0.07 * h * (1.0 - h);
            }
        }
        d * r * shape
    };
    let (rings, sides) = (12_u32, 18_u32);
    for i in 0..=rings {
        for j in 0..=sides {
            let direction = |i: f32, j: f32| {
                let (s, c) = (i / rings as f32 * std::f32::consts::PI).sin_cos();
                let a = j / sides as f32 * std::f32::consts::TAU;
                vec3(s * a.cos(), c, s * a.sin())
            };
            let d = direction((i as f32).clamp(0.02, rings as f32 - 0.02), j as f32);
            let t = d.any_orthonormal_vector() * 0.05;
            let b = d.cross(t);
            let n = (surface((d + t).normalize()) - surface((d - t).normalize()))
                .cross(surface((d + b).normalize()) - surface((d - b).normalize()))
                .normalize();
            let n = if n.dot(d) < 0.0 { -n } else { n };
            let p = surface(d);
            let uv = Vec2::new(j as f32 / sides as f32 * 1.0, i as f32 / rings as f32 * 0.5);
            m.corner(
                p + Vec3::Y * shape.y * 0.6,
                n,
                uv,
                STONE,
                0.55 + 0.45 * d.y.max(-0.6),
                0.0,
            );
        }
    }
    for i in 0..rings {
        for j in 0..sides {
            let a = i * (sides + 1) + j;
            let b = a + sides + 1;
            m.indices.extend([a, a + 1, b, a + 1, b + 1, b]);
        }
    }
    m.finish(shape.y * 1.6)
}

fn tuft() -> Model {
    let mut m = Model::default();
    let mut dice = Dice(77);
    for _ in 0..26 {
        let a = dice.roll() * std::f32::consts::TAU;
        let r = dice.roll().sqrt() * 0.42;
        let root = vec3(a.cos() * r, 0.0, a.sin() * r);
        let b = a + dice.between(-1.6, 1.6);
        let lean = vec3(b.cos(), 0.0, b.sin()) * dice.between(0.08, 0.30);
        let tall = dice.between(0.18, 0.46);
        let turn = dice.roll() * std::f32::consts::TAU;
        let side = vec3(turn.cos(), 0.0, turn.sin()) * dice.between(0.006, 0.012);
        let normal = (Vec3::Y + lean * 1.2 + side.cross(Vec3::Y) * 25.0).normalize();
        let mut last: Option<[u32; 2]> = None;
        for k in 0..3 {
            let t = k as f32 / 2.0;
            let p = root + Vec3::Y * tall * (t - 0.18 * t * t) + lean * t * t;
            let w = side * (1.0 - t).max(0.06);
            let open = 0.35 + 0.65 * t;
            let sway = 0.03 * t * t;
            let l = m.corner(p - w, normal, Vec2::new(0.0, t), BLADE, open, sway);
            let r = m.corner(p + w, normal, Vec2::new(1.0, t), BLADE, open, sway);
            if let Some([a, b]) = last {
                m.indices.extend([a, b, l, b, r, l]);
            }
            last = Some([l, r]);
        }
    }
    m.finish(0.46)
}

/// Order matches the kinds in `plant.wgsl`.
pub fn models() -> [Model; 8] {
    [
        spruce(),
        leafy(&Habit {
            seed: 21,
            height: 13.5,
            spread: 5.0,
            base: 0.30,
            limbs: 15,
            rise: 0.55,
            flat: 0.75,
            cards: 24,
            leaf: 0.60,
        }),
        leafy(&Habit {
            seed: 22,
            height: 8.5,
            spread: 5.2,
            base: 0.52,
            limbs: 10,
            rise: 0.40,
            flat: 0.32,
            cards: 15,
            leaf: 0.55,
        }),
        leafy(&Habit {
            seed: 23,
            height: 17.0,
            spread: 3.9,
            base: 0.26,
            limbs: 18,
            rise: 0.85,
            flat: 1.05,
            cards: 15,
            leaf: 0.60,
        }),
        bush(),
        stone(31, vec3(1.0, 0.72, 0.86)),
        stone(35, vec3(1.15, 0.42, 0.9)),
        tuft(),
    ]
}

/// Radius and height of what stops a walker, for a model of size 1. Bushes and grass give way.
pub const SOLID: [Option<[f64; 2]>; 8] = [
    Some([0.30, 14.0]),
    Some([0.36, 11.0]),
    Some([0.24, 7.0]),
    Some([0.45, 14.0]),
    None,
    Some([0.86, 0.60]),
    Some([0.95, 0.36]),
    None,
];

pub const LEAF_SIZE: usize = 512;
pub const LEAF_LAYERS: usize = 3;

/// Tone and coverage of a leafy sprig, a needled twig, and bark, with mips after each layer.
pub fn leaves() -> (Vec<[u8; 2]>, u32) {
    let mut all = Vec::new();
    let mut levels = 0;
    for layer in 0..LEAF_LAYERS {
        let mut image = match layer {
            0 => sprig(),
            1 => twig(),
            _ => bark(),
        };
        let mut n = LEAF_SIZE;
        levels = 0;
        loop {
            // Keep cut-outs from thinning as they shrink.
            let gain = 1.0 + 0.09 * levels as f32;
            all.extend(
                image
                    .iter()
                    .map(|[t, a]| [(t * 255.0) as u8, ((a * gain).min(1.0) * 255.0) as u8]),
            );
            levels += 1;
            if n == 4 {
                break;
            }
            let half = n / 2;
            image = (0..half * half)
                .map(|i| {
                    let at = (i / half) * 2 * n + (i % half) * 2;
                    let four = [at, at + 1, at + n, at + n + 1].map(|j| image[j]);
                    let a: f32 = four.iter().map(|p| p[1]).sum();
                    let t: f32 = four.iter().map(|p| p[0] * p[1]).sum();
                    [if a > 0.0 { t / a } else { 0.4 }, a * 0.25]
                })
                .collect();
            n = half;
        }
    }
    (all, levels)
}

/// Paint one leaf shape: a pointed oval from `root` along `along`.
fn blade(image: &mut [[f32; 2]], root: Vec2, along: Vec2, width: f32, tone: f32) {
    let n = LEAF_SIZE as i32;
    let length = along.length();
    let dir = along / length;
    let reach = length as i32 + 2;
    for y in (root.y as i32 - reach).max(0)..(root.y as i32 + reach).min(n) {
        for x in (root.x as i32 - reach).max(0)..(root.x as i32 + reach).min(n) {
            let p = Vec2::new(x as f32, y as f32) - root;
            let t = p.dot(dir) / length;
            let s = p.perp_dot(dir);
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            let half =
                width * (t * std::f32::consts::PI).sin().max(0.0).powf(0.7) * (1.15 - 0.4 * t);
            if s.abs() < half {
                let vein = 1.0 - 0.22 * (1.0 - (s.abs() / 1.6).min(1.0));
                let fold = if s > 0.0 { 1.08 } else { 0.92 };
                image[(y * n + x) as usize] = [(tone * vein * fold).clamp(0.0, 1.0), 1.0];
            }
        }
    }
}

/// A forking shoot with loose leaves, open enough to see through.
fn sprig() -> Vec<[f32; 2]> {
    let mut image = vec![[0.4, 0.0]; LEAF_SIZE * LEAF_SIZE];
    let mut dice = Dice(5);
    let n = LEAF_SIZE as f32;
    let mut leaves = Vec::new();
    let mut p = Vec2::new(n * 0.30, n * 0.95);
    let mut a = -1.75_f32;
    for k in 0..15 {
        a += 0.09 + dice.between(-0.12, 0.12);
        p += Vec2::from_angle(a) * n * 0.058;
        let side = if k % 2 == 0 { 1.0 } else { -1.0 };
        let reach = n * dice.between(0.16, 0.36) * (1.0 - 0.5 * k as f32 / 15.0);
        let mut b = a + side * dice.between(0.7, 1.35);
        let bend = -side * dice.between(0.0, 0.10);
        let mut s = p;
        let steps = (reach / 19.0) as u32 + 1;
        for j in 0..steps {
            b += bend;
            s += Vec2::from_angle(b) * 19.0;
            let turn = if j % 2 == 0 { 1.0 } else { -1.0 };
            leaves.push((s, b + turn * dice.between(0.35, 1.2)));
            if dice.roll() > 0.45 {
                leaves.push((s, b - turn * dice.between(0.35, 1.3)));
            }
        }
        leaves.push((s, b + dice.between(-0.3, 0.3)));
    }
    let count = leaves.len();
    for i in 0..count {
        // Drawn in a mixed order, later leaves on top and brighter.
        let (at, turn) = leaves[(i * 7 + i / 7) % count];
        let length = dice.between(27.0, 45.0);
        let tone = 0.24 + 0.26 * i as f32 / count as f32 + dice.between(-0.07, 0.14);
        blade(
            &mut image,
            at,
            Vec2::from_angle(turn) * length,
            length * 0.24,
            tone,
        );
    }
    image
}

/// A spruce branch: ragged side twigs, bristling with needles.
fn twig() -> Vec<[f32; 2]> {
    let mut image = vec![[0.3, 0.0]; LEAF_SIZE * LEAF_SIZE];
    let mut dice = Dice(6);
    let n = LEAF_SIZE as f32;
    for k in 0..46 {
        let t = k as f32 / 46.0;
        let y = n * (0.99 - 0.93 * t) + dice.between(-5.0, 5.0);
        let side = if k % 2 == 0 { 1.0 } else { -1.0 };
        let reach = n * 0.47 * (1.0 - t).powf(0.6) * dice.between(0.45, 1.0) + 14.0;
        let mut a = if side > 0.0 {
            -dice.between(0.35, 0.95)
        } else {
            dice.between(0.35, 0.95) - std::f32::consts::PI
        };
        let bend = side * dice.between(-0.25, 0.55);
        let mut p = Vec2::new(n * 0.5, y);
        let steps = (reach / 3.4) as u32 + 2;
        for s in 0..steps {
            let u = s as f32 / steps as f32;
            a += bend / steps as f32;
            let d = Vec2::from_angle(a);
            p += d * reach / steps as f32;
            for turn in [-1.0_f32, 1.0, 0.25] {
                let e = Vec2::from_angle(turn * dice.between(0.45, 1.05)).rotate(d)
                    * dice.between(13.0, 25.0);
                let tone = 0.18 + 0.30 * u + dice.between(-0.08, 0.16);
                blade(&mut image, p, e, 1.5, tone);
            }
        }
    }
    image
}

fn bark() -> Vec<[f32; 2]> {
    let mut dice = Dice(7);
    let streaks: Vec<f32> = (0..LEAF_SIZE).map(|_| dice.roll()).collect();
    (0..LEAF_SIZE * LEAF_SIZE)
        .map(|i| {
            let (x, y) = (i % LEAF_SIZE, i / LEAF_SIZE);
            let wave = ((y as f32 * 0.049_087).sin() * 5.0) as usize;
            let a = streaks[(x + wave) % LEAF_SIZE];
            let b = streaks[(x / 6 + (y / 32) * 37) % LEAF_SIZE];
            [0.25 + 0.35 * a + 0.35 * b, 1.0]
        })
        .collect()
}
