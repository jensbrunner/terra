use std::sync::{Arc, Mutex};

use glam::DVec3;
use terra_core::{PLANET_RADIUS_M, simulation::WorldSnapshot, terrain::value_noise};

use crate::{
    Edge, TileKey,
    cut::{Patch, SEGMENTS},
    regional::{self, Region, Regions},
};

pub const GENERATOR_VERSION: u32 = 2;

#[derive(Clone)]
pub struct Landscape {
    pub snapshot: Arc<WorldSnapshot>,
    regions: Arc<Mutex<Regions>>,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Overlay {
    #[default]
    Natural,
    Elevation,
    Plates,
    CrustAge,
    Temperature,
    Rainfall,
    Runoff,
    Ice,
    Wind,
}

impl Overlay {
    pub const OPTIONS: [(Self, &str); 9] = [
        (Self::Natural, "Natural"),
        (Self::Elevation, "Elevation"),
        (Self::Plates, "Plates"),
        (Self::CrustAge, "Crust age"),
        (Self::Temperature, "Temperature"),
        (Self::Rainfall, "Rainfall"),
        (Self::Runoff, "Runoff"),
        (Self::Ice, "Ice"),
        (Self::Wind, "Wind speed"),
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct SurfacePoint {
    pub position_m: DVec3,
    pub normal: DVec3,
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    pub point: SurfacePoint,
    pub distance_m: f64,
    pub is_water: bool,
}

pub struct Tile {
    pub patch: Patch,
    pub origin_m: DVec3,
    pub bed_m: Box<[f32]>,
    pub terrain: Geometry,
    pub water: Geometry,
    pub min_m: f64,
    pub max_m: f64,
    bounds_radius_m: f64,
}

pub struct Geometry {
    pub position: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    pub color: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl Geometry {
    fn with_capacity(vertices: usize, indices: usize) -> Self {
        Self {
            position: Vec::with_capacity(vertices),
            normal: Vec::with_capacity(vertices),
            color: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(indices),
        }
    }
}

impl Landscape {
    pub fn new(snapshot: Arc<WorldSnapshot>) -> Self {
        Self {
            snapshot,
            regions: Arc::new(Mutex::new(Regions::default())),
        }
    }

    /// Complete solid bed relative to the common sea datum. Inputs are committed geography and seed.
    pub fn bed_m(&self, direction: DVec3) -> f64 {
        let p = direction.normalize();
        let original = self.base_bed_m(p);
        let region = self.region(TileKey::at(p, regional::LEVEL));
        self.refine_bed(p, original, Some(&region)).0
    }

    fn region(&self, key: TileKey) -> Arc<Region> {
        self.regions
            .lock()
            .unwrap()
            .get(key, |p| self.base_bed_m(p))
    }

    fn base_bed_m(&self, p: DVec3) -> f64 {
        let base = self
            .snapshot
            .surface
            .interpolate(p, |i| self.snapshot.bed_m[i])
            .unwrap();
        self.bed_with_base(p, base)
    }

    fn refine_bed(&self, p: DVec3, bed: f64, region: Option<&Region>) -> (f64, f64) {
        let Some(region) = region else {
            return (bed, 0.0);
        };
        let sample = region.at(p);
        let eroded = bed + sample.delta_m * smoothstep(bed.abs() / 80.0);
        let Some((strength, width)) = sample.stream else {
            return (eroded, 0.0);
        };
        let channel_depth = (width * 0.065).min(3.0);
        let incision = 2.0 * channel_depth * smoothstep(strength);
        // Inferred stream water occupies only the central portion of the incised channel.
        let wet_depth = if incision > channel_depth * 1.25 && eroded > 5.0 {
            incision - channel_depth * 1.25
        } else {
            0.0
        };
        (eroded - incision, wet_depth)
    }

    fn bed_with_base(&self, p: DVec3, base: f64) -> f64 {
        let seed = self.snapshot.settings.seed as u32;
        let coast = smoothstep(base.abs() / 285.0);
        let ruggedness = smoothstep((base + 50.0) / 570.0);
        let mountain = smoothstep((base - 480.0) / 1550.0).sqrt();
        let warp = DVec3::new(
            value_noise(p * 47.0, seed.wrapping_add(3)),
            value_noise(p * 47.0, seed.wrapping_add(41)),
            value_noise(p * 47.0, seed.wrapping_add(83)),
        ) * 0.008;
        let q = p + warp;
        let broad = value_noise(q * 132.0, seed.wrapping_add(623));
        let fold = 0.64 * value_noise(q * 420.0, seed.wrapping_add(15))
            + 0.36 * value_noise(q * 897.0, seed.wrapping_add(127));
        let ridge = (1.0 - fold.abs()).powi(3) - 0.38;
        let hills = value_noise(q * 1530.0, seed.wrapping_add(81));
        let gullies = value_noise(q * 5800.0, seed.wrapping_add(108));
        let smaller = value_noise(p * 26_000.0, seed.wrapping_add(612));
        let soil = value_noise(p * 165_000.0, seed.wrapping_add(991));
        let ridge_relief = ruggedness
            * (130.0 * broad + 85.0 * ridge + 48.0 * hills + 18.0 * gullies)
            + mountain * (610.0 * broad + 1300.0 * ridge + 310.0 * hills + 110.0 * gullies);
        let seabed = if base < 0.0 {
            84.0 * broad + 15.0 * hills
        } else {
            13.0 * hills
        };
        let channel = if base > 0.0 && base < 2400.0 {
            self.coarse_channel(p)
        } else {
            0.0
        };
        let micro = value_noise(p * 1_425_000.0, seed.wrapping_add(12_291));
        base + coast
            * (seabed + ridge_relief + 2.5 * smaller + 0.45 * soil + 0.38 * micro - channel)
    }

    fn coarse_channel(&self, p: DVec3) -> f64 {
        let mesh = &self.snapshot.surface;
        let (cell, _) = mesh.locate(p).unwrap();
        let candidates = std::iter::once(cell).chain(
            mesh.cells()[cell]
                .edge_neighbors()
                .iter()
                .map(|&id| id as usize),
        );
        let mut incision: f64 = 0.0;
        for i in candidates {
            let Some(j) = self.snapshot.drainage.receiver[i].map(|i| i as usize) else {
                continue;
            };
            let area = self.snapshot.drainage.land_area_m2[i];
            if area < 2e10 || self.snapshot.bed_m[i] < self.snapshot.bed_m[j] {
                continue;
            }
            let a = mesh.cells()[i].center;
            let b = mesh.cells()[j].center;
            let delta = b - a;
            let at = (p - a).dot(delta) / delta.length_squared();
            let closest = (a + delta * at.clamp(0.0, 1.0)).normalize();
            let width_m = (440.0 + 1250.0 * (area / 1e11).sqrt()).clamp(600.0, 5100.0);
            let distance = p.distance(closest) * PLANET_RADIUS_M;
            let valley = (1.0 - distance / width_m).clamp(0.0, 1.0);
            incision = incision.max(smoothstep(valley) * (28.0 + width_m * 0.021));
        }
        incision
    }

    pub fn tile(&self, patch: Patch, layer: Overlay) -> Tile {
        let width = SEGMENTS + 1;
        let total = (width * width) as usize;
        let origin = patch.key.center() * (PLANET_RADIUS_M + self.snapshot.sea_level_m);
        let mut terrain = Geometry::with_capacity(total, (6 * SEGMENTS * SEGMENTS) as usize);
        let mut water = Geometry::with_capacity(total, (6 * SEGMENTS * SEGMENTS) as usize);
        let mut heights = Vec::with_capacity(total);
        let mut water_height = Vec::with_capacity(total);
        let mut absolute = Vec::with_capacity(total);
        let mut water_mask = Vec::with_capacity(total);
        let mut colors = Vec::with_capacity(total);
        let mut minimum = f64::INFINITY;
        let mut maximum = f64::NEG_INFINITY;
        let radius = PLANET_RADIUS_M + self.snapshot.sea_level_m;
        let region = (patch.key.level() >= regional::LEVEL)
            .then(|| self.region(TileKey::at(patch.key.center(), regional::LEVEL)));
        for y in 0..width {
            for x in 0..width {
                let p = patch.key.sample(SEGMENTS, x, y);
                let (cell, _) = self.snapshot.surface.locate(p).unwrap();
                let base = self
                    .snapshot
                    .surface
                    .interpolate(p, |i| self.snapshot.bed_m[i])
                    .unwrap();
                let (bed, stream_depth) =
                    self.refine_bed(p, self.bed_with_base(p, base), region.as_deref());
                let c = self.snapshot.climate[cell];
                let ice = if bed >= 0.0 {
                    self.snapshot
                        .surface
                        .interpolate(p, |i| self.snapshot.climate[i].grounded_ice_m)
                        .unwrap()
                } else {
                    0.0
                };
                let height = bed + ice;
                let lake_level = self.snapshot.bed_m[cell] + c.lake_depth_m;
                let water_m = if c.lake_depth_m > 0.0 && (height - lake_level).abs() < 250.0 {
                    lake_level.max(0.0)
                } else if stream_depth > 0.0 && height > 0.0 {
                    height + stream_depth
                } else {
                    0.0
                };
                minimum = minimum.min(bed);
                maximum = maximum.max(bed);
                heights.push(bed as f32);
                absolute.push(p * (radius + height));
                water_height.push(p * (radius + water_m));
                water_mask.push(water_m - height);
                colors.push(self.color(cell, p, height, ice, layer));
            }
        }
        let mut triangulation = Vec::with_capacity((6 * SEGMENTS * SEGMENTS) as usize);
        for y in 0..SEGMENTS {
            for x in 0..SEGMENTS {
                let i = y * width + x;
                triangulation.extend([i, i + 1, i + width, i + 1, i + width + 1, i + width]);
            }
        }
        for edge in Edge::ALL {
            if patch.coarser_edges & edge.mask() == 0 {
                continue;
            }
            for j in (1..SEGMENTS).step_by(2) {
                let (i, stride) = match edge {
                    Edge::Left => (j * width, width),
                    Edge::Right => (j * width + SEGMENTS, width),
                    Edge::Bottom => (j, 1),
                    Edge::Top => (j + SEGMENTS * width, 1),
                };
                let (i, stride) = (i as usize, stride as usize);
                absolute[i] = (absolute[i - stride] + absolute[i + stride]) * 0.5;
                water_height[i] = (water_height[i - stride] + water_height[i + stride]) * 0.5;
                water_mask[i] = (water_mask[i - stride] + water_mask[i + stride]) * 0.5;
            }
        }

        let mut normals = vec![DVec3::ZERO; total];
        for indices in triangulation.as_chunks::<3>().0 {
            let [a, b, c] = [
                indices[0] as usize,
                indices[1] as usize,
                indices[2] as usize,
            ];
            let normal = (absolute[b] - absolute[a]).cross(absolute[c] - absolute[a]);
            for i in [a, b, c] {
                normals[i] += normal;
            }
            let mut wet = [(DVec3::ZERO, 0.0); 4];
            let mut used = 0;
            for (first, next) in [(a, b), (b, c), (c, a)] {
                let one = water_mask[first];
                let two = water_mask[next];
                if one > 0.0 {
                    wet[used] = (water_height[first], one);
                    used += 1;
                }
                if (one > 0.0) != (two > 0.0) {
                    let t = one / (one - two);
                    wet[used] = (water_height[first].lerp(water_height[next], t), 0.0);
                    used += 1;
                }
            }
            if used >= 3 {
                let offset = water.position.len() as u32;
                for &(point, depth) in &wet[..used] {
                    let color = if layer == Overlay::Natural {
                        let azure = (depth / 1800.0).clamp(0.0, 1.0) as f32;
                        [
                            0.014 - azure * 0.007,
                            0.16 - azure * 0.117,
                            0.24 - azure * 0.105,
                            1.0,
                        ]
                    } else {
                        let (cell, _) = self.snapshot.surface.locate(point).unwrap();
                        self.color(cell, point.normalize(), -depth, 0.0, layer)
                    };
                    water.position.push((point - origin).as_vec3().to_array());
                    water.normal.push(point.normalize().as_vec3().to_array());
                    water.color.push(color);
                }
                water.indices.extend([offset, offset + 1, offset + 2]);
                if used == 4 {
                    water.indices.extend([offset, offset + 2, offset + 3]);
                }
            }
        }
        for i in 0..total {
            let x = i % width as usize;
            let y = i / width as usize;
            let mut normal = normals[i].normalize_or_zero();
            if x == 0 || y == 0 || x + 1 == width as usize || y + 1 == width as usize {
                let point = patch.key.sample(SEGMENTS, x as u32, y as u32);
                normal = self.border_normal(point, region.as_deref());
            }
            if normal == DVec3::ZERO {
                normal = absolute[i].normalize();
            }
            let slope = (1.0 - normal.dot(absolute[i].normalize())).clamp(0.0, 1.0);
            let mut color = colors[i];
            if layer == Overlay::Natural && heights[i] > 0.0 {
                let rock = (slope * 6.0).min(0.6) as f32;
                for (channel, bare) in color.iter_mut().zip([0.26, 0.22, 0.19]) {
                    *channel = *channel * (1.0 - rock) + bare * rock;
                }
            }
            terrain
                .position
                .push((absolute[i] - origin).as_vec3().to_array());
            terrain.normal.push(normal.as_vec3().to_array());
            terrain.color.push(color);
        }
        terrain.indices = triangulation;
        let bounds_radius_m = terrain
            .position
            .iter()
            .chain(&water.position)
            .map(|&point| DVec3::from(glam::Vec3::from_array(point)).length())
            .fold(0.0, f64::max);
        Tile {
            patch,
            origin_m: origin,
            bed_m: heights.into_boxed_slice(),
            terrain,
            water,
            min_m: minimum,
            max_m: maximum,
            bounds_radius_m,
        }
    }

    fn border_normal(&self, point: DVec3, region: Option<&Region>) -> DVec3 {
        let east = DVec3::Z.cross(point).try_normalize().unwrap_or(DVec3::Y);
        let north = point.cross(east).normalize();
        let sample = |tangent: DVec3| {
            let step = 150.0 / PLANET_RADIUS_M;
            let direction = (point + tangent * step).normalize();
            let base = self.base_bed_m(direction);
            self.refine_bed(direction, base, region).0
        };
        let grad_east = (sample(east) - sample(-east)) / 300.0;
        let grad_north = (sample(north) - sample(-north)) / 300.0;
        (point - east * grad_east - north * grad_north).normalize()
    }

    fn color(&self, id: usize, p: DVec3, height: f64, ice: f64, overlay: Overlay) -> [f32; 4] {
        let c = self.snapshot.climate[id];
        let geology = self.snapshot.geology[id];
        let color = match overlay {
            Overlay::Natural => {
                let frost = (ice / 22.0 + c.snow_mm / 200.0).clamp(0.0, 1.0) as f32;
                let vegetation = ((c.tree_fraction * 1.3 + 0.55 * c.grass_fraction)
                    * smoothstep(height / 45.0))
                .clamp(0.0, 1.0) as f32;
                let salt = self.snapshot.settings.seed as u32;
                let roughness = (0.50 * value_noise(p * 415.0, salt)
                    + 0.34 * value_noise(p * 34_000.0, salt.wrapping_add(18))
                    + 0.26 * value_noise(p * 870_000.0, salt.wrapping_add(825)))
                    as f32;
                let sand = [0.37 + 0.045 * roughness, 0.255 + 0.030 * roughness, 0.135];
                let cover = [0.046 + 0.018 * roughness, 0.19 + 0.046 * roughness, 0.075];
                let bare = blend(
                    sand,
                    [0.22, 0.18, 0.15],
                    (height.max(0.0) / 3200.0).min(1.0) as f32,
                );
                blend(blend(bare, cover, vegetation), [0.84, 0.91, 0.98], frost)
            }
            Overlay::Elevation => {
                if height < 0.0 {
                    blend(
                        [0.04, 0.23, 0.31],
                        [0.008, 0.035, 0.14],
                        (-height / 5500.0).clamp(0.0, 1.0) as f32,
                    )
                } else {
                    ramp(
                        height / 4900.0,
                        [[0.10, 0.25, 0.08], [0.59, 0.34, 0.17], [0.96, 0.97, 0.98]],
                    )
                }
            }
            Overlay::Plates => {
                let hash = geology.plate_id.wrapping_add(11).wrapping_mul(0x9e37_79b1);
                let channel = |shift| ((hash >> shift) & 255_u32) as f32 / 470.0 + 0.14;
                [channel(0), channel(8), channel(16)]
            }
            Overlay::CrustAge => ramp(
                geology.crust_age_myr / 1600.0,
                [[0.30, 0.043, 0.10], [0.17, 0.14, 0.45], [0.84, 0.66, 0.28]],
            ),
            Overlay::Temperature => ramp(
                (c.annual_temperature_c + 32.0) / 68.0,
                [[0.04, 0.20, 0.65], [0.12, 0.64, 0.34], [0.83, 0.12, 0.04]],
            ),
            Overlay::Rainfall => ramp(
                c.annual_precipitation_mm / 2200.0,
                [[0.34, 0.22, 0.12], [0.045, 0.44, 0.34], [0.07, 0.44, 0.9]],
            ),
            Overlay::Runoff => ramp(
                c.annual_runoff_mm / 1400.0,
                [[0.15, 0.115, 0.085], [0.025, 0.42, 0.49], [0.28, 0.7, 0.96]],
            ),
            Overlay::Ice => blend(
                [0.035, 0.08, 0.12],
                [0.84, 0.96, 1.0],
                (ice / 180.0).clamp(0.0, 1.0).max(c.sea_ice_fraction) as f32,
            ),
            Overlay::Wind => ramp(
                c.east_m_s.hypot(c.north_m_s) / 25.0,
                [[0.09, 0.09, 0.15], [0.13, 0.45, 0.62], [0.83, 0.74, 0.26]],
            ),
        };
        [color[0], color[1], color[2], 1.0]
    }
}

impl Tile {
    /// Intersect a radial query with this tile's displayed solid triangles, including edge stitching.
    pub fn ground_at(&self, direction: DVec3) -> Option<SurfacePoint> {
        let direction = direction.normalize_or_zero();
        let (u, v) = self.patch.key.local_coordinates(direction)?;
        let x = ((u * f64::from(SEGMENTS)) as u32).min(SEGMENTS - 1);
        let y = ((v * f64::from(SEGMENTS)) as u32).min(SEGMENTS - 1);
        let width = SEGMENTS + 1;
        let position = |i: u32| {
            DVec3::from(glam::Vec3::from_array(self.terrain.position[i as usize])) + self.origin_m
        };
        // Search adjacent quads too. A stitched edge can shift a hit across the nominal boundary.
        for row in y.saturating_sub(1)..=(y + 1).min(SEGMENTS - 1) {
            for col in x.saturating_sub(1)..=(x + 1).min(SEGMENTS - 1) {
                let i = row * width + col;
                for ids in [[i, i + 1, i + width], [i + 1, i + width + 1, i + width]] {
                    let [a, b, c] = ids.map(position);
                    if let Some((distance_m, normal)) = intersect([a, b, c], DVec3::ZERO, direction)
                    {
                        return Some(SurfacePoint {
                            position_m: direction * distance_m,
                            normal,
                        });
                    }
                }
            }
        }
        None
    }

    /// Intersect the same triangles submitted to the renderer, including solid and water surfaces.
    pub fn hit(&self, origin_m: DVec3, direction: DVec3, far_m: f64) -> Option<SurfaceHit> {
        self.hit_deformed(origin_m, direction, far_m, &[], 0.0)
    }

    pub fn hit_deformed(
        &self,
        origin_m: DVec3,
        direction: DVec3,
        far_m: f64,
        offsets: &[[f32; 3]],
        weight: f32,
    ) -> Option<SurfaceHit> {
        let local_origin = origin_m - self.origin_m;
        let along = -local_origin.dot(direction);
        let closest = (local_origin + direction * along.max(0.0)).length_squared();
        let extent = self.bounds_radius_m + if weight > 0.0 { 5000.0 } else { 0.0 };
        if closest > extent.powi(2) || along - extent > far_m {
            return None;
        }
        let mut result = None;
        let mut nearest = far_m;
        for (geometry, is_water) in [(&self.terrain, false), (&self.water, true)] {
            for &indices in geometry.indices.as_chunks::<3>().0 {
                let triangle = indices.map(|i| {
                    let i = i as usize;
                    let mut point = glam::Vec3::from_array(geometry.position[i]);
                    if !is_water && let Some(&offset) = offsets.get(i) {
                        point += glam::Vec3::from_array(offset) * weight;
                    }
                    DVec3::from(point)
                });
                if let Some((distance_m, normal)) = intersect(triangle, local_origin, direction)
                    && distance_m < nearest
                {
                    nearest = distance_m;
                    result = Some(SurfaceHit {
                        point: SurfacePoint {
                            position_m: origin_m + direction * distance_m,
                            normal,
                        },
                        distance_m,
                        is_water,
                    });
                }
            }
        }
        result
    }
}

fn intersect([a, b, c]: [DVec3; 3], origin: DVec3, ray: DVec3) -> Option<(f64, DVec3)> {
    let (ab, ac) = (b - a, c - a);
    let cross = ray.cross(ac);
    let determinant = ab.dot(cross);
    if determinant.abs() < 1e-15 {
        return None;
    }
    let offset = origin - a;
    let u = offset.dot(cross) / determinant;
    let q = offset.cross(ab);
    let v = ray.dot(q) / determinant;
    let t = ac.dot(q) / determinant;
    if u >= -1e-8 && v >= -1e-8 && u + v <= 1.0 + 1e-8 && t > 0.0 {
        return Some((t, ab.cross(ac).normalize()));
    }
    None
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn ramp(x: f64, colors: [[f32; 3]; 3]) -> [f32; 3] {
    let t = (x.clamp(0.0, 1.0) * 2.0) as f32;
    if t <= 1.0 {
        blend(colors[0], colors[1], t)
    } else {
        blend(colors[1], colors[2], t - 1.0)
    }
}

fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Face;
    use terra_core::simulation::{Simulation, WorldSettings};

    #[test]
    fn shared_positions_and_collision_at_fixed_revision() {
        let mut simulation = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let landscape = Landscape::new(Arc::new(simulation.snapshot()));
        let east = landscape.tile(
            Patch {
                key: TileKey::root(Face::East),
                coarser_edges: 0,
            },
            Overlay::Natural,
        );
        let forward = landscape.tile(
            Patch {
                key: TileKey::root(Face::Forward),
                coarser_edges: 0,
            },
            Overlay::Natural,
        );
        let stride = SEGMENTS as usize + 1;
        for y in 0..stride {
            assert_eq!(
                east.bed_m[y * stride + stride - 1],
                forward.bed_m[y * stride]
            );
        }
        let position = DVec3::new(1.0, 0.3, 0.2).normalize();
        let found = east.ground_at(position).unwrap();
        assert!((found.position_m.normalize() - position).length() < 1e-12);
        assert!(found.normal.dot(position) > 0.99);
        let rebuilt = landscape.tile(east.patch, Overlay::Elevation);
        assert_eq!(rebuilt.terrain.position, east.terrain.position);
        assert_eq!(rebuilt.bed_m, east.bed_m);
    }

    #[test]
    fn sewn_child_edges_follow_coarse_triangles_across_faces() {
        let mut simulation = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap();
        let landscape = Landscape::new(Arc::new(simulation.snapshot()));
        let parent = TileKey::root(Face::East);
        let child = landscape.tile(
            Patch {
                key: parent.children()[1],
                coarser_edges: Edge::Right.mask(),
            },
            Overlay::Natural,
        );
        let neighbor = landscape.tile(
            Patch {
                key: TileKey::root(Face::Forward),
                coarser_edges: 0,
            },
            Overlay::Natural,
        );
        let width = SEGMENTS as usize + 1;
        let position = |tile: &Tile, index| {
            tile.origin_m + DVec3::from(glam::Vec3::from_array(tile.terrain.position[index]))
        };
        for y in 0..width {
            let start = position(&neighbor, y / 2 * width);
            let expected = if y % 2 == 0 {
                start
            } else {
                (start + position(&neighbor, (y / 2 + 1) * width)) * 0.5
            };
            let actual = position(&child, y * width + width - 1);
            // Orbital patch vertices are f32 offsets from different f64 origins.
            assert!(
                expected.distance(actual) < 0.4,
                "edge sample {y}: {} m",
                expected.distance(actual)
            );
        }
        let (ray, hit) = {
            let p = child.patch.key.center();
            let ray = (PLANET_RADIUS_M + 20_000.0) * p;
            (ray, child.hit(ray, -p, 2e6).unwrap())
        };
        assert!(hit.point.position_m.distance(ray) > 100.0);
        assert!(hit.point.normal.dot(hit.point.position_m.normalize()) > 0.9);
    }

    #[test]
    fn generating_regional_geometry_does_not_change_the_physical_trajectory() {
        use terra_core::{simulation::Fidelity, time::PlanetTime};
        let settings = WorldSettings {
            frequency: 2,
            ..Default::default()
        };
        let mut plain = Simulation::new(settings).unwrap();
        let mut with_terrain = Simulation::new(settings).unwrap();
        let snapshot = Arc::new(with_terrain.snapshot());
        let landscape = Landscape::new(Arc::clone(&snapshot));
        let direction = snapshot.marker.direction;
        let key = TileKey::at(direction, regional::LEVEL);
        let patch = Patch {
            key,
            coarser_edges: 0,
        };
        let fine = landscape.tile(patch, Overlay::Natural);
        let other = Arc::new(with_terrain.snapshot());
        let reconstructed = Landscape::new(other).tile(patch, Overlay::Temperature);
        assert_eq!(fine.bed_m, reconstructed.bed_m);
        assert_eq!(fine.terrain.position, reconstructed.terrain.position);
        let target = PlanetTime::at_year(2_500_000);
        plain.advance_to(target, Fidelity::Representative).unwrap();
        with_terrain
            .advance_to(target, Fidelity::Representative)
            .unwrap();
        let plain = plain.snapshot();
        let compared = with_terrain.snapshot();
        assert_eq!(plain.bed_m.as_ref(), compared.bed_m.as_ref());
        assert_eq!(plain.carbon_ppm, compared.carbon_ppm);
    }
}
