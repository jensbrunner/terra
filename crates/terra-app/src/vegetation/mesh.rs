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

    pub(super) fn vertex(&mut self, position: Vec3, normal: Vec3, color: Vec3) {
        self.position.push(position.to_array());
        self.normal.push(normal.to_array());
        self.color.push(color.extend(1.0).to_array());
    }

    pub(super) fn instance(
        &mut self,
        source: &Self,
        offset: Vec3,
        rotation: Quat,
        scale: f32,
        tint: Vec3,
    ) {
        let start = self.position.len() as u32;
        for ((position, normal), color) in source
            .position
            .iter()
            .zip(&source.normal)
            .zip(&source.color)
        {
            let p = offset + rotation * Vec3::from_array(*position) * scale;
            let n = rotation * Vec3::from_array(*normal);
            self.vertex(p, n, Vec4::from_array(*color).truncate() * tint);
        }
        self.indices
            .extend(source.indices.iter().map(|&i| start + i));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.indices.is_empty()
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
            let ridges = (angle * 5.0 + 0.4 * t).cos() + 0.35 * (angle * 11.0 - t).sin();
            let bark = Vec3::new(0.115, 0.077, 0.053) * (0.90 + 0.24 * ridges);
            let center =
                start.lerp(end, t) + turn * Vec3::X * (0.085 * (t * std::f32::consts::PI).sin());
            (
                center + radii[row as usize] * (1.0 + 0.10 * ridges) * normal,
                normal,
                bark,
            )
        });
    }

    /// A lobed crown as a deformed sphere: 14×9 rings near, 6×4 far. `phase`
    /// decorrelates neighbouring crowns; the lobing and light are procedural and
    /// deterministic, so the same variant always looks the same.
    fn foliage(&mut self, center: Vec3, radius: Vec3, tint: Vec3, near: bool, phase: f32) {
        let (sides, rows) = if near { (14, 9) } else { (6, 4) };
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
            let pockets = (azimuth * 4.0 + elevation * 5.4 + phase).sin();
            let light = 0.77 + 0.31 * n.y + 0.26 * pockets * pockets;
            let tips = Vec3::new(1.11, 1.04, 0.81);
            let tint = tint.lerp(tint * tips, n.y.max(0.0));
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
/// crowns. Detail 2 raises ring counts and adds smaller clusters along the
/// crown outline. The variants have different stem profiles and crown widths.
pub(super) fn tree(variant: usize, detail: usize) -> Shape {
    let near = detail == 2;
    let mut shape = Shape::default();
    let lean = [-0.45, 0.25, 0.65][variant];
    let height = [7.4, 9.5, 7.9][variant];
    let spread = [1.13, 0.79, 1.02][variant];
    let fork = Vec3::new(lean * 0.45, height * 0.46, 0.16);
    let tip = Vec3::new(lean, height, 0.25);
    let color = [
        Vec3::new(0.112, 0.183, 0.045),
        Vec3::new(0.047, 0.133, 0.079),
        Vec3::new(0.084, 0.166, 0.031),
    ][variant];
    if detail == 0 {
        shape.foliage(
            tip - Vec3::Y * 0.7,
            Vec3::new(2.7 * spread, 2.65, 2.7 * spread),
            color,
            false,
            lean,
        );
        for i in 0..2 {
            let phase = lean + 2.6 * i as f32;
            let side = Vec3::new(
                phase.cos() * 1.7 * spread,
                height * 0.77,
                phase.sin() * 1.6 * spread,
            );
            shape.foliage(side, Vec3::new(2.4, 1.9, 2.45), color * 0.95, false, phase);
        }
        return shape;
    }
    let sides = if near { 16 } else { 6 };
    shape.branch(
        Vec3::new(0.0, -0.75, 0.0),
        fork,
        &[0.54, 0.30, 0.25, 0.20],
        sides,
    );
    shape.branch(fork, tip, &[0.22, 0.16, 0.09, 0.02], sides);
    shape.foliage(
        tip,
        Vec3::new(2.26 * spread, 2.05, 2.2 * spread),
        color,
        near,
        lean,
    );
    for i in 0..4 {
        let angle = 1.57 * i as f32 + lean;
        let reach = spread * (2.02 + 0.52 * (2.7 * angle).sin());
        let end = Vec3::new(
            angle.cos() * reach,
            height * 0.75 + 1.03 * (angle * 2.1).cos(),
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
            Vec3::new(1.72 * spread, 1.57, 1.76 * spread),
            color,
            near,
            angle,
        );
        if near {
            for j in 0..3 {
                let phase = angle + 1.6 * j as f32;
                let offset = Vec3::new(
                    phase.cos() * 1.27,
                    0.55 + 0.56 * j as f32,
                    phase.sin() * 1.27,
                );
                shape.foliage(
                    end + offset,
                    Vec3::new(0.89, 0.78, 0.95),
                    color * (0.82 + 0.15 * j as f32),
                    false,
                    phase,
                );
            }
        }
    }
    shape
}

/// Build the single grass clump: twenty-five narrow blades in a deterministic golden-
/// angle fan, with a brighter lit tip per blade. Opaque triangles, not alpha cards,
/// so it needs no sorting and casts no shadow (the renderer adds
/// `NotShadowCaster`).
pub(super) fn grass() -> Shape {
    let mut shape = Shape::default();
    for i in 0..25 {
        let angle = i as f32 * 2.39996;
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let across = out.cross(Vec3::Y);
        let base = out * (0.090 * (i % 5) as f32);
        let h = 0.27 + 0.08 * (i % 4) as f32;
        let color = Vec3::new(0.155, 0.227, 0.056).lerp(
            Vec3::new(0.24, 0.198, 0.071),
            f32::from(u8::from(i % 5 == 0)) * 0.64,
        );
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

/// Weathered clasts with a buried base and irregular top facets. The three
/// nominal shapes keep the same scale as the stems in the surface stream.
pub(super) fn stone(variant: usize) -> Shape {
    let mut shell = Shape::default();
    let sides = [7, 9, 8][variant];
    let height = [0.31, 0.43, 0.25][variant];
    let spread = [
        Vec2::new(0.52, 0.34),
        Vec2::new(0.36, 0.46),
        Vec2::new(0.49, 0.44),
    ][variant];
    let tint = [
        Vec3::new(0.26, 0.22, 0.17),
        Vec3::new(0.21, 0.22, 0.21),
        Vec3::new(0.30, 0.25, 0.20),
    ][variant];
    shell.rings(sides, 4, |side, row| {
        let angle = std::f32::consts::TAU * (side as f32 + 0.24 * row as f32) / sides as f32;
        let irregular = (angle * 3.0 + variant as f32).cos() + 0.38 * (angle * 5.0).sin();
        let r = [0.70, 1.0, 0.76, 0.13][row as usize] * (1.0 + 0.18 * irregular);
        (
            Vec3::new(
                r * spread.x * angle.cos() + 0.075 * row as f32,
                [-0.22, 0.04, height * 0.70, height][row as usize] + 0.044 * irregular,
                r * spread.y * angle.sin(),
            ),
            Vec3::Y,
            tint * (0.91 + 0.19 * irregular),
        )
    });
    let top = (3 * sides) as usize;
    for side in 1..sides - 1 {
        shell
            .indices
            .extend([top as u32, top as u32 + side + 1, top as u32 + side]);
    }

    let mut facets = Shape::default();
    for &[a, b, c] in shell.indices.as_chunks::<3>().0 {
        let [p, q, r] = [a, b, c].map(|i| Vec3::from_array(shell.position[i as usize]));
        let normal = (q - p).cross(r - p).normalize_or_zero();
        let offset = facets.position.len() as u32;
        for i in [a, b, c] {
            let color = Vec4::from_array(shell.color[i as usize]).truncate();
            let smooth = Vec3::from_array(shell.position[i as usize]) - Vec3::Y * height * 0.42;
            facets.vertex(
                Vec3::from_array(shell.position[i as usize]),
                (normal + 0.37 * smooth.normalize_or_zero()).normalize_or_zero(),
                color,
            );
        }
        facets.indices.extend([offset, offset + 1, offset + 2]);
    }
    facets
}
