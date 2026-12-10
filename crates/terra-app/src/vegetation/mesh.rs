//! Procedural tree and grass meshes for the vegetation stream.
//!
//! Everything here is authored geometry: local Y is up, one unit is one nominal
//! metre, colour is baked per vertex and no external mesh, texture or licence is
//! involved. [`tree`] builds three crown variants at three detail levels;
//! [`grass`] builds one clump. A mesh is shared by every instance at that LOD, so
//! vertex/index count, not plant count, determines payload. The renderer keeps
//! them in `RENDER_WORLD` only.
//!
//! Detail 0 keeps three crown lobes for distance, detail 1 adds the trunk and four
//! branches, and detail 2 adds near-round lobes and tufts. See `docs/05-rendering-app.md`
//! §8 and `PLAN/results/08-RESULTS.md`.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

/// Mutable vertex buffers for one shape; [`Shape::build`] turns them into a mesh.
#[derive(Default)]
pub(super) struct Shape {
    position: Vec<[f32; 3]>,
    normal: Vec<[f32; 3]>,
    color: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Shape {
    /// Build a triangle-list mesh and return `(mesh, triangles, payload_bytes)`.
    ///
    /// Payload is `40` bytes per vertex (position + normal + RGBA colour) plus
    /// `4` per index. The lab reports this as the shared mesh payload.
    pub(super) fn build(self) -> (Mesh, usize, usize) {
        let triangles = self.indices.len() / 3;
        let bytes = self.position.len() * 40 + self.indices.len() * 4;
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.position)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normal)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.color)
        .with_inserted_indices(Indices::U32(self.indices));
        (mesh, triangles, bytes)
    }

    fn vertex(&mut self, position: Vec3, normal: Vec3, color: Vec3) {
        self.position.push(position.to_array());
        self.normal.push(normal.to_array());
        self.color.push(color.extend(1.0).to_array());
    }

    /// Append a closed tube of `sides` around each row, with radii per length
    /// step. Used for trunks and branches; `rows` must be at least 2.
    fn rings(
        &mut self,
        sides: u32,
        rows: u32,
        mut vertex: impl FnMut(u32, u32) -> (Vec3, Vec3, Vec3),
    ) {
        let base = self.position.len() as u32;
        for row in 0..rows {
            for side in 0..sides {
                let (position, normal, color) = vertex(side, row);
                self.vertex(position, normal, color);
            }
        }
        for row in 0..rows - 1 {
            for side in 0..sides {
                let a = base + row * sides + side;
                let b = base + row * sides + (side + 1) % sides;
                self.indices
                    .extend([a, a + sides, b, b, a + sides, b + sides]);
            }
        }
    }

    /// Tapered branch segment from `start` to `end` with `radii` along it.
    /// Normals point radially outward; bark colour is a fixed earth-brown with a
    /// slight azimuthal variation so the trunk is not flat.
    fn branch(&mut self, start: Vec3, end: Vec3, radii: &[f32], sides: u32) {
        let turn = Quat::from_rotation_arc(Vec3::Y, (end - start).normalize());
        self.rings(sides, radii.len() as u32, |side, row| {
            let angle = std::f32::consts::TAU * side as f32 / sides as f32;
            let normal = turn * Vec3::new(angle.cos(), 0.0, angle.sin());
            let t = row as f32 / (radii.len() - 1) as f32;
            let bark = Vec3::new(0.105, 0.063, 0.037) * (0.74 + 0.31 * (angle * 3.0).cos().abs());
            (
                start.lerp(end, t) + radii[row as usize] * normal,
                normal,
                bark,
            )
        });
    }

    /// A lobed crown as a deformed sphere: 9×6 rings near, 6×4 far. `phase`
    /// decorrelates neighbouring crowns; the lobing and light are procedural and
    /// deterministic, so the same variant always looks the same.
    fn foliage(&mut self, center: Vec3, radius: Vec3, tint: Vec3, near: bool, phase: f32) {
        let (sides, rows) = if near { (9, 6) } else { (6, 4) };
        self.rings(sides, rows, |side, row| {
            let azimuth =
                std::f32::consts::TAU * (side as f32 + 0.30 * (row % 2) as f32) / sides as f32;
            let elevation = (row as f32 / (rows - 1) as f32 - 0.5) * 3.13;
            let n = Vec3::new(
                azimuth.cos() * elevation.cos(),
                elevation.sin(),
                azimuth.sin() * elevation.cos(),
            );
            let lobed = 1.0
                + 0.19 * (3.0 * azimuth + phase).sin() * (7.0 * elevation + phase).cos()
                + 0.085 * (11.0 * azimuth - 3.0 * elevation).sin();
            let light = 0.71 + 0.22 * n.y + 0.25 * (azimuth * 3.9 + row as f32 + phase).cos().abs();
            (
                center + radius * n * lobed,
                (n / radius).normalize(),
                tint * light,
            )
        });
    }
}

/// Build tree variant `variant` (`0..3`) at `detail` (`0..3`, where 2 is nearest).
///
/// Detail 0 emits only three crown lobes and no trunk so distant instances stay
/// cheap; details 1 and 2 add the flared stem, fork, four side branches and five
/// crowns. Detail 2 raises ring counts and adds a small tuft per branch. The lean
/// and colour differ per variant, which is the only visual variation between the
/// three shared tree meshes.
pub(super) fn tree(variant: usize, detail: usize) -> Shape {
    let near = detail == 2;
    let mut shape = Shape::default();
    let lean = [-0.45, 0.25, 0.65][variant];
    let fork = Vec3::new(lean * 0.45, 3.75, 0.16);
    let tip = Vec3::new(lean, 8.0, 0.25);
    let color = [
        Vec3::new(0.078, 0.152, 0.039),
        Vec3::new(0.053, 0.125, 0.038),
        Vec3::new(0.089, 0.150, 0.042),
    ][variant];
    if detail == 0 {
        shape.foliage(
            tip - Vec3::Y * 0.7,
            Vec3::new(2.7, 2.65, 2.7),
            color,
            false,
            lean,
        );
        for i in 0..2 {
            let phase = lean + 2.6 * i as f32;
            let side = Vec3::new(phase.cos() * 1.7, 6.1, phase.sin() * 1.6);
            shape.foliage(side, Vec3::new(2.4, 1.9, 2.45), color * 0.95, false, phase);
        }
        return shape;
    }
    let sides = if near { 9 } else { 5 };
    shape.branch(
        Vec3::new(0.0, -0.75, 0.0),
        fork,
        &[0.54, 0.30, 0.25, 0.20],
        sides,
    );
    shape.branch(fork, tip, &[0.22, 0.16, 0.09, 0.02], sides);
    shape.foliage(tip, Vec3::new(2.45, 2.05, 2.35), color, near, lean);
    for i in 0..4 {
        let angle = 1.57 * i as f32 + lean;
        let reach = 2.02 + 0.36 * (2.7 * angle).sin();
        let end = Vec3::new(
            angle.cos() * reach,
            6.08 + 0.78 * (angle * 2.1).cos(),
            angle.sin() * reach,
        );
        shape.branch(
            fork + Vec3::Y * (0.26 * i as f32),
            end,
            &[0.17, 0.10, 0.025],
            sides,
        );
        shape.foliage(
            end + Vec3::Y * 0.55,
            Vec3::new(2.02, 1.62, 1.95),
            color,
            near,
            angle,
        );
        if near {
            let tuft = end + Vec3::new(angle.cos() * 0.95, 1.0, angle.sin() * 0.95);
            shape.foliage(
                tuft,
                Vec3::new(0.91, 0.71, 0.84),
                color * 1.10,
                false,
                angle + 1.0,
            );
        }
    }
    shape
}

/// Build the single grass clump: eleven narrow blades in a deterministic golden-
/// angle fan, with a brighter lit tip per blade. Opaque triangles, not alpha cards,
/// so it needs no sorting and casts no shadow (the renderer adds
/// `NotShadowCaster`).
pub(super) fn grass() -> Shape {
    let mut shape = Shape::default();
    for i in 0..11 {
        let angle = i as f32 * 2.39996;
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let across = out.cross(Vec3::Y);
        let base = out * (0.025 * (i % 5) as f32);
        let h = 0.27 + 0.08 * (i % 4) as f32;
        let color = Vec3::new(0.120, 0.186, 0.041) * (0.67 + 0.10 * (i % 5) as f32);
        let first = shape.position.len() as u32;
        for (point, light) in [
            (base - across * 0.024, 0.60),
            (base + across * 0.024, 0.60),
            (
                base + out * 0.085 + Vec3::Y * (h * 0.68) - across * 0.018,
                1.0,
            ),
            (
                base + out * 0.085 + Vec3::Y * (h * 0.68) + across * 0.018,
                1.0,
            ),
            (base + out * 0.21 + Vec3::Y * h, 1.22),
        ] {
            shape.vertex(point, (out + Vec3::Y * 0.35).normalize(), color * light);
        }
        shape.indices.extend([
            first,
            first + 1,
            first + 2,
            first + 2,
            first + 1,
            first + 3,
            first + 2,
            first + 3,
            first + 4,
        ]);
    }
    shape
}
