//! Derived visual land cover at a geographic sample.
//!
//! [`reconstruct`] turns a continuous [`EnvironmentSample`] plus reconstructed
//! site geometry into an [`EcologicalSurface`]. The result drives terrain vertex
//! colour and material detail. It is **not** a physical simulation: the physical
//! model's carbon, albedo and hydrology budgets are not read or written here.
//!
//! # Inputs and units
//!
//! * Bed, ice, grade, depression and sediment are metres relative to the
//!   snapshot sea datum.
//! * Fractions and wetness are dimensionless in `0..=1`.
//! * Grade is rise/run (a slope) from a centred difference at
//!   ±[`ECOLOGY_RADIUS_M`], i.e. over a 240 m span.
//!
//! # Invariants
//!
//! * The eight [`EcologicalCover`] fractions are each in `0..=1` and sum to 1.
//! * `rooted_forest` and `rooted_meadow` are the pre-snow/pre-ice potential.
//!   `cover.forest` and `cover.herbaceous` are that potential masked by
//!   `exposed = 1 - land_ice - snow`; they are the drawn fractions.
//! * Wetness changes colour and material only; it never moves the cover
//!   partitions. This keeps wet and dry ground topologically identical.
//! * Submerged sites produce no rooted or exposed vegetation.
//! * Pattern noise whose wavelength is below the sampling Nyquist limit fades
//!   toward its 0.5 mean; `spacing_m == 0` reproduces the unscaled ground colour
//!   bit-for-bit, so only coarse vertex colour changes.
//!
//! See `docs/04-landscape.md` §7.

use glam::{DVec3, Vec4};

use crate::{
    EnvironmentSample,
    appearance::{EcologicalCover, surface_reflectance},
    fields::feather,
};

/// Derived terrain cover at a geographic sample.
///
/// These are visual fractions, independent of the physical model's carbon,
/// albedo and hydrology budgets. The fractions sum to 1; see
/// [`EcologicalCover`](crate::EcologicalCover) for the layer meanings.
#[derive(Clone, Copy, Debug)]
pub struct EcologicalSurface {
    /// Drawn cover mixture after snow and land ice are applied.
    pub cover: EcologicalCover,
    /// Rooted forest potential before temporary snow and ice are applied.
    pub rooted_forest: f64,
    /// Rooted meadow potential before temporary snow and ice are applied.
    pub rooted_meadow: f64,
    /// Grade (rise/run) measured across the 240 m ecological baseline.
    pub grade: f64,
    /// Reconstructed deposition in metres. This is separate from soil depth.
    pub sediment_m: f64,
    /// Bounded wetness proxy from continuous soil water and depositional setting.
    pub wetness: f64,
    /// Linear reflectance and squared roughness handed to the terrain material.
    pub(crate) reflectance_roughness: Vec4,
}

impl EcologicalSurface {
    /// Split the cover into the two shader detail channels.
    ///
    /// Channel 0 separates exposed rock from vegetation; channel 1 groups
    /// depositional/soil cover and land ice. Only the weight split is exposed;
    /// the colour itself stays in [`EcologicalSurface::reflectance_roughness`].
    pub(crate) fn detail_weights(self) -> [[f32; 2]; 2] {
        let c = self.cover;
        [
            [c.rock as f32, (c.forest + c.herbaceous) as f32],
            [
                (c.alluvium + c.soil + c.dry_cover) as f32,
                c.land_ice as f32,
            ],
        ]
    }
}

/// Reconstructed site geometry and substrate passed to [`reconstruct`].
pub(crate) struct EcologicalSite {
    /// Canonical reconstructed bed in metres above the snapshot sea datum.
    pub bed_m: f64,
    /// Grounded ice thickness in metres (already coast-faded by the caller).
    pub ice_m: f64,
    /// Rise/run across the ecology baseline.
    pub grade: f64,
    /// Closed-depression depth in metres; drives inset/alluvial floors.
    pub depression_m: f64,
    /// Reconstructed deposition in metres, not soil depth.
    pub sediment_m: f64,
    /// Substrate erodibility province in `0..=1`.
    pub erodibility: f64,
    /// Sample spacing in metres; controls whether fine pattern noise is resolved.
    pub spacing_m: f64,
}

/// Half-width of the ecology grade baseline: grade spans 240 m.
pub(crate) const ECOLOGY_RADIUS_M: f64 = 120.0;

/// Reconstruct visual cover from continuous fields and local site geometry.
///
/// `seed` is the physical world seed and fixes the pattern noise; it is not a
/// per-frame random draw. `direction` is the unit planet-fixed sample direction
/// and supplies the noise coordinates in metres.
pub(crate) fn reconstruct(
    field: EnvironmentSample,
    site: EcologicalSite,
    direction: DVec3,
    seed: u32,
) -> EcologicalSurface {
    use terra_core::{PLANET_RADIUS_M, terrain::value_noise};

    let metres = direction * PLANET_RADIUS_M;
    let province =
        (0.48 + 0.44 * (site.erodibility - 0.5) + 0.26 * value_noise(metres / 710_000.0, seed))
            .clamp(0.0, 1.0);
    // Pattern noise resolves only while the sampling spacing is under its
    // Nyquist limit. Centre the zeroed signal on 0.5 so coarser samples keep the
    // same mean colour instead of shifting toward zero. Spacing 0 is unchanged.
    let patch_resolved = 1.0 - feather((site.spacing_m - 82.0) / 163.0);
    let vegetation_resolved = 1.0 - feather((site.spacing_m - 20.0) / 40.0);
    let patch_noise = value_noise(metres / 490.0, seed.wrapping_add(73));
    let vegetation_noise = value_noise(metres / 120.0, seed.wrapping_add(419));
    // At full resolution keep the original value bit-for-bit; below Nyquist keep
    // the mean by fading toward 0.5.
    let patch = if patch_resolved >= 1.0 {
        patch_noise
    } else {
        0.5 + (patch_noise - 0.5) * patch_resolved
    };
    let vegetation_patch = if vegetation_resolved >= 1.0 {
        vegetation_noise
    } else {
        0.5 + (vegetation_noise - 0.5) * vegetation_resolved
    };
    let climate_wet = feather((field.annual_precipitation_mm - 170.0) / 1250.0);
    let land = feather(site.bed_m / 24.0);
    let ice = feather(site.ice_m / 22.0) * land;
    let snow = field.snow_cover(site.bed_m) * (1.0 - ice);
    // Drawn vegetation is the rooted potential masked by temporary cover. Snow
    // and land ice hide roots; they do not erase the rooting potential fields.
    let exposed = 1.0 - ice - snow;
    // Rooting becomes patchy across moderate slopes and fails on steep scarp
    // facets. Keep some cover where the same grade has a sheltered substrate.
    let rock = feather((site.grade - 0.15 + 0.12 * patch) / 0.38);
    // Sediment and closed depressions form flat, depositional floors. They are
    // most alluvial where the grade is low and the site is above sea level.
    let sediment = feather(site.sediment_m / 3.0);
    let inset = feather((site.depression_m - 2.5) / 17.0);
    let floor = sediment.max(inset) * (1.0 - feather((site.grade - 0.11) / 0.20)) * land;
    let rock = rock * (1.0 - 0.61 * floor) * land;
    let alluvium = (1.0 - rock) * floor * (0.82 + 0.10 * patch);
    let habitable = (1.0 - rock - alluvium) * land;
    // Physical cover bounds visual suitability; weather does not move the
    // underlying rock/soil partition. The patch fields only redistribute emphasis.
    let grove = value_noise(metres / 1400.0, seed.wrapping_add(627))
        * (1.0 - feather((site.spacing_m - 220.0) / 460.0));
    let opening = value_noise(metres / 64.0, seed.wrapping_add(708));
    let local_weight = 1.0 - feather((site.spacing_m - 7.0) / 24.0);
    let opening_strength = local_weight * feather((-opening - 0.15) / 0.45);
    // Climate cover sets the potential; grove/opening noise only redistributes
    // it. This is why a weather change can repaint the ground without changing
    // the rock/soil/alluvium partition.
    let potential = habitable
        * (field.tree_fraction * (1.05 + 0.29 * vegetation_patch + 0.32 * grove)).clamp(0.0, 1.0);
    let tree = potential * (1.0 - 0.99 * opening_strength);
    let herbs = (habitable - tree) * (field.grass_fraction * (1.05 + 0.38 * patch)).clamp(0.0, 1.0)
        + (potential - tree) * 0.58;
    let herbs = herbs.min(habitable - tree);
    let bare = (1.0 - rock - alluvium - tree - herbs).max(0.0);
    let scrub = bare * (1.0 - climate_wet) * 0.38 * land;
    let cover = EcologicalCover {
        forest: tree * exposed,
        herbaceous: herbs * exposed,
        dry_cover: scrub * exposed,
        rock: rock * exposed,
        soil: (bare - scrub) * exposed,
        alluvium: alluvium * exposed,
        snow,
        land_ice: ice,
    };
    // Wetness is a reflectance/material proxy: it darkens and smooths the
    // existing cover but must not change any cover fraction.
    let wetness = feather(field.soil_water_mm / 150.0) * (0.60 + 0.40 * floor);
    let reflectance_roughness = surface_reflectance(
        cover,
        field,
        province,
        0.70 * patch + 0.30 * vegetation_patch,
        wetness,
        false,
    );
    EcologicalSurface {
        cover,
        rooted_forest: tree,
        rooted_meadow: herbs,
        grade: site.grade,
        sediment_m: site.sediment_m,
        wetness,
        reflectance_roughness,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(field: EnvironmentSample, bed_m: f64, grade: f64, ice_m: f64) -> EcologicalSurface {
        reconstruct(
            field,
            EcologicalSite {
                bed_m,
                ice_m,
                grade,
                depression_m: if grade < 0.1 { 14.0 } else { 0.0 },
                sediment_m: if grade < 0.1 { 4.0 } else { 0.0 },
                erodibility: 0.55,
                spacing_m: 0.0,
            },
            DVec3::X,
            31742,
        )
    }

    #[test]
    fn ecology_reserves_frost_and_exposes_rock_on_steep_faces() {
        let climate = EnvironmentSample {
            annual_precipitation_mm: 1200.0,
            tree_fraction: 0.65,
            grass_fraction: 0.2,
            ..Default::default()
        };
        let floor = profile(climate, 200.0, 0.04, 0.0);
        let rock = profile(climate, 200.0, 0.63, 0.0);
        let ice = profile(climate, 200.0, 0.48, 60.0);
        let snow = profile(
            EnvironmentSample {
                snow_mm: 180.0,
                temperature_c: -7.0,
                ..climate
            },
            200.0,
            0.04,
            0.0,
        );
        let submerged = profile(climate, -20.0, 0.1, 0.0);
        assert!(floor.cover.alluvium > 0.75);
        assert!(rock.cover.rock > 0.95);
        assert_eq!(ice.cover.land_ice, 1.0);
        assert_eq!(snow.cover.snow, 1.0);
        assert_eq!(submerged.cover.forest + submerged.cover.herbaceous, 0.0);
        for sample in [floor, rock, ice, snow, submerged] {
            let c = sample.cover;
            let fractions = [
                c.forest,
                c.herbaceous,
                c.dry_cover,
                c.rock,
                c.soil,
                c.alluvium,
                c.snow,
                c.land_ice,
            ];
            assert!(fractions.iter().all(|v| (0.0..=1.0).contains(v)));
            assert!((fractions.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        }
        assert!(ice.reflectance_roughness.w < rock.reflectance_roughness.w);
    }

    #[test]
    fn unresolved_pattern_noise_fades_to_its_mean_with_spacing() {
        let field = EnvironmentSample {
            annual_precipitation_mm: 400.0,
            grass_fraction: 0.4,
            tree_fraction: 0.1,
            ..Default::default()
        };
        let sample = |direction, spacing_m| {
            reconstruct(
                field,
                EcologicalSite {
                    bed_m: 200.0,
                    ice_m: 0.0,
                    grade: 0.1,
                    depression_m: 0.0,
                    sediment_m: 0.0,
                    erodibility: 0.55,
                    spacing_m,
                },
                direction,
                31742,
            )
            .cover
        };
        let (x0, y0) = (sample(DVec3::X, 0.0), sample(DVec3::Y, 0.0));
        let (x_far, y_far) = (sample(DVec3::X, 5_000.0), sample(DVec3::Y, 5_000.0));
        // At spacing 0 the 490 m / 120 m patterns differ by direction.
        assert_ne!(x0.forest, y0.forest);
        // At 5 km they are below Nyquist and fade to the 0.5 mean, so the
        // direction-independent fields match exactly.
        assert_eq!(x_far.forest, y_far.forest);
        assert_eq!(x_far.soil, y_far.soil);
    }

    #[test]
    fn wetness_darkens_and_smooths_alluvium_without_moving_cover() {
        let dry = profile(EnvironmentSample::default(), 200.0, 0.03, 0.0);
        let wet = profile(
            EnvironmentSample {
                soil_water_mm: 160.0,
                ..Default::default()
            },
            200.0,
            0.03,
            0.0,
        );
        assert_eq!(dry.detail_weights(), wet.detail_weights());
        assert_eq!(dry.cover.alluvium, wet.cover.alluvium);
        assert!(wet.wetness > dry.wetness);
        assert!(
            wet.reflectance_roughness
                .cmplt(dry.reflectance_roughness)
                .all()
        );
    }
}
