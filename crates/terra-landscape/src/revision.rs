//! In-process revision keys for derived landscape resources.
//!
//! [`Revisions`] hashes a `WorldSnapshot` into four cache identities with a
//! one-way lifetime:
//!
//! ```text
//! BedKey → SolidKey → WaterKey
//!                  └→ AppearanceKey
//! ```
//!
//! A downstream key always contains its upstream key, so a change at one level
//! invalidates everything built from it, while a change confined to a later
//! level (weather, lakes, palette) cannot rebuild bedrock.
//!
//! # These are not durable identifiers
//!
//! The hashes use [`std::hash::DefaultHasher`], which is not specified as stable
//! across Rust versions, and `world` is a random in-session UUID. Use revision
//! keys for in-process cache invalidation only. A feature that must survive a
//! save needs an explicit stable record in the snapshot or checkpoint, never a
//! revision hash. See `docs/07-data-formats.md` §5.
//!
//! # Quantization
//!
//! Continuous fields are binned before hashing so numerical noise does not
//! repaint every frame while visible seasonal change still updates. Bins:
//! temperature 0.25 °C, precipitation and runoff 4 mm/yr, vegetation and sea
//! ice 0.004, snow 1 mm, soil water 2 mm, wind 0.1 m/s. Values sitting on a bin
//! boundary can still flip; the quantization reduces churn, it does not make
//! the key continuous.
//!
//! # Exclusions
//!
//! Fields and weather details with no terrain consumer are deliberately absent:
//! humidity and instantaneous rain, lake depth from the appearance key, and the
//! marker deployment flag. Bedrock also excludes climate entirely.

use std::hash::{Hash, Hasher};

use terra_core::simulation::WorldSnapshot;

use crate::GENERATOR_VERSION;

/// Identity of the physical bed, common datum and deterministic morphology.
///
/// Invalidated by a new world, a geological revision, a sea-datum change, or a
/// change to `GENERATOR_VERSION`. Climate does not affect this key.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BedKey {
    /// In-session world UUID. Not stable across runs.
    pub world: u128,
    /// Core geography/geology revision counter.
    pub geology: u64,
    /// Exact bit pattern of the solved sea datum, so any datum change
    /// invalidates rather than silently reusing a stale shoreline.
    pub datum_bits: u64,
    /// Reconstruction generator version from `surface.rs`.
    pub generator: u32,
}

impl BedKey {
    /// Build the bed identity from the snapshot.
    pub fn of(snapshot: &WorldSnapshot) -> Self {
        Self {
            world: snapshot.world_id.as_u128(),
            geology: snapshot.geography_revision,
            datum_bits: snapshot.sea_level_m.to_bits(),
            generator: GENERATOR_VERSION,
        }
    }
}

/// Solid geometry identity: bed plus grounded ice and drainage-driving climate.
///
/// Includes the binned-runoff hash because cached regional morphology depends on
/// it. Excludes snow, sea ice, temperature and wind: they do not move solid
/// geometry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SolidKey {
    pub bed: BedKey,
    /// Hash of every cell's grounded ice thickness.
    pub ice: u64,
    /// Hash of binned annual runoff used by regional morphology.
    pub regional_climate: u64,
}

/// Water geometry identity: solid plus lake depth and stream eligibility.
///
/// Because it embeds [`SolidKey`], grounded-ice or bed changes also invalidate
/// water. Snow and wind do not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaterKey {
    pub solid: SolidKey,
    /// Hash of lake depth and the `stream_runoff` visibility bit per cell.
    pub lakes: u64,
}

/// Appearance identity: solid plus quantized weather fields and palette version.
///
/// Includes the eight material families' inputs and wind, but not lake depth:
/// liquid lakes repaint through the water pass, not the land appearance cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppearanceKey {
    pub solid: SolidKey,
    /// Quantized hash of temperature, precipitation, runoff, cover, snow, soil
    /// water, sea ice and wind.
    pub fields: u64,
    /// `PALETTE_VERSION`; changes to colour meaning invalidate appearance only.
    pub palette: u32,
}

/// The three published display identities for one snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Revisions {
    /// Bed, grounded ice and drainage-driving climate identity.
    pub solid: SolidKey,
    /// Water geometry identity.
    pub water: WaterKey,
    /// Land colour and material identity.
    pub appearance: AppearanceKey,
}

impl Revisions {
    /// Display identities computed at publication time.
    ///
    /// Weather details that have no terrain consumer (for example humidity and
    /// instantaneous rain) are excluded on purpose. The hashes visit cells in
    /// snapshot order, so the result is deterministic within a build and
    /// independent of worker scheduling.
    pub fn of(snapshot: &WorldSnapshot) -> Self {
        let mut ice = std::hash::DefaultHasher::new();
        let mut lakes = std::hash::DefaultHasher::new();
        let mut fields = std::hash::DefaultHasher::new();
        for c in snapshot.climate.iter() {
            c.grounded_ice_m.to_bits().hash(&mut ice);
            c.lake_depth_m.to_bits().hash(&mut lakes);
            crate::surface::stream_runoff(c.annual_runoff_mm).hash(&mut lakes);
            // Quantize each visual field to a fixed bin before hashing. This
            // list is the appearance contract: adding a field changes when
            // appearance invalidates, so bump PALETTE_VERSION with it.
            for (value, units_per_bin) in [
                (c.temperature_c, 0.25),
                (c.annual_temperature_c, 0.25),
                (c.annual_precipitation_mm, 4.0),
                (c.annual_runoff_mm, 4.0),
                (c.tree_fraction, 0.004),
                (c.grass_fraction, 0.004),
                (c.snow_mm, 1.0),
                (c.soil_water_mm, 2.0),
                (c.sea_ice_fraction, 0.004),
                (c.east_m_s, 0.1),
                (c.north_m_s, 0.1),
            ] {
                ((value / units_per_bin).floor() as i32).hash(&mut fields);
            }
        }
        // Solid embeds the regional runoff key, so cached morphology survives a
        // temperature-only or snow-only update but not a wetter/drier regime.
        let solid = SolidKey {
            bed: BedKey::of(snapshot),
            ice: ice.finish(),
            regional_climate: crate::regional::climate_key(snapshot),
        };
        Self {
            solid,
            water: WaterKey {
                solid,
                lakes: lakes.finish(),
            },
            appearance: AppearanceKey {
                solid,
                fields: fields.finish(),
                palette: crate::appearance::PALETTE_VERSION,
            },
        }
    }

    /// Diagnostic colour derived from the committed keys.
    ///
    /// Used by the `Revision` overlay so a viewer can see when a resource
    /// changed. The channels have no physical meaning.
    pub fn diagnostic_rgb(self) -> [f32; 4] {
        let channel = |n: u64| 0.12 + 0.73 * (n & 255) as f32 / 255.0;
        [
            channel((self.solid.bed.world as u64).rotate_right(21)),
            channel(self.solid.bed.geology.wrapping_mul(157)),
            channel(self.appearance.fields),
            1.0,
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::DVec3;
    use terra_core::{
        PLANET_RADIUS_M,
        simulation::{Simulation, WorldSettings},
    };

    use super::*;
    use crate::{Landscape, Overlay, TileKey, cut::Patch};

    #[test]
    fn flat_fixed_bed_resources_follow_their_own_dependencies() {
        let mut w = Simulation::new(WorldSettings {
            frequency: 2,
            ..Default::default()
        })
        .unwrap()
        .snapshot();
        w.bed_m = vec![100.0; w.bed_m.len()].into();
        for c in Arc::make_mut(&mut w.climate) {
            c.grounded_ice_m = 0.0;
            c.lake_depth_m = 0.0;
            c.snow_mm = 0.0;
            c.tree_fraction = 0.0;
            c.grass_fraction = 0.0;
            c.temperature_c = -10.0;
        }
        let mut w = Arc::new(w);
        let patch = Patch::unstitched(TileKey::at(DVec3::X, 0));
        let mut landscape = Landscape::new(w.clone());
        let mut tile = landscape.tile(patch);
        let initial = Revisions::of(&w);
        let paint = landscape.colors(&tile, Overlay::Natural, false, false);
        let ground = tile.ground_at(DVec3::X).unwrap();
        assert!(ground.normal.dot(DVec3::X) > 0.99);
        assert!(tile.water.indices.is_empty());

        let mut appearance = (*w).clone();
        for c in Arc::make_mut(&mut appearance.climate) {
            c.snow_mm = 80.0;
            c.tree_fraction = 0.5;
        }
        let after = Revisions::of(&appearance);
        assert_eq!(initial.solid, after.solid);
        assert_eq!(initial.water, after.water);
        assert_ne!(initial.appearance, after.appearance);
        w = Arc::new(appearance);
        landscape.set_snapshot(w.clone());
        assert_ne!(
            landscape
                .colors(&tile, Overlay::Natural, false, false)
                .terrain,
            paint.terrain
        );
        assert_ne!(
            landscape.colors(&tile, Overlay::Snow, false, false).terrain,
            paint.terrain
        );
        assert_eq!(
            tile.ground_at(DVec3::X).unwrap().position_m,
            ground.position_m
        );

        let mut lake = (*w).clone();
        let members = (0..lake.bed_m.len() as u32).collect();
        crate::surface::test_lake_basin(&mut lake, members, 500.0);
        for c in Arc::make_mut(&mut lake.climate) {
            c.lake_depth_m = 210.0;
        }
        let with_lake = Revisions::of(&lake);
        assert_eq!(after.solid, with_lake.solid);
        assert_eq!(after.appearance, with_lake.appearance);
        assert_ne!(after.water, with_lake.water);
        w = Arc::new(lake);
        landscape.set_snapshot(w.clone());
        let solid = tile.terrain.clone();
        landscape.update_water(&mut tile);
        assert!(Arc::ptr_eq(&solid, &tile.terrain));
        let origin = DVec3::X * (PLANET_RADIUS_M + 1000.0);
        let wet = tile.hit(origin, -DVec3::X, f64::INFINITY).unwrap();
        assert!(wet.is_water);
        assert!(wet.point.position_m.length() > ground.position_m.length() + 80.0);

        let mut ice = (*w).clone();
        for c in Arc::make_mut(&mut ice.climate) {
            c.grounded_ice_m = 100.0;
        }
        let frozen = Revisions::of(&ice);
        assert_eq!(with_lake.solid.bed, frozen.solid.bed);
        assert_ne!(with_lake.solid, frozen.solid);
        assert_ne!(with_lake.water, frozen.water);
        assert_ne!(with_lake.appearance, frozen.appearance);
        landscape.set_snapshot(Arc::new(ice));
        let raised = landscape.tile(patch).ground_at(DVec3::X).unwrap();
        let height_change = raised.position_m.length() - ground.position_m.length();
        assert!((height_change - 100.0).abs() < 0.2);

        let mut marker = (*w).clone();
        marker.marker.deployed = !marker.marker.deployed;
        assert_eq!(with_lake, Revisions::of(&marker));
    }
}
