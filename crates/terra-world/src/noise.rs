//! Seeded gradient noise for the simulation. The GPU has its own copy in `noise.wgsl`;
//! the two never need to agree, because results only ever reach it as textures.

use glam::{DVec3, Vec3, ivec3};

fn hash(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^ (h >> 15)
}

fn gradient(h: u32, d: Vec3) -> f32 {
    // Twelve cube-edge directions, as in improved Perlin noise.
    let (u, v) = match h & 15 {
        0..=3 | 12 | 13 => (d.x, d.y),
        4..=7 => (d.x, d.z),
        _ => (d.y, d.z),
    };
    (if h & 16 == 0 { u } else { -u }) + (if h & 32 == 0 { v } else { -v })
}

/// Gradient noise in roughly `[-1, 1]` with unit lattice spacing.
pub fn noise(p: DVec3, seed: u32) -> f32 {
    let cell = p.floor();
    let f = (p - cell).as_vec3();
    let c = ivec3(cell.x as i32, cell.y as i32, cell.z as i32);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let at = |x: i32, y: i32, z: i32| {
        gradient(
            hash(c.x + x, c.y + y, c.z + z, seed),
            f - Vec3::new(x as f32, y as f32, z as f32),
        )
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let plane = |z| {
        lerp(
            lerp(at(0, 0, z), at(1, 0, z), w.x),
            lerp(at(0, 1, z), at(1, 1, z), w.x),
            w.y,
        )
    };
    lerp(plane(0), plane(1), w.z)
}

pub fn fbm(p: DVec3, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amplitude, mut q) = (0.0, 0.5, p);
    for octave in 0..octaves {
        sum += amplitude * noise(q, seed.wrapping_add(octave * 131));
        amplitude *= 0.5;
        q *= 2.03;
    }
    sum
}

/// Ridged multifractal in `[0, 1]`, sharp at crests.
pub fn ridged(p: DVec3, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amplitude, mut weight, mut q) = (0.0, 0.5, 1.0, p);
    for octave in 0..octaves {
        let n = 1.0 - noise(q, seed.wrapping_add(octave * 197)).abs() * 1.6;
        let n = n.clamp(0.0, 1.0).powi(2) * weight;
        sum += n * amplitude;
        weight = (n * 1.8).clamp(0.0, 1.0);
        amplitude *= 0.5;
        q *= 2.07;
    }
    sum
}

pub fn warp(p: DVec3, octaves: u32, seed: u32) -> DVec3 {
    DVec3::new(
        fbm(p, octaves, seed) as f64,
        fbm(p + 31.7, octaves, seed ^ 0x55aa) as f64,
        fbm(p - 17.3, octaves, seed ^ 0xa5a5) as f64,
    )
}
