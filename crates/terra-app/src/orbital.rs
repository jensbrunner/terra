//! Six-face cube atlas bake: layer order, sRGB/linear encoding, mip chain, seams.
//!
//! The atlas is the globe-wide half of terrain appearance. It is sampled by
//! `ground_surface.wesl` by *direction*, so it must agree with the cube-sphere
//! addressing used for tiles, not with the icosphere cells the colours came from.
//!
//! # Layout
//!
//! One `texture_2d_array` of `12 * size * size` texels, mip-major
//! (`TextureDataOrder::MipMajor`). Within every mip level the six land faces come
//! first (array layers 0–5), then the six water faces (layers 6–11), both in
//! [`Face::ALL`] order. The shader adds `6` to the face layer for water meshes.
//!
//! Per texel: `.rgb` is linear RGB reflectance encoded to sRGB bytes, `.a` is a
//! *linear* coverage value. The texture format is `Rgba8UnormSrgb`, so the sampler
//! decodes RGB back to linear and leaves alpha alone. Do not switch the format to
//! `Rgba8Unorm` while keeping [`encode_srgb`], or colours are double-darkened; the
//! reasoning is pinned by `atlas_stores_srgb_reflectance_and_linear_coverage`.
//!
//! | Layers | `.rgb` | `.a` |
//! | --- | --- | --- |
//! | 0–5 land | palette reflectance | squared perceptual roughness |
//! | 6–11 water | liquid colour | sea-ice fraction (0–1) |
//!
//! # Sizes
//!
//! [`COARSE`] is the first atlas after a new bed and the only atlas at `Max`; it is
//! 256 KiB with mips and a nominal 202 km sample spacing (`2R / (size - 1)`).
//! [`REFINED`] replaces it once the same bed is already resident; it is 16 MiB with
//! mips and a nominal 24.9 km spacing. `terrain_render` decides which to ask for and
//! only ever refines within one bed.
//!
//! # Mip chain and seams
//!
//! Every level shares the first/last texel centres of each face edge with its
//! neighbour, including three-face corners ([`share_boundaries`]). Levels are then
//! box-filtered with the cube-plane Jacobian so each texel represents equal solid
//! angle ([`downsample`]). Both steps matter: a naive per-face filter leaves a
//! visible seam at every cube edge, and the shader's per-mip edge-texel correction
//! only works because those centres hold shared values.
//!
//! # Cancellation
//!
//! [`bake`] is called from the `"Terra landscape"` worker and polls `cancelled`
//! between faces, rows and mips. A cancelled bake returns `None` and is dropped;
//! the previous atlas stays bound until a complete batch commits.
//!
//! See `docs/05-rendering-app.md` §5 and `docs/02-architecture.md` §revision-scoped
//! lifetimes (`AppearanceKey` owns the atlas).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
        TextureViewDimension,
    },
};
use glam::{DVec3, IVec3};
use terra_core::PLANET_RADIUS_M;
use terra_landscape::{Face, Landscape, OrbitalAppearance, TileKey};

/// Texels per face for the first atlas after a bed change, and the only size at `Max`.
pub const COARSE: usize = 64;
/// Texels per face for the refined atlas baked when the bed is already resident.
pub const REFINED: usize = 512;
pub const LARGE: usize = 1024;
/// Texels per side of the regional clipmap.
pub const REGION: usize = 128;
/// Regional clipmap window bounds in metres, driven by camera altitude.
const REGION_MIN_WINDOW_M: f64 = 100_000.0;
const REGION_MAX_WINDOW_M: f64 = 4_000_000.0;
/// Land array layers, one per cube face, at every mip level.
pub const LAND_LAYERS: usize = 6;
/// Water array layers stacked after the land layers. `ground_surface.wesl`
/// adds this offset for water meshes.
pub const WATER_LAYERS: usize = 6;
/// Total array layers: land first, then water.
pub const ATLAS_LAYERS: usize = LAND_LAYERS + WATER_LAYERS;

/// Debug views selectable with `--orbital-weights`, `--orbital-directions` and
/// `--orbital-swatches`.
///
/// `Natural` and `Weights` sample [`OrbitalAppearance`]; `Directions` and `Swatches`
/// bypass it and bake synthetic orientation/palette patterns so seam and mip
/// problems can be seen directly. Only `Natural` makes the cut paint natural vertex
/// colours; the others are diagnostics.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AtlasView {
    /// Shipped appearance: palette reflectance and squared roughness.
    Natural,
    /// Appearance weights (cover classes) instead of composited colour.
    Weights,
    /// Face space encoded in RGB, so cube seams and mip continuity are visible.
    Directions,
    /// Flat palette swatches by latitude band.
    Swatches,
}

/// A finished bake plus the CPU cost it took.
pub struct BakedAtlas {
    /// Texels per face (one of [`COARSE`] or [`REFINED`], or a test size).
    pub size: usize,
    /// Payload bytes uploaded to the GPU, including all mip levels.
    pub bytes: usize,
    /// Wall-clock CPU time of the bake. Not a GPU or frame-time measurement.
    pub duration: Duration,
    /// The texture data, still unuploaded.
    pub image: Image,
    /// Optional regional clipmap baked with this atlas.
    pub region: Option<RegionAtlas>,
}

/// One regional clipmap request.
#[derive(Clone, Copy, Debug)]
pub struct RegionSpec {
    /// View centre direction on the unit sphere.
    pub center: DVec3,
    /// Square window edge in metres.
    pub window_m: f64,
    /// Texels per side.
    pub size: usize,
}

impl RegionSpec {
    /// Window around the camera's nadir, sized from altitude.
    ///
    /// Low air views get a 100 km window; the wide survey caps at 4,000 km so
    /// the visible continent is covered. 128 texels put the surface spacing near
    /// 0.8 km at 10 km and about 31 km at the cap.
    pub fn for_view(eye_m: DVec3, altitude_m: f64) -> Self {
        Self {
            center: eye_m.normalize(),
            window_m: (altitude_m * 8.0).clamp(REGION_MIN_WINDOW_M, REGION_MAX_WINDOW_M),
            size: REGION,
        }
    }
}

/// A baked regional clipmap and its face-window metadata.
pub struct RegionAtlas {
    pub image: Image,
    pub size: usize,
    pub bytes: usize,
    pub duration: Duration,
    pub face: Face,
    /// Face-local `u0, v0, u1, v1` covered by the texture.
    pub uv: [f64; 4],
    /// Approximate angular size of one texel, used for mip selection.
    pub texel_angle: f64,
}

/// Shader-facing regional clipmap metadata.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionMeta {
    pub face: Face,
    /// Face-local `u0, v0, u1, v1` covered by the texture.
    pub uv: [f32; 4],
    /// Approximate angular size of one texel.
    pub texel_angle: f32,
}

impl RegionAtlas {
    pub fn meta(&self) -> RegionMeta {
        RegionMeta {
            face: self.face,
            uv: self.uv.map(|value| value as f32),
            texel_angle: self.texel_angle as f32,
        }
    }
}

/// Bake one atlas for the current [`Landscape`].
///
/// `size` is texels per face, `view` selects natural appearance or a debug pattern,
/// and `cancelled` is polled throughout. Returns `None` if cancelled; the caller
/// keeps the previous atlas rather than publishing a partial one.
pub fn bake(
    landscape: &Landscape,
    size: usize,
    view: AtlasView,
    cancelled: impl Fn() -> bool,
) -> Option<BakedAtlas> {
    match view {
        // Synthetic views: face space in RGB, or latitudinal swatches. They skip
        // `OrbitalAppearance` so a seam or mip artefact is not hidden by colour noise.
        AtlasView::Directions => {
            return bake_samples(size, cancelled, |p, _| {
                [(0.5 + 0.5 * p.as_vec3()).extend(0.0); 2]
            });
        }
        AtlasView::Swatches => {
            return bake_samples(size, cancelled, |p, _| {
                let gray = Vec3::splat((0.50 + 0.60 * p.z) as f32).clamp(Vec3::ZERO, Vec3::ONE);
                let color = if p.y < -0.12 {
                    Vec3::new(0.044, 0.116, 0.048)
                } else if p.y > 0.12 {
                    Vec3::new(0.36, 0.237, 0.137)
                } else {
                    gray
                };
                [color.extend(0.0); 2]
            });
        }
        AtlasView::Weights | AtlasView::Natural => {}
    }
    let started = Instant::now();
    let appearance = OrbitalAppearance::new(landscape, face_spacing_m(size));
    let mut atlas = bake_samples(size, cancelled, |direction, spacing| {
        appearance.sample(direction, spacing, matches!(view, AtlasView::Weights))
    })?;
    atlas.duration = started.elapsed();
    Some(atlas)
}

/// Bake one face-aligned regional clipmap window.
///
/// The window is a square in the face's U/V plane, clamped so it never leaves the
/// chosen face. Directions outside the window use the global atlas; a window that
/// meets a cube edge therefore falls back across that edge rather than wrapping
/// into a different face's colour.
pub fn bake_region(
    landscape: &Landscape,
    spec: RegionSpec,
    view: AtlasView,
    cancelled: impl Fn() -> bool,
) -> Option<RegionAtlas> {
    let started = Instant::now();
    let size = spec.size.max(2);
    let (face, center_u, center_v) = Face::coordinates(spec.center.normalize());
    // Inset from the cube edge: directions on the far side of an edge resolve to
    // the adjacent face and would fall back to the global atlas as a hard strip.
    const EDGE_MARGIN: f64 = 0.03;
    let span = (spec.window_m / (std::f64::consts::FRAC_PI_2 * PLANET_RADIUS_M))
        .min(1.0 - 2.0 * EDGE_MARGIN);
    let u0 = (center_u - 0.5 * span).clamp(EDGE_MARGIN, 1.0 - EDGE_MARGIN - span);
    let v0 = (center_v - 0.5 * span).clamp(EDGE_MARGIN, 1.0 - EDGE_MARGIN - span);
    let u1 = u0 + span;
    let v1 = v0 + span;
    let spacing = spec.window_m / (size - 1) as f64;
    let appearance = OrbitalAppearance::new(landscape, spacing);
    let weights = matches!(view, AtlasView::Weights);
    let mut layers: Vec<Vec4> = Vec::with_capacity(size * size);
    for y in 0..size {
        if cancelled() {
            return None;
        }
        for x in 0..size {
            let u = u0 + (u1 - u0) * x as f64 / (size - 1) as f64;
            let v = v0 + (v1 - v0) * y as f64 / (size - 1) as f64;
            // One 2D land texture: water meshes keep the global atlas. This
            // avoids a second array texture and its layer upload path.
            let [land, _] = appearance.sample(face.direction(u, v), spacing, weights);
            layers.push(land);
        }
    }
    let mut bytes = Vec::with_capacity(size * size * 4 * 4 / 3);
    let mut edge = size;
    while edge > 0 {
        if cancelled() {
            return None;
        }
        for value in &layers {
            bytes.extend(value.truncate().to_array().map(encode_srgb));
            bytes.push(unit_byte(value.w));
        }
        if edge == 1 {
            break;
        }
        layers = downsample_region(&layers, edge);
        edge /= 2;
    }
    let byte_count = bytes.len();
    let mut image = Image::new_uninit(
        Extent3d {
            width: size as u32,
            height: size as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.label = Some("Terra regional clipmap land");
    image.texture_descriptor.mip_level_count = size.ilog2() + 1;
    image.data_order = TextureDataOrder::MipMajor;
    image.sampler = ImageSampler::linear();
    image.data = Some(bytes);
    let span_angle = span * std::f64::consts::FRAC_PI_2;
    Some(RegionAtlas {
        image,
        size,
        bytes: byte_count,
        duration: started.elapsed(),
        face,
        uv: [u0, v0, u1, v1],
        texel_angle: span_angle / (size - 1) as f64,
    })
}

/// Plain 2x2 box filter for one regional level.
fn downsample_region(level: &[Vec4], edge: usize) -> Vec<Vec4> {
    let next = edge / 2;
    let mut reduced = Vec::with_capacity(next * next);
    for y in 0..next {
        for x in 0..next {
            let i = 2 * (y * edge + x);
            let sum = level[i] + level[i + 1] + level[i + edge] + level[i + edge + 1];
            reduced.push(sum * 0.25);
        }
    }
    reduced
}

/// Sample every face, share edges, then build the mip chain in place.
///
/// `sample` returns `[land, water]` for a direction and the nominal sample spacing;
/// both are pushed into two parallel per-level buffers so the finished byte stream
/// is mip-major with land before water in each level. `cancelled` is polled per row
/// and per mip level.
fn bake_samples(
    size: usize,
    cancelled: impl Fn() -> bool,
    mut sample: impl FnMut(DVec3, f64) -> [Vec4; 2],
) -> Option<BakedAtlas> {
    let started = Instant::now();
    // 4 bytes per texel, 12 layers, plus one third for the mip chain.
    let mut bytes = Vec::with_capacity(size * size * ATLAS_LAYERS * 4 * 4 / 3);
    let mut layers: [_; 2] = std::array::from_fn(|_| Vec::with_capacity(size * size * LAND_LAYERS));
    let spacing = face_spacing_m(size);
    for face in Face::ALL {
        let root = TileKey::root(face);
        for y in 0..size {
            if cancelled() {
                return None;
            }
            for x in 0..size {
                // Root-tile sampling covers exactly the face span, edge texel
                // centres included, which is what `share_boundaries` relies on.
                let direction = root.sample((size - 1) as u32, x as u32, y as u32);
                let [land, water] = sample(direction, spacing);
                layers[0].push(land);
                layers[1].push(water);
            }
        }
    }
    let mut edge = size;
    while edge > 0 {
        if cancelled() {
            return None;
        }
        // Land faces first, then water, at every level: layers 0–5 and 6–11.
        for level in &mut layers {
            share_boundaries(level, edge);
            for value in level {
                bytes.extend(value.truncate().to_array().map(encode_srgb));
                bytes.push(unit_byte(value.w));
            }
        }
        if edge == 1 {
            break;
        }
        layers = layers.map(|level| downsample(&level, edge));
        edge /= 2;
    }
    let byte_count = bytes.len();
    let mut image = Image::new_uninit(
        Extent3d {
            width: size as u32,
            height: size as u32,
            depth_or_array_layers: ATLAS_LAYERS as u32,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.label = Some("Terra orbital land and water");
    image.texture_descriptor.mip_level_count = size.ilog2() + 1;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    image.data_order = TextureDataOrder::MipMajor;
    image.sampler = ImageSampler::linear();
    image.data = Some(bytes);
    Some(BakedAtlas {
        size,
        bytes: byte_count,
        duration: started.elapsed(),
        image,
        region: None,
    })
}

/// Nominal metres per sample step handed to the appearance filter.
///
/// `2R / (size - 1)` is constant across all six faces, so two faces meeting at an
/// edge filter with the same footprint and their shared texels agree. It is a
/// comparison scale for `OrbitalAppearance`, not a per-pixel footprint.
fn face_spacing_m(size: usize) -> f64 {
    PLANET_RADIUS_M * 2.0 / (size - 1) as f64
}

/// Quantize a linear 0–1 value to a byte with round-to-nearest.
fn unit_byte(value: f32) -> u8 {
    (255.0 * value.clamp(0.0, 1.0)).round() as u8
}

/// Encode linear reflectance to the sRGB byte the `Rgba8UnormSrgb` format expects.
///
/// The sampler decodes this back to linear, so the shader sees the original linear
/// value. Alpha must *not* go through this: it is linear coverage.
fn encode_srgb(linear: f32) -> u8 {
    unit_byte(if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    })
}

/// Average coincident edge texels of all six faces, at one mip level.
///
/// Each face shares the centres of its first/last texels with its neighbours.
/// Integer cube coordinates identify the groups, including the three-face corners.
/// The 1×1 level has all six face centres coincident, so it becomes one shared mean.
fn share_boundaries(level: &mut [Vec4], edge: usize) {
    if edge == 1 {
        let mean = level.iter().sum::<Vec4>() / 6.0;
        level.fill(mean);
        return;
    }
    let mut groups: HashMap<IVec3, ([usize; 3], usize)> = HashMap::new();
    for (layer, face) in Face::ALL.into_iter().enumerate() {
        let root = TileKey::root(face);
        let mut join = |x: usize, y: usize| {
            let p = root.sample((edge - 1) as u32, x as u32, y as u32);
            let key = (p * ((edge - 1) as f64 / p.abs().max_element()))
                .round()
                .as_ivec3();
            let (indices, count) = groups.entry(key).or_default();
            indices[*count] = layer * edge * edge + y * edge + x;
            *count += 1;
        };
        for x in 0..edge {
            join(x, 0);
            join(x, edge - 1);
        }
        for y in 1..edge - 1 {
            join(0, y);
            join(edge - 1, y);
        }
    }
    for (indices, count) in groups.into_values() {
        let group = &indices[..count];
        let mean = group.iter().map(|&i| level[i]).sum::<Vec4>() / count as f32;
        for &i in group {
            level[i] = mean;
        }
    }
}

/// Box-filter one mip level to half resolution with equal solid angle per texel.
///
/// The cube-plane Jacobian `1/(1+u²+v²)^(3/2)` weights each tap; half weight on the
/// border keeps edge texels from counting twice when the next level shares them.
/// Faces are filtered independently in their own plane, so the per-face arrays stay
/// contiguous and the shared edge texels were already made equal beforehand.
fn downsample(level: &[Vec4], edge: usize) -> Vec<Vec4> {
    let next = edge / 2;
    // Jacobian of the cube-plane to solid-angle map, shared across all six faces.
    let axis: Vec<_> = (0..edge)
        .map(|i| 2.0 * i as f32 / (edge - 1) as f32 - 1.0)
        .collect();
    let mut areas = Vec::with_capacity(edge * edge);
    for (y, &v) in axis.iter().enumerate() {
        for (x, &u) in axis.iter().enumerate() {
            let e = 1.0 + u * u + v * v;
            let half = |k| if k == 0 || k == edge - 1 { 0.5 } else { 1.0 };
            areas.push(half(x) * half(y) / (e * e.sqrt()));
        }
    }
    let mut reduced = Vec::with_capacity(6 * next * next);
    for face in level.chunks_exact(edge * edge) {
        for y in 0..next {
            for x in 0..next {
                let i = 2 * (y * edge + x);
                let indices = [i, i + 1, i + edge, i + edge + 1];
                let area = indices.iter().map(|&j| areas[j]).sum::<f32>();
                let sum = indices.iter().map(|&j| face[j] * areas[j]).sum::<Vec4>();
                reduced.push(sum / area);
            }
        }
    }
    reduced
}

#[cfg(test)]
mod tests {
    use super::*;
    use terra_landscape::Edge;

    #[test]
    fn direction_atlas_is_continuous_across_every_edge_and_corner_at_every_mip() {
        let atlas = bake_samples(
            32,
            || false,
            |p, _| [(0.5 + 0.5 * p.as_vec3()).extend(0.5); 2],
        )
        .unwrap();
        let data = atlas.image.data.unwrap();
        let mut offset = 0;
        for mip in 0..=5 {
            let n = 32 >> mip;
            let pixel = |face: Face, u: f64, v: f64| {
                let index = |s: f64| (s * (n - 1) as f64).round() as usize;
                let i = offset + 4 * (face as usize * n * n + index(v) * n + index(u));
                &data[i..i + 4]
            };
            for face in Face::ALL {
                let tile = TileKey::root(face);
                for edge in Edge::ALL {
                    let neighbor = tile.neighbor(edge).face();
                    for k in 0..n {
                        let last = (n - 1).max(1) as u32;
                        let k = k as u32;
                        let (x, y) = match edge {
                            Edge::Left => (0, k),
                            Edge::Right => (last, k),
                            Edge::Bottom => (k, 0),
                            Edge::Top => (k, last),
                        };
                        let p = tile.sample(last, x, y);
                        // Bias the tie toward the incident face to recover its UVs.
                        let (_, u, v) =
                            Face::coordinates(p + TileKey::root(neighbor).center() * 1e-10);
                        let a = pixel(face, x as f64 / f64::from(last), y as f64 / f64::from(last));
                        assert_eq!(
                            a,
                            pixel(neighbor, u, v),
                            "{face:?} {edge:?} level {mip} point {k}"
                        );
                        assert_eq!(a[3], 128);
                        if mip == 0 {
                            let expected = (0.5 + 0.5 * p.as_vec3()).to_array().map(encode_srgb);
                            assert_eq!(a[..3], expected);
                        }
                    }
                }
            }
            let group_bytes = n * n * 6 * 4;
            assert_eq!(
                &data[offset..offset + group_bytes],
                &data[offset + group_bytes..offset + 2 * group_bytes]
            );
            offset += 2 * group_bytes;
        }
        assert_eq!(offset, data.len());
    }

    #[test]
    fn atlas_layer_order_matches_the_shader_water_offset() {
        assert_eq!(LAND_LAYERS, Face::ALL.len());
        assert_eq!(WATER_LAYERS, Face::ALL.len());
        assert_eq!(ATLAS_LAYERS, 12);
        // Changing the land count or the water offset without the shader would
        // sample land as water (or vice versa) at the cube seam.
        let shader = include_str!("ground_surface.wesl");
        assert!(
            shader.contains(&format!("select(0, {WATER_LAYERS}, water)")),
            "ground_surface.wesl must offset water layers by {WATER_LAYERS}"
        );
    }

    #[test]
    fn atlas_stores_srgb_reflectance_and_linear_coverage() {
        assert_eq!(
            [0.0, 0.003_130_8, 0.18, 0.5, 1.0].map(encode_srgb),
            [0, 10, 118, 188, 255]
        );
        assert_eq!(unit_byte(0.18), 46);
    }
}
