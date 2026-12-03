use glam::DVec3;

pub const MAX_LEVEL: u8 = 19;

/// Face axes are defined so increasing U then V yields an outward-facing normal.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Face {
    East,
    West,
    Forward,
    Back,
    North,
    South,
}

impl Face {
    pub const ALL: [Self; 6] = [
        Self::East,
        Self::West,
        Self::Forward,
        Self::Back,
        Self::North,
        Self::South,
    ];

    fn cube(self, scale: f64, u: f64, v: f64) -> DVec3 {
        match self {
            Self::East => DVec3::new(scale, u, v),
            Self::West => DVec3::new(-scale, -u, v),
            Self::Forward => DVec3::new(-u, scale, v),
            Self::Back => DVec3::new(u, -scale, v),
            Self::North => DVec3::new(u, v, scale),
            Self::South => DVec3::new(-u, v, -scale),
        }
    }

    pub fn coordinates(p: DVec3) -> (Self, f64, f64) {
        let a = p.abs();
        let (face, u, v, major) = if a.x >= a.y && a.x >= a.z {
            if p.x >= 0.0 {
                (Self::East, p.y, p.z, a.x)
            } else {
                (Self::West, -p.y, p.z, a.x)
            }
        } else if a.y >= a.z {
            if p.y >= 0.0 {
                (Self::Forward, -p.x, p.z, a.y)
            } else {
                (Self::Back, p.x, p.z, a.y)
            }
        } else if p.z >= 0.0 {
            (Self::North, p.x, p.y, a.z)
        } else {
            (Self::South, -p.x, p.y, a.z)
        };
        (face, 0.5 * (u / major + 1.0), 0.5 * (v / major + 1.0))
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TileKey {
    face: Face,
    level: u8,
    x: u32,
    y: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Edge {
    Left,
    Right,
    Bottom,
    Top,
}

impl Edge {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Bottom, Self::Top];

    pub const fn mask(self) -> u8 {
        1 << (self as u8)
    }
}

impl TileKey {
    pub const fn root(face: Face) -> Self {
        Self {
            face,
            level: 0,
            x: 0,
            y: 0,
        }
    }

    pub fn at(direction: DVec3, level: u8) -> Self {
        assert!(level <= MAX_LEVEL);
        let (face, u, v) = Face::coordinates(direction);
        let count = 1 << level;
        let index = |p: f64| ((p * f64::from(count)) as u32).min(count - 1);
        Self {
            face,
            level,
            x: index(u),
            y: index(v),
        }
    }

    pub const fn level(self) -> u8 {
        self.level
    }

    pub fn parent(self) -> Option<Self> {
        self.level.checked_sub(1).map(|level| Self {
            level,
            x: self.x / 2,
            y: self.y / 2,
            ..self
        })
    }

    pub fn children(self) -> [Self; 4] {
        assert!(self.level < MAX_LEVEL);
        std::array::from_fn(|i| Self {
            level: self.level + 1,
            x: 2 * self.x + i as u32 % 2,
            y: 2 * self.y + i as u32 / 2,
            ..self
        })
    }

    /// Uses integer lattice coordinates before normalization so shared dyadic samples agree.
    pub fn sample(self, segments: u32, x: u32, y: u32) -> DVec3 {
        self.sample_halo(segments, i64::from(x), i64::from(y))
    }

    pub(crate) fn sample_halo(self, segments: u32, x: i64, y: i64) -> DVec3 {
        let total = f64::from(segments) * f64::from(1 << self.level);
        let u = 2.0 * (i64::from(self.x) * i64::from(segments) + x) as f64 - total;
        let v = 2.0 * (i64::from(self.y) * i64::from(segments) + y) as f64 - total;
        self.face.cube(1.0, u / total, v / total).normalize()
    }

    pub fn local_coordinates(self, direction: DVec3) -> Option<(f64, f64)> {
        let (face, u, v) = Face::coordinates(direction);
        let scale = f64::from(1 << self.level);
        let u = u * scale - f64::from(self.x);
        let v = v * scale - f64::from(self.y);
        if face != self.face
            || !(-1e-12..=1.0 + 1e-12).contains(&u)
            || !(-1e-12..=1.0 + 1e-12).contains(&v)
        {
            return None;
        }
        Some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
    }

    pub fn center(self) -> DVec3 {
        self.sample(2, 1, 1)
    }

    pub fn neighbor(self, edge: Edge) -> Self {
        let total = f64::from(1 << self.level);
        let (x, y) = match edge {
            Edge::Left => (-0.25, 0.5),
            Edge::Right => (1.25, 0.5),
            Edge::Bottom => (0.5, -0.25),
            Edge::Top => (0.5, 1.25),
        };
        let u = 2.0 * (f64::from(self.x) + x) / total - 1.0;
        let v = 2.0 * (f64::from(self.y) + y) / total - 1.0;
        Self::at(self.face.cube(1.0, u, v), self.level)
    }
}
