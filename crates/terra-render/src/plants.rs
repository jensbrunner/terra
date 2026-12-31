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
    /// Random per spray of leaves, 0..1, so that no two have the same green.
    luck: f32,
}

const BROAD: f32 = 0.0;
const NEEDLE: f32 = 1.0;
const FROND: f32 = 2.0;
const BARK: f32 = 3.0;
const STONE: f32 = 4.0;
const BLADE: f32 = 5.0;
const PETAL: f32 = 6.0;

/// How finely a model is made: seen from a few steps away, or from beyond some forty metres.
#[derive(Clone, Copy, PartialEq)]
enum Detail {
    Near,
    Far,
}

/// A mass of leaves: an ellipsoid that hides the sky from whatever lies in or under it.
struct Mass {
    at: Vec3,
    size: Vec3,
}

/// Share of the sky seen from `p` through the leaves around it.
fn sky_from(p: Vec3, masses: &[Mass], density: f32) -> f32 {
    const RAYS: u32 = 22;
    let (mut seen, mut whole) = (0.0, 0.0);
    for k in 0..RAYS {
        let y = (k as f32 + 0.5) / RAYS as f32 * 1.1 - 0.1;
        let (s, c) = (k as f32 * 2.399_963).sin_cos();
        let r = (1.0 - y * y).sqrt();
        let ray = vec3(r * c, y, r * s);
        let mut through = 0.0;
        for mass in masses {
            // Where the ray enters and leaves the ellipsoid, squeezed into a ball.
            let (from, along) = ((p - mass.at) / mass.size, ray / mass.size);
            let (a, b) = (along.length_squared(), from.dot(along));
            let under = b * b - a * (from.length_squared() - 1.0);
            if under > 0.0 {
                let root = under.sqrt();
                let (enter, leave) = (((-b - root) / a).max(0.0), (-b + root) / a);
                through += (leave - enter).max(0.0);
            }
        }
        let weight = 0.35 + 0.65 * y.max(0.0);
        seen += weight * (-through * density).exp();
        whole += weight;
    }
    seen / whole
}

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
            luck: 0.5,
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

    /// A tapering tube of bark through `joints`. `flare` widens its foot into roots.
    fn tube(&mut self, joints: &[Vec3], widths: [f32; 2], sides: u32, flare: f32) {
        // Round the joints: each corner becomes a short curve.
        let mut points = vec![joints[0]];
        for w in joints.windows(3) {
            let [a, b] = [w[1].lerp(w[0], 0.35), w[1].lerp(w[2], 0.35)];
            points.extend([a, (a + b) * 0.25 + w[1] * 0.5, b]);
        }
        points.push(joints[joints.len() - 1]);
        let first = self.corners.len() as u32;
        let last = points.len() - 1;
        let whole: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
        let x = (points[last] - points[0])
            .normalize()
            .any_orthonormal_vector();
        // The bark keeps its proportions however thick the branch.
        let wraps = if widths[0] > 0.15 { 2.0 } else { 1.0 };
        let scale = wraps / (std::f32::consts::TAU * widths[0]);
        let mut run = 0.0;
        for (k, &p) in points.iter().enumerate() {
            let along = (points[(k + 1).min(last)] - points[k.max(1) - 1]).normalize();
            let x = (x - along * x.dot(along)).normalize();
            let z = along.cross(x);
            if k > 0 {
                run += p.distance(points[k - 1]);
            }
            let w = widths[0] + (widths[1] - widths[0]) * run / whole;
            let foot = flare * (-p.y.max(-0.2) / (widths[0] * 1.5)).exp();
            for i in 0..=sides {
                let turn = i as f32 / sides as f32;
                let (s, c) = (turn * std::f32::consts::TAU).sin_cos();
                let n = x * c + z * s;
                // Five uneven roots, and a trunk that is never quite round.
                let lobes = (turn * std::f32::consts::TAU * 5.0).sin() * 0.55
                    + (turn * std::f32::consts::TAU * 2.0 + 1.0).sin() * 0.45;
                let round = 1.0 + foot * (0.55 + 0.45 * lobes) + flare * 0.06 * lobes;
                let uv = Vec2::new(turn * wraps, run * scale);
                let open = 0.55 - 0.2 * foot.min(1.0);
                let n = (n + Vec3::Y * foot * 0.5).normalize();
                self.corner(p + (x * c + z * s) * w * round, n, uv, BARK, open, 0.0);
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

    /// Sprays of leaves around a mass, each growing outward from its middle.
    fn puff(
        &mut self,
        dice: &mut Dice,
        mass: &Mass,
        cards: u32,
        leaf: f32,
        crown: Vec3,
        skin: f32,
    ) {
        for _ in 0..cards {
            let mut d = dice.direction();
            d.y = d.y * 0.8 + 0.22;
            let d = d.normalize();
            let p = mass.at + d * mass.size * dice.between(0.50, 1.02);
            // Lit as a part of the mass and of the whole crown; the leaves add their own tilt.
            let normal =
                ((p - crown).normalize_or(Vec3::Y) * 0.45 + d * 0.65 + Vec3::Y * 0.12).normalize();
            let facing = (d * 0.7 + Vec3::Y * 0.55 + dice.direction() * 0.75).normalize();
            let outward = d - Vec3::Y * 0.25 + dice.direction() * 0.45;
            let up = (outward - facing * outward.dot(facing))
                .normalize_or(facing.any_orthonormal_vector());
            let right = up.cross(facing);
            let l = leaf * dice.between(0.72, 1.28);
            let from = self.corners.len();
            self.card(p, right * l, up * l, [normal; 2], skin, [1.0; 2]);
            let luck = dice.roll();
            for c in &mut self.corners[from..] {
                c.luck = luck;
            }
        }
    }

    /// Shade every leaf by how much sky the masses leave it.
    fn shade(&mut self, masses: &[Mass], density: f32) {
        for quad in self.corners.chunks_mut(4) {
            if quad[0].skin < BARK {
                for c in quad {
                    c.open = (sky_from(c.at, masses, density) * 1.4)
                        .clamp(0.05, 1.0)
                        .powf(1.35);
                }
            }
        }
    }
}

fn spruce(detail: Detail) -> Model {
    let near = detail == Detail::Near;
    let mut m = Model::default();
    let mut dice = Dice(11);
    let height = 17.0;
    m.tube(
        &[
            Vec3::Y * -0.5,
            Vec3::Y * 0.25,
            Vec3::Y * 1.2,
            Vec3::Y * height * 0.5,
            Vec3::Y * height * 0.97,
        ],
        [0.27, 0.015],
        if near { 14 } else { 7 },
        0.8,
    );
    let (count, wide) = if near { (330, 1.0) } else { (120, 1.45) };
    // Widest branch at a height, 0 at the foot and 1 at the tip.
    let spread = |t: f32| 2.9 * (1.0 - t).powf(0.85) + 0.22;
    for k in 0..count {
        // Branches wind up the trunk, longest near the ground.
        let t = (k as f32 + dice.roll()) / count as f32;
        let y = 1.0 + (height - 1.4) * t.powf(1.10);
        let a = k as f32 * 2.399_963 + dice.between(-0.4, 0.4);
        let out = vec3(a.cos(), 0.0, a.sin());
        // Some years grew longer branches than others, which leaves gaps between the tiers.
        let tier = 0.80 + 0.20 * (y * 3.4).sin();
        let l = spread(t) * tier * dice.between(0.66, 1.10) * 0.5;
        let tilt = dice.between(-0.14, 0.14) + 0.85 * t * t - 0.42;
        let along = (out + Vec3::Y * tilt).normalize();
        let side = along.cross(Vec3::Y).normalize();
        let side = (side + side.cross(along) * dice.between(-0.35, 0.35)).normalize();
        let at = vec3(0.0, y, 0.0) + along * l;
        let normal = (out * 0.85 + Vec3::Y * 0.6).normalize();
        let inner = (out * 0.6 + Vec3::Y * 0.7).normalize();
        let w = (l * 0.52 + 0.14) * wide;
        let luck = dice.roll();
        let from = m.corners.len();
        m.card(
            at,
            side * w,
            along * l,
            [inner, normal],
            NEEDLE,
            [0.07, 0.95],
        );
        // Twigs hang below the branch.
        let hang = along.cross(side) * w * 0.62;
        let under = at + Vec3::Y * hang.y.abs() * -0.5;
        m.card(
            under,
            hang,
            along * l * 0.95,
            [inner, normal],
            NEEDLE,
            [0.05, 0.42],
        );
        if near && l > 0.5 {
            for turn in [-1.0_f32, 1.0] {
                let way =
                    (along + side * turn * dice.between(0.55, 0.9) - Vec3::Y * 0.12).normalize();
                let start = vec3(0.0, y, 0.0) + along * l * dice.between(0.9, 1.3);
                let reach = l * dice.between(0.34, 0.5);
                let across = way.cross(Vec3::Y).normalize();
                m.card(
                    start + way * reach,
                    across * (reach * 0.55 + 0.05),
                    way * reach,
                    [inner, normal],
                    NEEDLE,
                    [0.35, 1.0],
                );
            }
        }
        for c in &mut m.corners[from..] {
            c.luck = luck;
        }
    }
    m.finish(height)
}

struct Habit {
    seed: u32,
    height: f32,
    /// Radius of the trunk, as a share of the height.
    girth: f32,
    spread: f32,
    /// Where the crown starts, as a share of the height.
    base: f32,
    limbs: u32,
    /// How steeply limbs climb.
    rise: f32,
    /// Height of a leaf cluster against its width.
    flat: f32,
    /// Sprays of leaves on each mass, from close by.
    cards: u32,
    leaf: f32,
    skin: f32,
}

/// A broad-leaved tree: a bent trunk on spreading roots, limbs along it, each carrying masses of leaves
/// with sky between them.
fn leafy(h: &Habit, detail: Detail) -> Model {
    let near = detail == Detail::Near;
    let mut m = Model::default();
    let mut dice = Dice(h.seed);
    // Both details grow the same branches: only the leaves draw from this one.
    let mut leaves = Dice(h.seed + 1000);
    let mut trunk = vec![Vec3::Y * -0.5, Vec3::Y * 0.2, Vec3::Y * h.height * 0.07];
    for k in 1..=6 {
        let t = k as f32 / 6.0;
        let bend = dice.direction() * h.height * 0.013;
        trunk.push(
            vec3(0.0, h.height * (0.04 + 0.82 * t), 0.0) + vec3(bend.x, 0.0, bend.z) * (1.0 + t),
        );
    }
    let thick = h.height * h.girth;
    m.tube(
        &trunk,
        [thick, thick * 0.12],
        if near { 18 } else { 8 },
        0.75,
    );
    let on_trunk = |level: f32| {
        let s = ((level - 0.04) / 0.82 * 6.0).clamp(0.0, 5.99);
        let i = s as usize;
        trunk[i + 2].lerp(trunk[i + 3], s.fract())
    };
    let crown = vec3(0.0, h.height * (h.base + 1.0) * 0.5, 0.0);
    let mut masses = Vec::new();
    for k in 0..h.limbs {
        let t = (k as f32 + 0.5) / h.limbs as f32;
        let a = k as f32 * 2.399_963 + dice.between(-0.35, 0.35);
        let out = vec3(a.cos(), 0.0, a.sin());
        let r = h.spread
            * (1.0 - ((t - 0.28) / 0.80).powi(2)).max(0.05).sqrt()
            * dice.between(0.52, 0.92);
        let from = on_trunk(h.base * 0.85 + (0.84 - h.base * 0.85) * t);
        let lift = r * h.rise * dice.between(0.6, 1.25);
        let tip = from + out * r + Vec3::Y * lift;
        let tip = tip.with_y(tip.y.min(h.height * 0.95));
        let middle = from.lerp(tip, 0.5) + Vec3::Y * r * 0.10 + dice.direction() * r * 0.09;
        let w = thick * (0.44 - 0.28 * t);
        // Where the limb really passes, once its bend is rounded.
        let fork = middle * 0.5 + (middle.lerp(from, 0.35) + middle.lerp(tip, 0.35)) * 0.25;
        m.tube(
            &[from, middle, tip],
            [w, w * 0.2],
            if near { 7 } else { 4 },
            0.0,
        );
        let mut grow = |m: &mut Model, start: Vec3, at: Vec3, w: f32, ball: f32| {
            if start.distance(at) > 0.05 {
                let bow = start.lerp(at, 0.5) + dice.direction() * start.distance(at) * 0.12;
                m.tube(
                    &[start, bow, at],
                    [w, w * 0.25],
                    if near { 5 } else { 3 },
                    0.0,
                );
            }
            let size = vec3(ball, ball * h.flat, ball) * dice.between(0.8, 1.2);
            let mass = Mass { at, size };
            if near {
                // Twigs into the leaves, seen from below and through the gaps.
                for _ in 0..4 {
                    let d = (dice.direction() + out * 0.5 + Vec3::Y * 0.3).normalize();
                    m.tube(&[at, at + d * size * 0.8], [w * 0.22, w * 0.05], 3, 0.0);
                }
            }
            masses.push(mass);
        };
        let ball = h.spread * (0.19 + 0.10 * (1.0 - t));
        grow(&mut m, tip, tip, w * 0.4, ball * 1.1);
        for (turn, up) in [(0.9, 0.5), (-0.85, 0.6), (0.2, 1.3)] {
            let b = a + turn * (0.8 + 0.4 * (k as f32 * 1.7 + turn).sin().abs());
            let way = vec3(b.cos(), h.rise * up, b.sin());
            grow(&mut m, fork, middle + way * r * 0.46, w * 0.42, ball);
        }
    }
    // The leader ends in leaves as well.
    masses.push(Mass {
        at: trunk[trunk.len() - 1] + Vec3::Y * h.spread * 0.10,
        size: vec3(1.0, h.flat, 1.0) * h.spread * 0.25,
    });
    let (cards, leaf) = if near {
        (h.cards, h.leaf)
    } else {
        (h.cards.div_ceil(4), h.leaf * 1.85)
    };
    for mass in &masses {
        m.puff(&mut leaves, mass, cards, leaf, crown, h.skin);
    }
    m.shade(&masses, 2.1 / h.spread);
    m.finish(h.height)
}

fn bush(detail: Detail) -> Model {
    let near = detail == Detail::Near;
    let mut m = Model::default();
    let mut dice = Dice(41);
    let mut leaves = Dice(42);
    let mut masses = Vec::new();
    for k in 0..11 {
        let a = k as f32 * 2.399_963;
        let r = 0.78 * (k as f32 / 11.0).sqrt();
        let tall = 0.95 - 0.55 * r + dice.between(-0.18, 0.18);
        let at = vec3(a.cos() * r, tall * 0.8, a.sin() * r);
        let size = vec3(1.0, 0.85, 1.0) * dice.between(0.26, 0.42);
        if near {
            let root = vec3(at.x * 0.15, -0.1, at.z * 0.15);
            m.tube(
                &[root, at * vec3(0.6, 0.55, 0.6), at],
                [0.022, 0.006],
                4,
                0.0,
            );
        }
        masses.push(Mass { at, size });
    }
    let (cards, leaf) = if near { (22, 0.17) } else { (6, 0.33) };
    for mass in &masses {
        m.puff(&mut leaves, mass, cards, leaf, vec3(0.0, 0.3, 0.0), BROAD);
    }
    m.shade(&masses, 2.6);
    m.finish(1.4)
}

/// A rosette of arching fronds.
fn fern(detail: Detail) -> Model {
    let (fronds, rows, wide) = if detail == Detail::Near {
        (13, 6, 0.115)
    } else {
        (7, 3, 0.17)
    };
    let mut m = Model::default();
    let mut dice = Dice(61);
    for k in 0..fronds {
        let a = k as f32 * 2.399_963 + dice.between(-0.25, 0.25);
        let out = vec3(a.cos(), 0.0, a.sin());
        let side = out.cross(Vec3::Y);
        // The inner ones are younger and stand up.
        let young = k as f32 / fronds as f32;
        let long = dice.between(0.62, 0.86) * (1.0 - 0.35 * young);
        let climb = 0.75 + 0.75 * young;
        let twist = side * dice.between(-0.12, 0.12);
        let luck = dice.roll();
        let mut last: Option<[u32; 2]> = None;
        for i in 0..rows {
            let t = i as f32 / (rows - 1) as f32;
            let p = out * long * t * (1.0 - 0.12 * t)
                + Vec3::Y * long * (climb * t - (climb * 0.62 + 0.10) * t * t)
                + twist * t * t;
            let slope = climb - 2.0 * (climb * 0.62 + 0.10) * t;
            let normal = (Vec3::Y - out * slope * 0.7).normalize();
            let open = 0.25 + 0.75 * t.sqrt();
            let sway = 0.03 * t * t;
            let l = m.corner(
                p - side * wide,
                normal,
                Vec2::new(0.0, 1.0 - t),
                FROND,
                open,
                sway,
            );
            let r = m.corner(
                p + side * wide,
                normal,
                Vec2::new(1.0, 1.0 - t),
                FROND,
                open,
                sway,
            );
            for c in [l, r] {
                m.corners[c as usize].luck = luck;
            }
            if let Some([a, b]) = last {
                m.indices.extend([a, b, l, b, r, l]);
            }
            last = Some([l, r]);
        }
    }
    m.finish(0.5)
}

/// Half the length of a fallen trunk of size 1, metres.
pub const LOG_HALF_M: f64 = 2.7;
/// Its place among the kinds.
pub const LOG: u32 = 8;

/// A fallen trunk along x, broken at both ends, with stubs of its branches.
fn log(detail: Detail) -> Model {
    let near = detail == Detail::Near;
    let mut m = Model::default();
    let mut dice = Dice(71);
    let half = LOG_HALF_M as f32;
    let joints: Vec<Vec3> = (0..6)
        .map(|k| {
            let t = k as f32 / 5.0;
            let bend = dice.direction() * 0.05;
            vec3((t * 2.0 - 1.0) * half, 0.16 + bend.y, bend.z * 2.0)
        })
        .collect();
    let widths = [0.27, 0.17];
    m.tube(&joints, widths, if near { 14 } else { 7 }, 0.0);
    // Pale wood where it broke.
    for (end, way, w) in [(0, -1.0_f32, widths[0]), (5, 1.0, widths[1])] {
        let n = Vec3::X * way;
        let middle = m.corner(joints[end] - n * 0.05, n, Vec2::ZERO, STONE, 0.6, 0.0);
        let rim: Vec<u32> = (0..12)
            .map(|k| {
                let (s, c) = (k as f32 * std::f32::consts::TAU / 12.0).sin_cos();
                let jag = n * dice.between(-0.03, 0.10);
                let at = joints[end] + vec3(0.0, c, s) * w + jag;
                m.corner(at, n, Vec2::ZERO, STONE, 0.6, 0.0)
            })
            .collect();
        for k in 0..12 {
            m.indices.extend([middle, rim[k], rim[(k + 1) % 12]]);
        }
    }
    for k in 0..7 {
        let t = 0.25 + 0.7 * (k as f32 + dice.roll()) / 7.0;
        let a = k as f32 * 2.399_963;
        let way = vec3(0.55, a.sin().abs() * 0.9 + 0.1, a.cos()).normalize();
        let from = vec3((t * 2.0 - 1.0) * half, 0.16, 0.0);
        let long = dice.between(0.35, 1.0);
        let bow = from + way * long * 0.5 + dice.direction() * 0.05;
        m.tube(
            &[from, bow, from + way * long + dice.direction() * 0.12],
            [0.055, 0.018],
            if near { 5 } else { 3 },
            0.0,
        );
    }
    for c in &mut m.corners {
        // Dark underneath, where it meets the ground.
        c.open = (0.35 + 1.1 * c.at.y).clamp(0.12, 0.9);
    }
    m.finish(0.5)
}

fn stone(seed: u32, shape: Vec3, worn: f32, detail: Detail) -> Model {
    let mut m = Model::default();
    let mut dice = Dice(seed);
    // A sphere cut by random planes gives flat faces and worn edges.
    let cuts: Vec<(Vec3, f32)> = (0..15)
        .map(|_| (dice.direction(), dice.between(0.50, 0.84)))
        .collect();
    let surface = |d: Vec3| {
        let mut r = 1.0_f32;
        for (n, limit) in &cuts {
            let c = d.dot(*n);
            if c > 0.05 {
                let s = limit / c;
                // Smooth minimum rounds the arrises.
                let h = (0.5 + 0.5 * (r - s) / worn).clamp(0.0, 1.0);
                r = r + (s - r) * h - worn * h * (1.0 - h);
            }
        }
        d * r * shape
    };
    let (rings, sides) = match detail {
        Detail::Near => (26_u32, 40_u32),
        Detail::Far => (10, 16),
    };
    for i in 0..=rings {
        for j in 0..=sides {
            let direction = |i: f32, j: f32| {
                let (s, c) = (i / rings as f32 * std::f32::consts::PI).sin_cos();
                let a = j / sides as f32 * std::f32::consts::TAU;
                vec3(s * a.cos(), c, s * a.sin())
            };
            let d = direction((i as f32).clamp(0.02, rings as f32 - 0.02), j as f32);
            let t = d.any_orthonormal_vector() * 0.03;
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

/// Tall grass gone to seed, with a few flowers among it.
fn hay(detail: Detail) -> Model {
    let near = detail == Detail::Near;
    let (stalks, wide) = if near { (22, 1.0) } else { (8, 2.2) };
    let mut m = Model::default();
    let mut dice = Dice(78);
    for stalk in 0..stalks {
        let a = dice.roll() * std::f32::consts::TAU;
        let r = dice.roll().sqrt() * 0.42;
        let root = vec3(a.cos() * r, -0.03, a.sin() * r);
        let b = a + dice.between(-1.2, 1.2);
        // Two in three bear an ear, the others are long leaves at their feet.
        let eared = stalk % 3 != 2;
        let tall = if eared {
            dice.between(0.62, 1.0)
        } else {
            dice.between(0.30, 0.55)
        };
        let lean = vec3(b.cos(), 0.0, b.sin()) * tall * dice.between(0.10, 0.34);
        let turn = dice.roll() * std::f32::consts::TAU;
        let side = vec3(turn.cos(), 0.0, turn.sin()) * wide;
        let normal = (Vec3::Y * 1.2 + lean * 1.5).normalize();
        let luck = dice.roll() * 0.78 + if eared { 0.22 } else { 0.0 };
        // How high along the stalk, and how wide there, metres.
        let rows: &[(f32, f32)] = match (eared, near) {
            (true, true) => &[
                (0.0, 0.0022),
                (0.45, 0.0016),
                (0.74, 0.0014),
                (0.80, 0.0085),
                (0.88, 0.0100),
                (0.95, 0.0060),
                (1.0, 0.0008),
            ],
            (true, false) => &[(0.0, 0.0024), (0.72, 0.0024), (0.85, 0.0100), (1.0, 0.0010)],
            _ => &[(0.0, 0.0050), (0.5, 0.0042), (1.0, 0.0004)],
        };
        let first = m.corners.len();
        let mut last: Option<[u32; 2]> = None;
        for &(t, width) in rows {
            let p = root + Vec3::Y * tall * (t - 0.10 * t * t * t) + lean * t * t * t.sqrt();
            let open = 0.18 + 0.82 * t;
            let sway = 0.075 * t * t;
            let l = m.corner(
                p - side * width,
                normal,
                Vec2::new(0.0, t),
                BLADE,
                open,
                sway,
            );
            let r = m.corner(
                p + side * width,
                normal,
                Vec2::new(1.0, t),
                BLADE,
                open,
                sway,
            );
            if let Some([a, b]) = last {
                m.indices.extend([a, b, l, b, r, l]);
            }
            last = Some([l, r]);
        }
        for c in &mut m.corners[first..] {
            c.luck = luck;
        }
    }
    // Spikes of blossom, a whorl above a whorl.
    for _ in 0..if near { 5 } else { 2 } {
        let a = dice.roll() * std::f32::consts::TAU;
        let r = dice.roll().sqrt() * 0.36;
        let top = dice.between(0.48, 0.80);
        for k in 0..if near { 5 } else { 2 } {
            let heart = vec3(a.cos() * r, top - k as f32 * 0.036, a.sin() * r);
            let size = (0.016 + 0.004 * k as f32) * if near { 1.0 } else { 1.7 };
            let tilt = (Vec3::Y + dice.direction() * 0.5).normalize();
            let x = tilt.any_orthonormal_vector();
            let z = tilt.cross(x);
            let middle = m.corner(
                heart + tilt * size * 0.5,
                heart,
                Vec2::ONE,
                PETAL,
                1.0,
                0.045,
            );
            let rim: Vec<u32> = (0..5)
                .map(|j| {
                    let (s, c) = (j as f32 * std::f32::consts::TAU / 5.0).sin_cos();
                    m.corner(
                        heart + (x * c + z * s) * size,
                        heart,
                        Vec2::ONE,
                        PETAL,
                        1.0,
                        0.045,
                    )
                })
                .collect();
            for j in 0..5 {
                m.indices.extend([middle, rim[j], rim[(j + 1) % 5]]);
            }
        }
    }
    m.finish(1.0)
}

fn tuft(detail: Detail) -> Model {
    let (blades, wide, rows) = if detail == Detail::Near {
        (46, 1.0, 4)
    } else {
        (13, 2.3, 3)
    };
    let mut m = Model::default();
    let mut dice = Dice(77);
    for blade in 0..blades {
        let a = dice.roll() * std::f32::consts::TAU;
        let r = dice.roll().sqrt() * 0.40;
        let root = vec3(a.cos() * r, -0.02, a.sin() * r);
        let b = a + dice.between(-1.6, 1.6);
        let tall = dice.between(0.14, 0.46) * dice.between(0.75, 1.0);
        let lean = vec3(b.cos(), 0.0, b.sin()) * tall * dice.between(0.15, 0.85);
        let turn = dice.roll() * std::f32::consts::TAU;
        let side = vec3(turn.cos(), 0.0, turn.sin()) * dice.between(0.0035, 0.0075) * wide;
        let normal =
            (Vec3::Y * 1.2 + lean * 1.5 + side.cross(Vec3::Y).normalize() * 0.35).normalize();
        // A few blades have gone to straw.
        let luck = if blade % 7 == 3 {
            1.0
        } else {
            dice.roll() * 0.7
        };
        let first = m.corners.len();
        let mut last: Option<[u32; 2]> = None;
        for k in 0..rows {
            let t = k as f32 / (rows - 1) as f32;
            let p = root + Vec3::Y * tall * (t - 0.30 * t * t) + lean * t * t;
            let w = side * (1.0 - t * t).max(0.05);
            let open = 0.22 + 0.78 * t;
            let sway = 0.035 * t * t;
            let l = m.corner(p - w, normal, Vec2::new(0.0, t), BLADE, open, sway);
            let r = m.corner(p + w, normal, Vec2::new(1.0, t), BLADE, open, sway);
            if let Some([a, b]) = last {
                m.indices.extend([a, b, l, b, r, l]);
            }
            last = Some([l, r]);
        }
        for c in &mut m.corners[first..] {
            c.luck = luck;
        }
    }
    // Flower heads: flat stars. The shader unfolds them on the tufts that bloom.
    for _ in 0..if detail == Detail::Near { 7 } else { 3 } {
        let a = dice.roll() * std::f32::consts::TAU;
        let r = dice.roll().sqrt() * 0.34;
        let heart = vec3(a.cos() * r, dice.between(0.24, 0.42), a.sin() * r);
        let size = dice.between(0.017, 0.032) * if detail == Detail::Near { 1.0 } else { 1.5 };
        let tilt = (Vec3::Y + dice.direction() * 0.45).normalize();
        let x = tilt.any_orthonormal_vector();
        let z = tilt.cross(x);
        let middle = m.corner(heart, heart, Vec2::ZERO, PETAL, 1.0, 0.03);
        let rim: Vec<u32> = (0..10)
            .map(|k| {
                let (s, c) = (k as f32 * std::f32::consts::TAU / 10.0).sin_cos();
                let long = size * if k % 2 == 0 { 1.0 } else { 0.55 };
                let at = heart + (x * c + z * s) * long + tilt * size * 0.25;
                m.corner(at, heart, Vec2::new(0.0, 1.0), PETAL, 1.0, 0.03)
            })
            .collect();
        for k in 0..10 {
            m.indices.extend([middle, rim[k], rim[(k + 1) % 10]]);
        }
    }
    m.finish(0.46)
}

/// Every kind from close by, then from further off. Order matches the kinds in `plant.wgsl`.
pub fn models() -> [[Model; 2]; 13] {
    let oak = Habit {
        seed: 21,
        height: 13.5,
        girth: 0.023,
        spread: 5.2,
        base: 0.30,
        limbs: 14,
        rise: 0.55,
        flat: 0.72,
        cards: 34,
        leaf: 0.44,
        skin: BROAD,
    };
    let thorn = Habit {
        seed: 22,
        height: 8.5,
        girth: 0.023,
        spread: 5.2,
        base: 0.52,
        limbs: 11,
        rise: 0.42,
        flat: 0.36,
        cards: 24,
        leaf: 0.38,
        skin: BROAD,
    };
    let beech = Habit {
        seed: 23,
        height: 17.0,
        girth: 0.023,
        spread: 4.3,
        base: 0.24,
        limbs: 18,
        rise: 0.85,
        flat: 0.95,
        cards: 27,
        leaf: 0.44,
        skin: BROAD,
    };
    let pine = Habit {
        seed: 24,
        height: 19.0,
        girth: 0.016,
        spread: 3.5,
        base: 0.58,
        limbs: 13,
        rise: 0.38,
        flat: 0.55,
        cards: 34,
        leaf: 0.42,
        skin: NEEDLE,
    };
    let birch = Habit {
        seed: 25,
        height: 14.5,
        girth: 0.0105,
        spread: 3.1,
        base: 0.26,
        limbs: 17,
        rise: 1.0,
        flat: 1.15,
        cards: 20,
        leaf: 0.34,
        skin: BROAD,
    };
    let both = |make: &dyn Fn(Detail) -> Model| [make(Detail::Near), make(Detail::Far)];
    let rock = |seed, shape, worn| both(&|d| stone(seed, shape, worn, d));
    [
        both(&spruce),
        both(&|d| leafy(&oak, d)),
        both(&|d| leafy(&thorn, d)),
        both(&|d| leafy(&beech, d)),
        both(&|d| leafy(&pine, d)),
        both(&|d| leafy(&birch, d)),
        both(&bush),
        both(&fern),
        both(&log),
        rock(31, vec3(1.0, 0.72, 0.86), 0.05),
        rock(35, vec3(2.5, 1.35, 1.9), 0.018),
        both(&hay),
        both(&tuft),
    ]
}

/// Radius and height of what stops a walker, for a model of size 1. Bushes and grass give way.
pub const SOLID: [Option<[f64; 2]>; 13] = [
    Some([0.30, 14.0]),
    Some([0.36, 11.0]),
    Some([0.24, 7.0]),
    Some([0.45, 14.0]),
    Some([0.33, 15.0]),
    Some([0.18, 12.0]),
    None,
    None,
    Some([0.27, 0.42]),
    Some([0.86, 0.60]),
    Some([1.9, 1.25]),
    None,
    None,
];

pub const LEAF_SIZE: usize = 512;
pub const LEAF_LAYERS: usize = 3;

/// One texel of a skin: tone, coverage, and which way the surface leans to the right and up.
#[derive(Clone, Copy)]
struct Skin {
    tone: f32,
    cover: f32,
    lean: Vec2,
}

const BARE: Skin = Skin {
    tone: 0.4,
    cover: 0.0,
    lean: Vec2::ZERO,
};

/// A leafy sprig, a needled twig and the frond of a fern, with mips after each layer.
pub fn leaves() -> (Vec<[u8; 4]>, u32) {
    let mut all = Vec::new();
    let mut levels = 0;
    for layer in 0..LEAF_LAYERS {
        let mut image = match layer {
            0 => sprig(),
            1 => twig(),
            _ => frond(),
        };
        let mut n = LEAF_SIZE;
        levels = 0;
        loop {
            // Keep cut-outs from thinning as they shrink.
            let gain = 1.0 + 0.05 * levels as f32;
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            all.extend(image.iter().map(|s| {
                [
                    byte(s.tone),
                    byte(s.cover * gain),
                    byte(s.lean.x * 0.5 + 0.5),
                    byte(s.lean.y * 0.5 + 0.5),
                ]
            }));
            levels += 1;
            if n == 4 {
                break;
            }
            let half = n / 2;
            image = (0..half * half)
                .map(|i| {
                    let at = (i / half) * 2 * n + (i % half) * 2;
                    let four = [at, at + 1, at + n, at + n + 1].map(|j| image[j]);
                    let cover: f32 = four.iter().map(|p| p.cover).sum();
                    if cover <= 0.0 {
                        return BARE;
                    }
                    let tone: f32 = four.iter().map(|p| p.tone * p.cover).sum();
                    let lean: Vec2 = four.iter().map(|p| p.lean * p.cover).sum();
                    Skin {
                        tone: tone / cover,
                        cover: cover * 0.25,
                        lean: lean / cover,
                    }
                })
                .collect();
            n = half;
        }
    }
    (all, levels)
}

/// Paint one leaf: a pointed oval from `root` along `along`, folded at its midrib, with veins.
fn blade(image: &mut [Skin], root: Vec2, along: Vec2, width: f32, tone: f32, tilt: Vec2) {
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
                let rib = 1.0 + 0.30 * (1.0 - (s.abs() / 1.5).min(1.0));
                // Side veins run forward from the rib.
                let vein = ((t * length - s.abs() * 0.8) * 0.75).sin();
                let edge = 1.0 - 0.22 * (s.abs() / half).powi(4);
                let fold = if s > 0.0 { 1.0 } else { -1.0 };
                let across = Vec2::new(dir.y, -dir.x) * fold * if width > 3.0 { 0.38 } else { 0.0 };
                // Rows count downward, the card's own up runs the other way.
                let lean = tilt + Vec2::new(across.x, -across.y) + Vec2::new(0.0, 0.05 * vein);
                image[(y * n + x) as usize] = Skin {
                    tone: (tone * rib * edge * (1.0 + 0.05 * vein)).clamp(0.0, 1.0),
                    cover: 1.0,
                    lean: lean.clamp_length_max(0.95),
                };
            }
        }
    }
}

/// A forking shoot with loose leaves, open enough to see through.
fn sprig() -> Vec<Skin> {
    let mut image = vec![BARE; LEAF_SIZE * LEAF_SIZE];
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
        let length = dice.between(26.0, 45.0);
        let tone = 0.20 + 0.32 * i as f32 / count as f32 + dice.between(-0.07, 0.14);
        blade(
            &mut image,
            at,
            Vec2::from_angle(turn) * length,
            length * 0.25,
            tone,
            Vec2::new(dice.between(-0.6, 0.6), dice.between(-0.6, 0.6)),
        );
    }
    image
}

/// The frond of a fern: leaflets along both sides of side ribs, which shorten toward the tip.
fn frond() -> Vec<Skin> {
    let mut image = vec![BARE; LEAF_SIZE * LEAF_SIZE];
    let mut dice = Dice(7);
    let n = LEAF_SIZE as f32;
    const RIBS: u32 = 18;
    for k in 0..RIBS * 2 {
        let t = (k / 2) as f32 / RIBS as f32;
        let side = if k % 2 == 0 { 1.0 } else { -1.0 };
        let root = Vec2::new(n * 0.5, n * (0.93 - 0.90 * t.powf(0.92)));
        let shape = (0.45 + 3.2 * t).min(1.0) * (1.0 - t).powf(0.75);
        let reach = n * 0.46 * shape * dice.between(0.90, 1.05) + 8.0;
        let way = Vec2::from_angle(-0.32 - 0.35 * t) * Vec2::new(side, 1.0);
        let tilt = Vec2::new(side * 0.25, dice.between(-0.2, 0.2));
        let steps = (reach / 7.5) as u32 + 1;
        for s in 0..steps {
            let u = s as f32 / steps as f32;
            let p = root + way * reach * u;
            let long = (reach * 0.085 * (1.0 - u * 0.8)).clamp(4.0, 12.5);
            for turn in [-1.0_f32, 1.0] {
                let leaf = Vec2::from_angle(turn * 1.0).rotate(way) * long;
                let tone = 0.34 + 0.16 * u + dice.between(-0.05, 0.08);
                blade(&mut image, p, leaf, 3.4, tone, tilt);
            }
        }
        blade(&mut image, root, way * reach, 2.4, 0.46, tilt);
    }
    // The stalk.
    let foot = Vec2::new(n * 0.5, n - 1.0);
    blade(
        &mut image,
        foot,
        Vec2::new(0.0, -n * 0.96),
        4.0,
        0.42,
        Vec2::ZERO,
    );
    image
}

/// A spruce branch: ragged side twigs, bristling with needles.
fn twig() -> Vec<Skin> {
    let mut image = vec![BARE; LEAF_SIZE * LEAF_SIZE];
    let mut dice = Dice(6);
    let n = LEAF_SIZE as f32;
    for k in 0..34 {
        let t = k as f32 / 34.0;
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
                    * dice.between(8.0, 15.0);
                let tone = 0.18 + 0.30 * u + dice.between(-0.08, 0.16);
                let tilt = Vec2::new(dice.between(-0.5, 0.5), dice.between(-0.5, 0.5));
                blade(&mut image, p, e, 1.3, tone, tilt);
            }
        }
    }
    image
}
