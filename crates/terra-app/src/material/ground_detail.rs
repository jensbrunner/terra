//! Periodic surface materials generated once for the desktop renderer.
//! Layers alternate between colour/cavity and gradient/roughness for each
//! substrate. Stamps are drawn in physical metres and wrap at every tile edge.

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
        TextureViewDimension,
    },
};

const EDGE: i32 = 512;
const TILE_M: f32 = 4.0;
const PIXELS_PER_M: f32 = EDGE as f32 / TILE_M;
const LAYERS: u32 = 8;

#[derive(Clone, Copy)]
struct Surface {
    color: Vec3,
    height: f32,
    roughness: f32,
}

#[derive(Clone, Copy)]
enum Shape {
    Stone,
    Leaf,
    Blade,
    Grain,
}

struct Scatter {
    shape: Shape,
    count: u32,
    // Metres, roughness is perceptual.
    radius: (f32, f32),
    height: f32,
    width: f32,
    tint: Vec3,
    roughness: f32,
}

fn random(key: u32) -> f32 {
    let n = (key ^ (key >> 16)).wrapping_mul(0x7feb352d);
    let n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    ((n ^ (n >> 16)) >> 8) as f32 / 16_777_216.0
}

fn octave(p: Vec2, cells: i32, seed: u32) -> f32 {
    let q = p * cells as f32;
    let cell = q.floor().as_ivec2();
    let t = q - cell.as_vec2();
    let t = t * t * (Vec2::splat(3.0) - 2.0 * t);
    let corner = |x, y| {
        let a = ((cell.x + x) & (cells - 1)) as u32;
        let b = ((cell.y + y) & (cells - 1)) as u32;
        random(seed ^ a.wrapping_mul(0x85ebca77) ^ b.wrapping_mul(0xd8163841))
    };
    let lower = corner(0, 0) + t.x * (corner(1, 0) - corner(0, 0));
    let upper = corner(0, 1) + t.x * (corner(1, 1) - corner(0, 1));
    lower + t.y * (upper - lower)
}

fn index(x: i32, y: i32, edge: i32) -> usize {
    ((y.rem_euclid(edge) * edge) + x.rem_euclid(edge)) as usize
}

fn paint(surface: &mut [Surface], scatter: Scatter, seed: u32) {
    for i in 0..scatter.count {
        let key = seed.wrapping_add(i.wrapping_mul(0x9e3779b9));
        let draw = |channel: u32| random(key ^ channel.wrapping_mul(0x68e31da4));
        let center = Vec2::new(draw(1), draw(2)) * EDGE as f32;
        let radius = scatter.radius.0 + draw(3).powi(2) * (scatter.radius.1 - scatter.radius.0);
        let length = radius * PIXELS_PER_M;
        let width = length * scatter.width * (0.72 + draw(4) * 0.56);
        let (sin, cos) = (draw(5) * std::f32::consts::TAU).sin_cos();
        let radius_px = (length.max(width) * 1.18 + 1.0).ceil() as i32;
        let xy = center.as_ivec2();
        let center_height = surface[index(xy.x, xy.y, EDGE)].height;
        let lift = scatter.height * (0.42 + draw(6) * 0.84) * (0.45 + radius / scatter.radius.1);
        let tint = scatter.tint * (0.53 + 0.88 * draw(7));
        let bend = draw(8) * 0.54 - 0.27;
        for y in xy.y - radius_px..=xy.y + radius_px {
            for x in xy.x - radius_px..=xy.x + radius_px {
                let d = IVec2::new(x, y).as_vec2() - center + 0.5;
                let u = (cos * d.x + sin * d.y) / length;
                let v = (-sin * d.x + cos * d.y) / width;
                let (outline, profile, tone) = match scatter.shape {
                    Shape::Stone => {
                        let bevel = (u.abs() + v.abs() * 0.72).max(v.abs() + u.abs() * 0.43);
                        let edge = bevel * (1.0 + 0.13 * (4.0 * u + v * 6.0 + bend).sin());
                        (
                            edge,
                            (1.0 - edge).clamp(0.0, 0.45) * 1.7 + 0.16 * u,
                            1.0 + u * 0.18,
                        )
                    }
                    Shape::Leaf => {
                        let curved = (v - bend * u * u).abs();
                        let edge = u * u + curved * (0.92 + 0.12 * (u * 14.0).sin());
                        let vein = (1.0 - 10.0 * curved).max(0.0);
                        (
                            edge,
                            0.37 * (1.0 - edge) + 0.27 * vein + 0.22 * u,
                            0.87 + 0.48 * vein,
                        )
                    }
                    Shape::Blade => {
                        let curved = (v + 2.6 * bend * (u + 0.8).powi(2)).abs();
                        let edge = u.abs().powi(4) + curved * (1.0 + 0.56 * u);
                        (edge, 0.18 + 0.21 * u + 0.34 * (1.0 - edge), 0.84 + 0.25 * u)
                    }
                    Shape::Grain => {
                        let edge = u * u + v * v;
                        (edge, 0.62 * (1.0 - edge), 1.0)
                    }
                };
                let mask = ((1.0 - outline) * (length.min(width) * 0.75).max(2.0)).clamp(0.0, 1.0);
                if mask == 0.0 {
                    continue;
                }
                let target = &mut surface[index(x, y, EDGE)];
                let top = center_height + lift * (0.20 + profile);
                if top + lift * 0.25 < target.height {
                    continue;
                }
                target.height += mask * (top - target.height).max(0.0);
                target.color = target.color.lerp(tint * tone, mask);
                target.roughness += mask * (scatter.roughness - target.roughness);
            }
        }
    }
}

fn substrate(layer: u32) -> Vec<Surface> {
    let seed = 98_173 + layer * 1789;
    // Neutralised tint keeps the geographic reflectance visible underneath.
    let base = [
        Vec3::new(0.47, 0.44, 0.40),
        Vec3::new(0.40, 0.43, 0.29),
        Vec3::new(0.48, 0.39, 0.30),
        Vec3::new(0.63, 0.68, 0.73),
    ][layer as usize];
    let mut surface = Vec::with_capacity((EDGE * EDGE) as usize);
    for y in 0..EDGE {
        for x in 0..EDGE {
            let p = Vec2::new(x as f32, y as f32) / EDGE as f32;
            let broad = octave(p, 8, seed);
            let clumps = octave(p, 32, seed + 17);
            let grains = octave(p, 128, seed + 61);
            surface.push(Surface {
                color: base * (0.67 + 0.46 * broad + 0.23 * clumps + 0.11 * grains),
                height: 0.027 * broad + 0.017 * clumps + 0.005 * grains,
                roughness: 0.67 + 0.24 * broad,
            });
        }
    }
    let mut scatter = |shape, count, radius, height, width, tint, roughness, salt| {
        paint(
            &mut surface,
            Scatter {
                shape,
                count,
                radius,
                height,
                width,
                tint,
                roughness,
            },
            seed + salt,
        );
    };
    use Shape::*;
    match layer {
        0 => {
            scatter(
                Stone,
                115,
                (0.040, 0.47),
                0.067,
                0.65,
                Vec3::new(0.59, 0.55, 0.49),
                0.73,
                31,
            );
            scatter(
                Stone,
                430,
                (0.012, 0.067),
                0.025,
                0.72,
                Vec3::new(0.49, 0.45, 0.40),
                0.81,
                57,
            );
        }
        1 => {
            scatter(
                Leaf,
                340,
                (0.023, 0.104),
                0.017,
                0.40,
                Vec3::new(0.60, 0.44, 0.20),
                0.84,
                99,
            );
            scatter(
                Blade,
                1650,
                (0.018, 0.117),
                0.013,
                0.14,
                Vec3::new(0.34, 0.49, 0.21),
                0.80,
                143,
            );
            scatter(
                Leaf,
                380,
                (0.011, 0.045),
                0.012,
                0.50,
                Vec3::new(0.49, 0.52, 0.26),
                0.82,
                311,
            );
        }
        2 => {
            scatter(
                Stone,
                145,
                (0.017, 0.19),
                0.033,
                0.71,
                Vec3::new(0.62, 0.57, 0.45),
                0.79,
                95,
            );
            scatter(
                Grain,
                1850,
                (0.004, 0.031),
                0.011,
                0.77,
                Vec3::new(0.53, 0.44, 0.34),
                0.89,
                117,
            );
        }
        _ => {
            scatter(
                Stone,
                730,
                (0.012, 0.072),
                0.006,
                0.64,
                Vec3::new(0.66, 0.71, 0.75),
                0.83,
                619,
            );
            scatter(
                Grain,
                1100,
                (0.004, 0.026),
                0.004,
                0.74,
                Vec3::new(0.69, 0.73, 0.78),
                0.91,
                791,
            );
        }
    }
    surface
}

pub(super) fn bake() -> Image {
    let mut materials: Vec<_> = (0..LAYERS / 2).map(substrate).collect();
    let mut bytes = Vec::with_capacity((EDGE * EDGE * LAYERS as i32 * 16 / 3) as usize);
    let mut edge = EDGE;
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    loop {
        let pixels_per_m = edge as f32 / TILE_M;
        for surface in &mut materials {
            let at = |x, y| surface[index(x, y, edge)];
            for y in 0..edge {
                for x in 0..edge {
                    let s = at(x, y);
                    let surroundings = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)];
                    let basin =
                        0.25 * surroundings.iter().map(|n| n.height).sum::<f32>() - s.height;
                    let cavity = 1.0 - (basin * pixels_per_m * 0.62).clamp(0.0, 0.52);
                    bytes.extend(s.color.extend(cavity).to_array().map(byte));
                }
            }
            for y in 0..edge {
                for x in 0..edge {
                    let dx = (at(x + 1, y).height - at(x - 1, y).height) * pixels_per_m * 0.5;
                    let dy = (at(x, y + 1).height - at(x, y - 1).height) * pixels_per_m * 0.5;
                    let roughness = at(x, y).roughness;
                    bytes.extend([0.5 + 0.25 * dx, 0.5 + 0.25 * dy, roughness, 1.0].map(byte));
                }
            }
            if edge > 1 {
                let mut lower = Vec::with_capacity(surface.len() / 4);
                for y in (0..edge).step_by(2) {
                    for x in (0..edge).step_by(2) {
                        let samples = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                        lower.push(Surface {
                            color: samples.iter().map(|s| s.color).sum::<Vec3>() * 0.25,
                            height: samples.iter().map(|s| s.height).sum::<f32>() * 0.25,
                            roughness: samples.iter().map(|s| s.roughness).sum::<f32>() * 0.25,
                        });
                    }
                }
                *surface = lower;
            }
        }
        if edge == 1 {
            break;
        }
        edge /= 2;
    }

    let mut image = Image::new_uninit(
        Extent3d {
            width: EDGE as u32,
            height: EDGE as u32,
            depth_or_array_layers: LAYERS,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.label = Some("Terra procedural ground materials");
    image.texture_descriptor.mip_level_count = (EDGE as u32).ilog2() + 1;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        anisotropy_clamp: 8,
        ..ImageSamplerDescriptor::linear()
    });
    image.data_order = TextureDataOrder::MipMajor;
    image.data = Some(bytes);
    image
}
