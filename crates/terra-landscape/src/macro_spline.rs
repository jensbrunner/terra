//! Cubic Hermite relief correction for the macro parent.
//!
//! This is the same cell-centre/corner reconstruction the core uses for field
//! interpolation, extended with a tangential height grade at each anchor. The
//! correction is added by `macro_terrain` after the structural bed and is
//! clamped there to ±360 m.
//!
//! # Shared-anchor rule
//!
//! Every mesh vertex (“corner”) is shared by all incident cells. Its height is
//! the average of those cells' physical beds; its grade is the average of the
//! same cells' tangential grades, projected into the tangent plane. A pair of
//! anchors on a shared edge therefore defines the same correction from either
//! side of that edge, which keeps the parent continuous across the physical
//! mesh and across cube seams.
//!
//! # Weights
//!
//! Barycentric weights are reduced by their minimum: the centre anchor carries
//! `3 × min(w)`, each corner carries `w[k] - min(w)`. The anchor weights sum to
//! 1, and a pair contributes only where both weights are positive. At a cell
//! boundary the common weight is zero, so only the two shared edge anchors
//! remain and the correction is continuous.
//!
//! Units: heights are metres relative to sea datum, grades metres per metre and
//! [`ReliefSpline::correction`] returns metres.
//!
//! See `docs/04-landscape.md` §2.

use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, mesh::Icosphere};

/// Precomputed Hermite anchors for one immutable physical bed.
pub(crate) struct ReliefSpline {
    /// Tangential bed grade at each cell centre, metres per metre.
    center_grade: Box<[DVec3]>,
    /// Averaged height and grade at each mesh vertex.
    corners: Box<[Corner]>,
}

/// A mesh vertex anchor, averaged over its incident cells.
#[derive(Default)]
struct Corner {
    /// Average bed height in metres relative to sea datum.
    height_m: f64,
    /// Average tangential grade, metres per metre.
    grade: DVec3,
    /// Number of incident cells averaged in.
    count: u32,
}

impl ReliefSpline {
    /// Average the physical bed and cell-centre grades onto mesh vertices.
    ///
    /// `bed` is indexed by cell and is the authoritative physical bed;
    /// `center_grade` is supplied by the macro builder and uses the same cell
    /// order.
    pub(crate) fn new(mesh: &Icosphere, bed: &[f64], center_grade: Box<[DVec3]>) -> Self {
        let mut corners: Vec<_> = (0..mesh.vertices().len())
            .map(|_| Corner::default())
            .collect();
        for (i, cell) in mesh.cells().iter().enumerate() {
            for &j in &cell.corners {
                let corner = &mut corners[j as usize];
                corner.height_m += bed[i];
                corner.grade += center_grade[i];
                corner.count += 1;
            }
        }
        for (corner, &p) in corners.iter_mut().zip(mesh.vertices()) {
            let inverse = f64::from(corner.count).recip();
            corner.height_m *= inverse;
            corner.grade = (corner.grade - p * corner.grade.dot(p)) * inverse;
        }
        Self {
            center_grade,
            corners: corners.into_boxed_slice(),
        }
    }

    /// Cubic Hermite correction to the core's center/corner reconstruction.
    ///
    /// Returns metres to add to the structural bed. `p` must be a valid unit
    /// planet direction. A pair contributes only where both weights are
    /// positive. Along a shared edge the two shared anchors define the entire
    /// correction, so neighbours cannot disagree.
    pub(crate) fn correction(&self, mesh: &Icosphere, bed: &[f64], p: DVec3) -> f64 {
        let (i, w) = mesh.locate(p).expect("valid planet direction");
        // Drop the common (smallest) barycentric weight into the centre anchor;
        // corner k receives whatever is left of its own weight.
        let center_weight = w[0].min(w[1]).min(w[2]).max(0.0);
        let cell = &mesh.cells()[i];
        let a = Anchor {
            p: cell.center,
            h: bed[i],
            grade: self.center_grade[i],
            w: 3.0 * center_weight,
        };
        let other = std::array::from_fn::<_, 3, _>(|k| {
            let j = cell.corners[k] as usize;
            Anchor {
                p: mesh.vertices()[j],
                h: self.corners[j].height_m,
                grade: self.corners[j].grade,
                w: (w[k] - center_weight).max(0.0),
            }
        });
        let [b, c, d] = other;
        edge(a, b) + edge(a, c) + edge(a, d) + edge(b, c) + edge(b, d) + edge(c, d)
    }
}

/// A weighted Hermite anchor: position, height, tangential grade and weight.
#[derive(Clone, Copy)]
struct Anchor {
    /// Unit direction of the anchor.
    p: DVec3,
    /// Height in metres.
    h: f64,
    /// Tangential grade in metres per metre.
    grade: DVec3,
    /// Reduced barycentric weight in `0..=1`.
    w: f64,
}

/// Cubic Hermite contribution of one anchor pair.
///
/// `skew` is how far each endpoint's grade predicts a different drop than the
/// actual height difference. A consistent linear field has both skews at zero.
/// Pairs with a zero weight do not contribute, so only anchors that actually
/// bracket the sample affect the correction.
fn edge(a: Anchor, b: Anchor) -> f64 {
    if a.w == 0.0 || b.w == 0.0 {
        return 0.0;
    }
    let chord_m = (b.p - a.p) * PLANET_RADIUS_M;
    let drop = b.h - a.h;
    let skew_a = a.grade.dot(chord_m) - drop;
    let skew_b = b.grade.dot(chord_m) - drop;
    a.w * b.w * (a.w * skew_a - b.w * skew_b)
}
