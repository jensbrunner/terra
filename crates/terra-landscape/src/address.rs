//! Cube-sphere addressing.
//!
//! A purely geographic quadtree over six cube faces. It is independent of the
//! physical icosphere: a tile is a reconstruction domain or draw patch, never a
//! simulation cell. See `docs/04-landscape.md` §1.
//!
//! # Conventions
//!
//! * Each face maps face-local U/V (both in `0..=1`) through `Face::cube` to an
//!   unnormalized cube position, then normalizes it to a unit direction.
//! * Axes are chosen so increasing U then V yields an outward-facing normal.
//! * Level 0 is one tile per face; level `L` has `2^L × 2^L` tiles per face.
//!   [`MAX_LEVEL`] bounds the quadtree.
//! * [`TileKey::at`] splits a unit direction on its largest-magnitude axis.
//!   Exact ties on `|x|`, `|y|`, `|z|` resolve x → y → z, so every direction has
//!   exactly one face.
//! * Lattice sample coordinates are integers before normalization. Two tiles
//!   that address the same dyadic point therefore produce bit-identical
//!   directions, which is what lets reconstructed terrain agree across shared
//!   cube edges.
//!
//! Units: [`TileKey::sample`] and the neighbour helpers return unit `DVec3`
//! directions; [`TileKey::local_coordinates`] returns dimensionless tile-local
//! coordinates.
//!
//! See `docs/04-landscape.md` §1 and `docs/02-architecture.md` for the
//! planet-fixed frame.

use glam::DVec3;

/// Deepest supported quadtree level. Level 19 has `2^19 × 2^19` tiles per face.
pub const MAX_LEVEL: u8 = 19;

/// One face of the addressing cube.
///
/// Face axes are defined so increasing U then V yields an outward-facing normal.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Face {
    /// Major axis `+X`.
    East,
    /// Major axis `-X`; U is mirrored so the face basis stays right-handed.
    West,
    /// Major axis `+Y`.
    Forward,
    /// Major axis `-Y`; U is mirrored.
    Back,
    /// Major axis `+Z` (north).
    North,
    /// Major axis `-Z`; U is mirrored.
    South,
}

impl Face {
    /// All six faces in a stable order.
    pub const ALL: [Self; 6] = [
        Self::East,
        Self::West,
        Self::Forward,
        Self::Back,
        Self::North,
        Self::South,
    ];

    /// Map face-local U/V to an unnormalized cube position.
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

    /// Split a unit direction into its dominant face and face-local U/V.
    ///
    /// U and V are in `0..=1`. The dominant axis is the largest absolute
    /// component; exact ties resolve x → y → z, giving every direction a single
    /// deterministic face even on a cube edge.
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

    /// Face-local U/V in `0..=1` back to a unit direction.
    ///
    /// This is the inverse of [`Face::coordinates`] before normalization and
    /// matches the shader's cube-plane addressing exactly.
    pub fn direction(self, u: f64, v: f64) -> DVec3 {
        self.cube(1.0, 2.0 * u - 1.0, 2.0 * v - 1.0).normalize()
    }
}

/// A quadtree tile on one cube face.
///
/// Level 0 covers the whole face; level `L` has `2^L × 2^L` tiles. `x` and `y`
/// are the tile indices along U and V, in `0..2^L`. This is an addressing key
/// only; it carries no physical cell or terrain state.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TileKey {
    face: Face,
    level: u8,
    x: u32,
    y: u32,
}

/// One edge of a tile in its local U/V frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Edge {
    /// Low U boundary, `x == 0`.
    Left,
    /// High U boundary, `x + 1 == 2^L`.
    Right,
    /// Low V boundary, `y == 0`.
    Bottom,
    /// High V boundary, `y + 1 == 2^L`.
    Top,
}

impl Edge {
    /// All four edges in a stable order.
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Bottom, Self::Top];

    /// Single-bit mask for stitch and coarse-edge bookkeeping.
    pub const fn mask(self) -> u8 {
        1 << (self as u8)
    }
}

impl TileKey {
    /// The level-0 tile covering `face`.
    pub const fn root(face: Face) -> Self {
        Self {
            face,
            level: 0,
            x: 0,
            y: 0,
        }
    }

    /// Resolve `direction` to a tile at `level`.
    ///
    /// `level` must be `<= MAX_LEVEL`. U/V exactly at `1.0` are clamped to the
    /// last index, so the face edge cannot produce an out-of-range tile.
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

    /// The face this tile belongs to.
    pub const fn face(self) -> Face {
        self.face
    }

    /// Tile indices `[x, y]` in U/V order.
    pub const fn indices(self) -> [u32; 2] {
        [self.x, self.y]
    }

    /// Quadtree level, `0..=MAX_LEVEL`.
    pub const fn level(self) -> u8 {
        self.level
    }

    /// The parent tile, or `None` at level 0.
    pub fn parent(self) -> Option<Self> {
        self.level.checked_sub(1).map(|level| Self {
            level,
            x: self.x / 2,
            y: self.y / 2,
            ..self
        })
    }

    /// The four children in `(x parity, y parity)` order:
    /// `(even, even)`, `(odd, even)`, `(even, odd)`, `(odd, odd)`.
    ///
    /// Panics at `MAX_LEVEL`.
    pub fn children(self) -> [Self; 4] {
        assert!(self.level < MAX_LEVEL);
        std::array::from_fn(|i| Self {
            level: self.level + 1,
            x: 2 * self.x + i as u32 % 2,
            y: 2 * self.y + i as u32 / 2,
            ..self
        })
    }

    /// Unit direction at lattice sample `(x, y)` of a `segments × segments`
    /// subdivision of this tile.
    ///
    /// Coordinates are built as integers before normalization, so the same
    /// dyadic sample reached through different tiles (including nested levels)
    /// is bit-identical. `x` and `y` must be in `0..=segments`.
    pub fn sample(self, segments: u32, x: u32, y: u32) -> DVec3 {
        self.sample_halo(segments, i64::from(x), i64::from(y))
    }

    /// Like `sample`, but allows lattice coordinates outside the tile so callers
    /// can probe across an edge. Shares the integer-coordinate rule.
    pub(crate) fn sample_halo(self, segments: u32, x: i64, y: i64) -> DVec3 {
        let total = f64::from(segments) * f64::from(1 << self.level);
        let u = 2.0 * (i64::from(self.x) * i64::from(segments) + x) as f64 - total;
        let v = 2.0 * (i64::from(self.y) * i64::from(segments) + y) as f64 - total;
        self.face.cube(1.0, u / total, v / total).normalize()
    }

    /// Map `direction` to tile-local `(u, v)` in `0..=1`, or `None` if it lies
    /// on the opposite hemisphere or outside this tile.
    ///
    /// Uses dot products against the face basis; a shared edge is accepted by
    /// both incident tiles up to a `1e-12` tolerance.
    pub fn local_coordinates(self, direction: DVec3) -> Option<(f64, f64)> {
        let normal = self.face.cube(1.0, 0.0, 0.0);
        let major = direction.dot(normal);
        if major <= 0.0 {
            return None;
        }
        let u = 0.5 * (direction.dot(self.face.cube(0.0, 1.0, 0.0)) / major + 1.0);
        let v = 0.5 * (direction.dot(self.face.cube(0.0, 0.0, 1.0)) / major + 1.0);
        let scale = f64::from(1 << self.level);
        let u = u * scale - f64::from(self.x);
        let v = v * scale - f64::from(self.y);
        if !(-1e-12..=1.0 + 1e-12).contains(&u) || !(-1e-12..=1.0 + 1e-12).contains(&v) {
            return None;
        }
        Some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
    }

    /// Unit direction at the tile centre.
    pub fn center(self) -> DVec3 {
        self.sample(2, 1, 1)
    }

    /// The same-level tile across `edge`, crossing cube faces when needed.
    ///
    /// Projects a point a quarter-tile outside the edge onto the cube and
    /// re-addresses it with `at`. Face ties therefore follow the same x → y → z
    /// rule as any other direction, so the result is deterministic.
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
