//! Reproducible visual lab: fixture model, deterministic stage machine and output
//! artifacts.
//!
//! `--lab DIR --fixture NAME` drives the desktop through a fixed sequence of poses
//! and resource states, captures stills plus machine-readable evidence, and exits.
//! Comparability comes from fixing every input: seed, age, frequency, pose, route,
//! viewport, sun and the selected layer are all fixture fields, and the resolved
//! values are written to `fixture.toml` before the first frame. The stage machine
//! never depends on wall-clock ordering between terrain work and vegetation work;
//! it advances only on explicit predicates.
//!
//! # Outputs
//!
//! Written into the `--lab` directory:
//!
//! - `fixture.toml` — resolved fixture, route, viewport, sun and the raw argv;
//! - `events.log` — timestamped terrain diagnostic changes, lighting summary,
//!   plant diagnostic, slow motion frames, pilot samples and route coverage;
//! - `<stage>.png` — stills requested through `photo.rs` (`refining`, `settled`,
//!   `rebased`, `max`, `paused-after-max`, `seasonal`, `appearance`,
//!   `water-update`, `moving-*`, `final`);
//! - `<stage>-rays.csv` — an 11 × 15 screen grid plus `--probe` points, recording
//!   the drawn hit, canonical ground/water and reprojection error;
//! - `<stage>-plants.csv` — plant inventory, only for `forest-*`, `sparse-*` and
//!   `glacier`;
//! - `macro-*` maps and `macro-metrics.txt` — only with `--lab-macro-maps`, at the
//!   settled capture.
//!
//! # Stage and timeout
//!
//! [`drive`] runs one stage per settled frame. `Refining` captures as soon as the
//! fixture pose is adopted and at least one terrain tile exists; every later stage
//! waits for `!terrain.busy() && !plants.busy()` plus a 0.45 s quiet period (and a
//! ready ground stand-in for walking fixtures). Each stage gets a 180 s watchdog measured
//! from the previous transition; a timeout or a missing screenshot exits with an
//! error. A screenshot in flight blocks the stage machine but not the frame, so
//! readback latency cannot be mistaken for a hung stage.
//!
//! See `docs/05-rendering-app.md` §10, `PLAN/00-READ-ME.md` and
//! `PLAN/results/08-RESULTS.md` / `PLAN/results/10-RESULTS.md`.

mod ecological;
mod forest;
mod macro_maps;
mod phase02;

use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    sync::Arc,
};

use bevy::{
    camera::Exposure, diagnostic::DiagnosticsStore, light::CascadeShadowConfig,
    pbr::AtmosphereSettings, prelude::*,
};
use glam::DVec3;
use terra_core::PLANET_RADIUS_M;
use terra_landscape::{Landscape, Overlay, Revisions, TileKey, sample_environment};

use crate::{
    Atlas, CameraRig, SUN_DIRECTION, SunPosition,
    camera::PilotInput,
    invocation::Args,
    photo::{Photo, PhotoTarget},
    replay::{OPAQUE_CPU, OPAQUE_GPU, RenderSamples, report},
    terrain_render::TerrainView,
    vegetation::{PlantAssets, Vegetation, ground_cover::GroundCover},
    worker::{Command, Speed, Worker},
};

/// Legacy fixture labels preserved in the capture manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Orbit,
    Flight,
    Ground,
}

/// Camera pose a fixture restores before its first stage.
///
/// `direction` and `heading` are unit/radian geographic inputs; `clearance` is the
/// eye offset above the canonical ground (ground) or sea surface (orbit/flight), in
/// metres. `Mode` decides which camera rig interprets them.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub direction: DVec3,
    pub mode: Mode,
    pub clearance: f64,
    pub heading: f64,
    pub tilt: f64,
}

impl Pose {
    pub fn globe(direction: DVec3) -> Self {
        Self {
            direction,
            mode: Mode::Orbit,
            clearance: 12_000_000.0,
            heading: 0.0,
            tilt: 0.0,
        }
    }

    pub fn approach(direction: DVec3) -> Self {
        Self {
            direction,
            mode: Mode::Flight,
            clearance: 10_000.0,
            heading: 0.12,
            tilt: 1.17,
        }
    }

    pub fn walk(direction: DVec3) -> Self {
        Self {
            direction,
            mode: Mode::Ground,
            clearance: 1.68,
            heading: std::f64::consts::FRAC_PI_2,
            tilt: 1.49,
        }
    }
}

/// A resolved lab fixture: default pose, world identity and optional route.
///
/// `seed`, `frequency`, `year` and `viewport` identify the world and image; `pose`
/// and `sun` identify the view and illumination. `end`, `end_clearance`,
/// `end_heading` and `return_trip` describe an optional moving route; `name` both
/// labels the run and selects capture/motion behaviour. These values are written
/// to `fixture.toml`; changing any of them changes the fixture, so treat them as
/// data rather than tuning knobs.
pub struct Fixture {
    name: &'static str,
    pub seed: i32,
    pub frequency: u32,
    pub year: u64,
    pub viewport: [u32; 2],
    pub(super) pose: Pose,
    sun: DVec3,
    end: Option<DVec3>,
    end_clearance: Option<f64>,
    return_trip: bool,
    end_heading: Option<f64>,
}

impl Fixture {
    /// Resolve a built-in fixture name.
    ///
    /// Core names live here; forest and valley/sparse families are delegated to
    /// their submodules. Unknown names panic, so a typo fails before any window or
    /// simulation work. `flight` is the default when `--fixture` is omitted.
    pub(super) fn named(name: &str) -> Self {
        let mut f = Self {
            name: "flight",
            seed: 31742,
            frequency: 35,
            year: 0,
            viewport: [1080, 760],
            pose: Pose {
                direction: DVec3::new(0.7679950836013189, 0.049200504288279795, 0.6385631229111045),
                mode: Mode::Flight,
                clearance: 10_000.0,
                heading: 0.12,
                tilt: 1.17,
            },
            sun: SUN_DIRECTION,
            end: None,
            end_clearance: None,
            return_trip: false,
            end_heading: None,
        };
        match name {
            "world-descent" => {
                f.name = "world-descent";
                f.pose = Pose::globe(DVec3::new(
                    0.894628755863375,
                    0.116582515650361,
                    0.4313327094331977,
                ));
                f.pose.heading = std::f64::consts::FRAC_PI_2;
            }
            "flight" => {}
            "mountains" => {
                f.name = "mountains";
                // Look north from the low valley in the year-zero mountain survey.
                let longitude = -123.330_f64.to_radians();
                let centre = DVec3::new(longitude.cos(), longitude.sin(), 0.0);
                let (east, north) = crate::camera::tangent(centre);
                let direction =
                    (centre - (5_500.0 * east + 23_000.0 * north) / PLANET_RADIUS_M).normalize();
                f.pose = Pose {
                    direction,
                    mode: Mode::Flight,
                    clearance: 610.0,
                    heading: 0.17,
                    tilt: 1.41,
                };
                f.sun = (0.36 * centre - 0.88 * east - 0.32 * north).normalize();
            }
            "orbit" | "orbit-polar" | "orbit-route" | "orbit-zoom" | "orbit-local"
            | "orbit-roundtrip" => {
                f.name = "orbit";
                f.pose = Pose {
                    direction: DVec3::new(
                        0.8946286341664209,
                        0.11658344952168827,
                        0.4313327094333889,
                    ),
                    mode: Mode::Orbit,
                    clearance: 12_000_000.0,
                    heading: 0.0,
                    tilt: 0.0,
                };
                if name == "orbit-polar" {
                    f.name = "orbit-polar";
                    f.seed = 60821;
                    f.year = 45_000_000;
                    f.pose.direction = DVec3::new(-0.34, 0.29, 0.90).normalize();
                } else if name == "orbit-route" {
                    f.name = "orbit-route";
                    f.seed = -17;
                    f.year = 4_000_000;
                    f.pose.direction = DVec3::new(0.79, 0.55, 0.26).normalize();
                    f.end = Some(DVec3::new(-0.28, 0.37, 0.88).normalize());
                } else if name == "orbit-zoom" {
                    f.name = "orbit-zoom";
                    f.seed = 60821;
                    f.year = 45_000_000;
                    f.pose.direction = DVec3::new(-0.46386202, 0.39564701, 0.79265091).normalize();
                    f.end = Some(f.pose.direction);
                    f.end_clearance = Some(290_000.0);
                } else if matches!(name, "orbit-local" | "orbit-roundtrip") {
                    f.name = "orbit-local";
                    f.pose.clearance = 280_000.0;
                    f.pose.direction =
                        DVec3::new(0.7679950836013189, 0.049200504288279795, 0.6385631229111045);
                    f.end = Some(f.pose.direction);
                    f.end_clearance = Some(12.0);
                    if name == "orbit-roundtrip" {
                        f.name = "orbit-roundtrip";
                        f.pose.clearance = 12_000_000.0;
                        f.return_trip = true;
                    }
                }
            }
            "ground" | "ground-route" => {
                f.name = "ground";
                f.viewport = [960, 640];
                f.pose = Pose {
                    direction: DVec3::new(0.894628755863375, 0.116582515650361, 0.4313327094331977),
                    mode: Mode::Ground,
                    clearance: 1.68,
                    heading: std::f64::consts::FRAC_PI_2,
                    tilt: 1.49,
                };
                if name == "ground-route" {
                    f.name = "ground-route";
                    let (east, north) = crate::camera::tangent(f.pose.direction);
                    f.end = Some(
                        (f.pose.direction + (east * 12.0 + north * 15.0) / PLANET_RADIUS_M)
                            .normalize(),
                    );
                    f.return_trip = true;
                }
            }
            "glacier" | "glacier-ground" | "snowline" | "horizon-pan" => {
                f.name = "glacier";
                f.seed = 60821;
                f.year = 45_000_000;
                f.pose.direction =
                    DVec3::new(-0.3858801302156848, 0.38527345863583334, 0.8382487024597823);
                f.sun = DVec3::new(0.6056595416153279, 0.620650111580754, 0.49796582075992785);
                if name == "glacier-ground" {
                    f.name = "glacier-ground";
                    f.pose = Pose {
                        direction: DVec3::new(
                            -0.38546401146231,
                            0.38444471058570,
                            0.83882045776797,
                        )
                        .normalize(),
                        mode: Mode::Ground,
                        clearance: 1.68,
                        heading: 0.41,
                        tilt: 1.33,
                    };
                } else if name == "horizon-pan" {
                    f.name = "horizon-pan";
                    f.pose.tilt = 1.43;
                    f.pose.heading = -0.4;
                    f.end_heading = Some(1.2);
                    f.end = Some(f.pose.direction);
                } else if name == "snowline" {
                    f.name = "snowline";
                    f.pose.direction =
                        DVec3::new(-0.4969982980918194, 0.34893459478333083, 0.7945044620750898);
                    f.end = Some(DVec3::new(
                        -0.4913706096337386,
                        0.3333194758732617,
                        0.8046446737484455,
                    ));
                    f.pose.tilt = 0.68;
                }
            }
            "coast-route" => {
                f.name = "coast-route";
                f.pose.direction =
                    DVec3::new(0.6119500689437629, -0.1797313058162463, 0.7702037203424241);
                f.end = Some(DVec3::new(
                    0.7767728092244918,
                    -0.12540304869352073,
                    0.6171694080460095,
                ));
                f.pose.tilt = 0.40;
            }
            _ if forest::configure(name, &mut f) => {}
            _ if ecological::configure(name, &mut f) => {}
            _ => panic!("unknown lab fixture {name}"),
        }
        f
    }
}

/// One state of the lab's deterministic stage machine.
///
/// `entered` in [`Lab`] resets on each transition, and the 180 s watchdog is per
/// stage. `Moving` carries its start time; `Seasonal` carries the pre-advance
/// simulated millis so the next publication is unambiguously newer;
/// `Appearance` covers both appearance and water-only republication.
#[derive(Clone, Copy)]
enum Stage {
    Refining,
    Start,
    AfterStart,
    AfterSeason,
    Rebased,
    Max,
    PauseAfterMax,
    Recover,
    Moving(f64),
    PilotDown,
    PilotWalk,
    PilotUp,
    PilotOrbit,
    End,
    Seasonal(u128),
    Appearance,
    Finish,
}

/// Lab driver resource: resolved fixture, stage clock and accumulated evidence.
///
/// The measurement vectors (`frame_ms`, `motion_ms`, `opaque_*`) are per-run and
/// reported at `Finish` by `replay::report`; they are never mixed with one another.
/// `reference` is a private landscape used only for canonical ray references, so
/// the audit does not perturb the displayed cut.
#[derive(Resource)]
pub struct Lab {
    pub fixture: Fixture,
    pub pose: Pose,
    requested_overlay: Overlay,
    macro_maps: bool,
    advance_season: bool,
    rebase: bool,
    max_cycle: bool,
    motion_photos: bool,
    appearance_update: bool,
    water_update: bool,
    frame_ms: Vec<f32>,
    motion_ms: Vec<f32>,
    opaque_cpu: RenderSamples,
    opaque_gpu: RenderSamples,
    switch_overlay: Option<Overlay>,
    stage: Stage,
    directory: PathBuf,
    /// Raw argv recorded in `fixture.toml` for reproducibility.
    arguments: Vec<String>,
    /// `--viewport` was explicit, so keep the fixture viewport even if the OS
    /// clamps the on-screen window. Lab captures and LOD use the fixture size.
    explicit_viewport: bool,
    events: BufWriter<File>,
    entered: f64,
    trace: Option<String>,
    stable_since: f64,
    in_flight: Option<PathBuf>,
    crossed: [usize; 5],
    moving_photos: usize,
    probes: Vec<[u32; 2]>,
    last_crossing: Option<(usize, TileKey, bool, bool)>,
    reference: Option<Landscape>,
    route_frames: usize,
    route_covered: usize,
    descent_capture: bool,
    landing_clearance: f64,
}

impl Lab {
    pub(crate) fn pilot_input(&self) -> Option<PilotInput> {
        let neutral = PilotInput::default();
        match self.stage {
            Stage::PilotDown => Some(PilotInput {
                rise: -1.0,
                throttle: 2.5,
                ..neutral
            }),
            Stage::PilotWalk => Some(PilotInput {
                right: 1.0,
                throttle: 1.0,
                ..neutral
            }),
            Stage::PilotOrbit => Some(neutral),
            Stage::PilotUp => Some(PilotInput {
                rise: 1.0,
                throttle: 2.5,
                ..neutral
            }),
            Stage::Finish if self.fixture.name == "world-descent" => Some(neutral),
            _ => None,
        }
    }

    /// Parse `--lab` and its modifier flags, resolve the fixture and write the
    /// manifest. Returns `None` when `--lab` is absent.
    ///
    /// CLI overrides are applied before the manifest is written: `--seed`, `--age`,
    /// `--viewport`, `--lab-nadir`, `--lab-clearance`, `--lab-low-sun`, `--layer`
    /// and `--switch-layer`. The publication-update flags (`--season-update`,
    /// `--appearance-update`, `--water-update`) are mutually exclusive and require
    /// a stationary fixture, because a moving route would change the world
    /// underneath the comparison. Validate probes here only for fixed viewports.
    /// Native window dimensions are known at capture time.
    pub fn parse(args: &Args) -> Option<Self> {
        let directory = PathBuf::from(args.value("--lab")?);
        let mut fixture = Fixture::named(args.value("--fixture").unwrap_or("flight"));
        fixture.viewport = args.viewport().unwrap_or(fixture.viewport);
        if let Some(seed) = args.value("--seed") {
            fixture.seed = seed.parse().expect("--seed must be a signed integer");
        }
        if let Some(year) = args.value("--age") {
            fixture.year = year
                .parse()
                .expect("--age must be a nonnegative number of years");
        }
        if let Some(value) = args.value("--lab-nadir") {
            let values: Vec<f64> = value
                .split(',')
                .map(|value| value.parse().expect("--lab-nadir expects x,y,z"))
                .collect();
            let [x, y, z] = values.try_into().expect("--lab-nadir expects x,y,z");
            fixture.pose.direction = DVec3::new(x, y, z)
                .try_normalize()
                .expect("--lab-nadir expects a finite nonzero direction");
            let (east, north) = crate::camera::tangent(fixture.pose.direction);
            fixture.sun = (0.50 * fixture.pose.direction - 0.75 * east + 0.43 * north).normalize();
            fixture.pose.tilt = 0.0;
            fixture.pose.mode = Mode::Flight;
            fixture.end = None;
            fixture.end_clearance = None;
        }
        if let Some(value) = args.value("--lab-clearance") {
            fixture.pose.clearance = value.parse().expect("--lab-clearance expects metres");
            assert!(fixture.pose.clearance.is_finite() && fixture.pose.clearance > 0.0);
        }
        if args.has("--lab-low-sun") {
            let (east, north) = crate::camera::tangent(fixture.pose.direction);
            fixture.sun = (0.14 * fixture.pose.direction - 0.88 * east + 0.44 * north).normalize();
        }
        let parse_layer = |value: &str| {
            Overlay::OPTIONS
                .into_iter()
                .find(|(_, label)| label.to_lowercase().replace(' ', "-") == value)
                .unwrap_or_else(|| panic!("unknown lab layer {value}"))
                .0
        };
        let requested_overlay = args.value("--layer").map_or(Overlay::Natural, parse_layer);
        let switch_overlay = args.value("--switch-layer").map(parse_layer);
        fs::create_dir_all(&directory).expect("create lab directory");
        let events =
            BufWriter::new(File::create(directory.join("events.log")).expect("create lab trace"));
        let advance_season = args.has("--season-update");
        let appearance_update = args.has("--appearance-update");
        let water_update = args.has("--water-update");
        let updates = [advance_season, appearance_update, water_update]
            .into_iter()
            .filter(|&on| on)
            .count();
        assert!(
            updates == 0 || (updates == 1 && fixture.end.is_none()),
            "choose one publication update for a stationary lab fixture"
        );
        let probes = args.value("--probe").map_or_else(Vec::new, |points| {
            points
                .split(';')
                .map(|point| {
                    let (x, y) = point.split_once(',').expect("--probe expects x,y");
                    let [x, y]: [u32; 2] =
                        [x.parse().expect("probe x"), y.parse().expect("probe y")];
                    assert!(
                        args.value("--viewport").is_none()
                            || (x < fixture.viewport[0] && y < fixture.viewport[1]),
                        "probe is outside the viewport"
                    );
                    [x, y]
                })
                .collect()
        });
        let mut lab = Self {
            pose: fixture.pose,
            fixture,
            requested_overlay,
            macro_maps: args.has("--lab-macro-maps"),
            advance_season,
            rebase: args.has("--lab-rebase"),
            max_cycle: args.has("--lab-max-cycle"),
            motion_photos: !args.has("--lab-no-motion-photos"),
            appearance_update,
            water_update,
            frame_ms: Vec::new(),
            motion_ms: Vec::new(),
            opaque_cpu: RenderSamples::default(),
            opaque_gpu: RenderSamples::default(),
            switch_overlay,
            stage: Stage::Refining,
            directory,
            arguments: args.raw().to_vec(),
            explicit_viewport: args.value("--viewport").is_some(),
            events,
            entered: 0.0,
            trace: None,
            stable_since: 0.0,
            in_flight: None,
            crossed: [0; 5],
            moving_photos: 0,
            probes,
            last_crossing: None,
            reference: None,
            route_frames: 0,
            route_covered: 0,
            descent_capture: false,
            landing_clearance: 0.0,
        };
        lab.write_manifest();
        Some(lab)
    }

    /// Write `fixture.toml`: the reproducibility contract for this run.
    ///
    /// It records the resolved fixture name, seed, age, frequency, source cell
    /// count (`20 × frequency²`), patch interval count, mode, projection, 54°
    /// vertical FOV, viewport, start direction, route end/clearance, heading, tilt,
    /// eye clearance, sun, startup fidelity (`initial weather` at year 0,
    /// otherwise `representative`), the publication policy and the raw argv. It is
    /// rewritten when the window resizes so the image size always matches.
    fn write_manifest(&mut self) {
        let f = &self.fixture;
        let p = f.pose;
        let end = f
            .end
            .map_or_else(|| "[]".to_owned(), |end| format!("{:?}", end.to_array()));
        let end_clearance = f.end_clearance.unwrap_or(p.clearance);
        let source_cells = 20 * f.frequency * f.frequency;
        let startup_fidelity = if f.year == 0 {
            "initial weather"
        } else {
            "representative"
        };
        let args = &self.arguments;
        fs::write(self.directory.join("fixture.toml"), format!(
            "version = 1\nfixture = {:?}\nseed = {}\nyear = {}\nfrequency = {}\nsource_cells = {source_cells}\npatch_intervals = {}\nmode = {:?}\nprojection = \"perspective\"\nvertical_fov_degrees = 54\nviewport = {:?}\ndirection = {:?}\nroute_end = {end}\nroute_end_clearance_m = {end_clearance}\nheading_radians = {}\ntilt_radians = {}\nclearance_m = {}\nsun = {:?}\nstartup_fidelity = {startup_fidelity:?}\npublication = \"paused, complete cut at settled poses\"\nimage_encoding = \"RGBA8 sRGB PNG from linear material inputs\"\narguments = {args:?}\n",
            f.name, f.seed, f.year, f.frequency, terra_landscape::cut::SEGMENTS,
            format!("{:?}", p.mode), f.viewport, p.direction.to_array(),
            p.heading, p.tilt, p.clearance, f.sun.to_array(),
        )).expect("write lab manifest");
    }

    /// Record evidence and request one still.
    ///
    /// Before the image is queued this logs the camera/terrain diagnostic, the
    /// plant diagnostic, the plant CSV (restricted families only) and the ray
    /// audit, then sends a `Photo` message. `in_flight` keeps the stage machine
    /// waiting until `photo.rs` finishes; a missing output file is a hard error.
    /// With `--lab-macro-maps`, the settled capture additionally writes the macro
    /// maps for the displayed world.
    fn photograph(
        &mut self,
        name: &str,
        rig: &CameraRig,
        terrain: &TerrainView,
        plants: (&Vegetation, &PlantAssets),
        shots: &mut MessageWriter<Photo>,
    ) {
        if name == "settled" && self.macro_maps {
            macro_maps::write(
                &self.directory,
                terrain.world().unwrap(),
                self.pose.direction,
            );
        }
        let path = self.directory.join(format!("{name}.png"));
        if path.exists() {
            fs::remove_file(&path).expect("replace prior lab screenshot");
        }
        writeln!(
            self.events,
            "{name} eye={:?} direction={:?} forward={:?} crosses={:?} {}",
            rig.eye_m.to_array(),
            rig.direction.to_array(),
            rig.forward.to_array(),
            self.crossed,
            terrain.diagnostic()
        )
        .unwrap();
        writeln!(self.events, "{name} {}", plants.0.diagnostic(plants.1)).unwrap();
        if self.fixture.name.starts_with("forest-")
            || self.fixture.name.starts_with("sparse-")
            || self.fixture.name == "glacier"
        {
            plants
                .0
                .record(&self.directory.join(format!("{name}-plants.csv")), terrain)
                .unwrap();
        }
        self.events.flush().unwrap();
        let snapshot = terrain.snapshot().unwrap();
        let reference = self
            .reference
            .get_or_insert_with(|| Landscape::new(Arc::clone(&snapshot)));
        reference.set_snapshot(snapshot);
        write_rays(
            self.directory.join(format!("{name}-rays.csv")),
            rig,
            terrain,
            self.fixture.viewport,
            &self.probes,
            reference,
        );
        shots.write(Photo(path.clone()));
        self.in_flight = Some(path);
    }

    /// Accumulate route transitions for the final coverage line.
    ///
    /// `crossed` counts changes in climate-cell id, cube face, displayed patch,
    /// land/sea sign and snow-cover class between successive samples. The counters
    /// are evidence that a moving fixture crossed real geographic boundaries, not
    /// an assertion about the rendered image.
    fn record_crossings(&mut self, terrain: &TerrainView) {
        let Some(world) = terrain.world() else { return };
        let p = self.pose.direction;
        self.route_frames += 1;
        self.route_covered += usize::from(terrain.ground_at(p, 0).is_some());
        let (c, id) = sample_environment(world, p).unwrap();
        let key = terrain.patch_at(p).unwrap_or_else(|| TileKey::at(p, 0));
        let here = (
            id,
            key,
            c.base_bed_m >= 0.0,
            c.snow_cover(c.base_bed_m) >= 0.15,
        );
        if let Some(old) = self.last_crossing {
            self.crossed[0] += usize::from(old.0 != here.0);
            self.crossed[1] += usize::from(old.1.face() != here.1.face());
            self.crossed[2] += usize::from(old.1 != here.1);
            self.crossed[3] += usize::from(old.2 != here.2);
            self.crossed[4] += usize::from(old.3 != here.3);
        }
        self.last_crossing = Some(here);
    }
}

/// Frame resources the lab reads or writes while driving.
///
/// `Single` fields assume the default camera/light/atmosphere entities exist; the
/// lab is only installed by the desktop app. `photo` queries the capture camera so
/// the stage machine can tell when readback is still in flight.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Inputs<'w, 's> {
    atlas: ResMut<'w, Atlas>,
    plants: Res<'w, Vegetation>,
    ground_cover: Res<'w, GroundCover>,
    plant_assets: Res<'w, PlantAssets>,
    diagnostics: Res<'w, DiagnosticsStore>,
    terrain: Res<'w, TerrainView>,
    origin: Res<'w, crate::camera::Origin>,
    worker: Res<'w, Worker>,
    clock: Res<'w, Time<Real>>,
    sun: ResMut<'w, SunPosition>,
    lighting: Single<
        'w,
        's,
        (
            &'static Transform,
            &'static DirectionalLight,
            &'static CascadeShadowConfig,
        ),
    >,
    exposure:
        Single<'w, 's, (&'static Exposure, &'static AtmosphereSettings), With<crate::PlayerCamera>>,
    ambient: Res<'w, GlobalAmbientLight>,
    rebase: MessageWriter<'w, RebaseLabCamera>,
    window: Single<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    photo: Query<'w, 's, Entity, With<PhotoTarget>>,
}

/// Request a forced camera rebase before the next capture.
#[derive(Message)]
pub struct RebaseLabCamera;

/// Apply queued rebase requests by setting the rig's one-frame force flag.
pub fn rebase(mut requests: MessageReader<RebaseLabCamera>, mut rig: ResMut<CameraRig>) {
    if requests.read().next().is_some() {
        rig.force_rebase = true;
    }
}

/// Advance the stage machine by at most one transition per frame.
///
/// The order inside a frame is deliberate: apply the fixture on the first frame
/// (layer, closed panel, fixed sun), finish any screenshot readback, enforce the
/// watchdog, log a changed terrain diagnostic, and only then test the current
/// stage. A `Moving` frame updates the pose inside its arm and returns before the
/// stage assignment, so captures are requested without shifting the 8 s route
/// clock.
///
/// # Stage semantics
///
/// - `Refining` captures immediately; it exists to record the pre-settled cut.
/// - `Start` waits for settlement (forest fixtures also need 200 frame samples)
///   and logs the lighting summary before the settled still.
/// - `AfterStart` optionally performs one of rebase, Max cycle, a moving route, a
///   season advance, an appearance/water-only publication, or a layer switch. A
///   stationary fixture finishes immediately when none is selected.
/// - `Moving` runs for 8 s; `return_trip` holds the turnaround via a
///   `min(progress, 1 - progress) × 2.5` profile, clearance interpolates
///   geometrically and heading linearly. Capture thresholds are 0.17–0.83 for the
///   three sequence fixtures, otherwise one frame at 0.48. `--lab-no-motion-photos`
///   suppresses the stills but not the motion.
/// - `Seasonal` waits for a strictly newer simulated time; `Appearance` waits for
///   the cut to publish the exact revision key it injected.
/// - `Max` waits for speed `Max`, a coarse atlas and at least one more million
///   years, then pauses and waits for a settled refined cut.
/// - `End` captures the switched layer once the displayed overlay matches, then
///   `Finish` reports the four measurement series and exits successfully.
///
/// The appearance and water updates assert the resource-lifetime contract before
/// injecting a synthetic publication: water-only must change `WaterKey` without
/// `SolidKey`/`AppearanceKey`; appearance must keep `WaterKey`. A failure here is
/// a real revision-contract regression, not a fixture tolerance.
pub fn drive(
    mut lab: ResMut<Lab>,
    rig: Res<CameraRig>,
    mut input: Inputs,
    mut shots: MessageWriter<Photo>,
    mut exit: MessageWriter<AppExit>,
) {
    let lab = &mut *lab;
    let now = input.clock.elapsed_secs_f64();
    let plants = (&*input.plants, &*input.plant_assets);
    let viewport = [
        input.window.physical_width(),
        input.window.physical_height(),
    ];
    if !lab.explicit_viewport && !viewport.contains(&0) && lab.fixture.viewport != viewport {
        lab.fixture.viewport = viewport;
        lab.write_manifest();
    }
    if lab.entered == 0.0 {
        input.atlas.overlay = lab.requested_overlay;
        input.atlas.panel_open = false;
        input.sun.0 = lab.fixture.sun;
        lab.entered = now;
    }
    // The pilot continues moving during photo readback. Keep those intervals
    // visible in the trace and distinguish them from ordinary motion.
    let pilot = match lab.stage {
        Stage::PilotDown => Some("down"),
        Stage::PilotWalk => Some("walk"),
        Stage::PilotUp => Some("up"),
        _ => None,
    };
    if let Some(phase) = pilot {
        writeln!(
            lab.events,
            "{now:.6} pilot_sample phase={phase} dt_ms={:.3} clearance_m={:.3} speed_m_s={:.3} waiting={} ready={} foot={} level={:?} commit={} busy={} photo={} eye={:?} origin={:?}",
            input.clock.delta_secs_f64() * 1000.0,
            rig.altitude_m,
            rig.motion_m_s,
            rig.waiting_for_ground,
            rig.ground_ready,
            rig.on_foot,
            input.terrain.patch_at(rig.direction).map(|key| key.level()),
            input.terrain.publication(),
            input.terrain.busy(),
            lab.in_flight.is_some(),
            rig.eye_m.to_array(),
            input.origin.0.to_array(),
        )
        .unwrap();
    }
    if let Some(path) = &lab.in_flight {
        if !input.photo.is_empty() {
            return;
        }
        if !path.is_file() {
            error!("Lab screenshot missing at {}", path.display());
            exit.write(AppExit::error());
            return;
        }
        lab.in_flight = None;
    }
    // Follows the 120 s batch deadline so a refined mid-orbit coast can finish.
    if now - lab.entered > 180.0 {
        error!("Lab stage timed out. {}", input.terrain.diagnostic());
        exit.write(AppExit::error());
        return;
    }
    let terrain = &*input.terrain;
    let trace = terrain.diagnostic();
    if lab.trace.as_ref() != Some(&trace) {
        writeln!(lab.events, "{now:.3} {trace}").unwrap();
        lab.trace = Some(trace);
        lab.stable_since = now;
    }
    if terrain.tiles() == 0
        || (lab.pilot_input().is_none()
            && rig.direction.distance_squared(lab.pose.direction) > 1e-18)
    {
        return;
    }
    let forest_timing = lab.fixture.name.starts_with("forest-")
        && (matches!(lab.stage, Stage::Moving(_))
            || (matches!(lab.stage, Stage::Start)
                && !terrain.busy()
                && !plants.0.busy()
                && !input.ground_cover.busy()));
    if forest_timing {
        let frame_ms = input.clock.delta_secs() * 1000.0;
        if matches!(lab.stage, Stage::Moving(_)) && frame_ms > 12.5 {
            writeln!(
                lab.events,
                "{now:.3} slow motion frame_ms={frame_ms:.2} terrain_commit={} terrain_busy={} vegetation_busy={} photos_requested={}",
                terrain.publication(),
                terrain.busy(),
                plants.0.busy(),
                lab.moving_photos,
            )
            .unwrap();
        }
        let history = if matches!(lab.stage, Stage::Moving(_)) {
            &mut lab.motion_ms
        } else {
            &mut lab.frame_ms
        };
        history.push(frame_ms);
        lab.opaque_cpu.record(&input.diagnostics, &OPAQUE_CPU);
        lab.opaque_gpu.record(&input.diagnostics, &OPAQUE_GPU);
    }
    if matches!(
        lab.stage,
        Stage::PilotDown | Stage::PilotWalk | Stage::PilotUp
    ) {
        lab.motion_ms.push(input.clock.delta_secs() * 1000.0);
        lab.route_frames += 1;
        if terrain.ground_at(rig.direction, 0).is_some() {
            lab.route_covered += 1;
        }
    }
    let settled = !terrain.busy()
        && !plants.0.busy()
        && !input.ground_cover.busy()
        && now - lab.stable_since > 0.45
        && (lab.pose.mode != Mode::Ground || rig.ground_ready);
    let stage = match lab.stage {
        Stage::Refining => {
            lab.photograph("refining", &rig, terrain, plants, &mut shots);
            Stage::Start
        }
        Stage::Start
            if settled
                && (!lab.fixture.name.starts_with("forest-") || lab.frame_ms.len() >= 200) =>
        {
            writeln!(
                lab.events,
                "window_px={}x{} capture_px={}x{}",
                viewport[0], viewport[1], lab.fixture.viewport[0], lab.fixture.viewport[1],
            )
            .unwrap();
            let (transform, sun, shadows) = *input.lighting;
            let (exposure, atmosphere) = *input.exposure;
            let direction = transform.back().as_dvec3();
            writeln!(
                lab.events,
                "lighting ev100={} sun={:?} elevation_deg={:.4} illuminance_lux={} ambient_brightness={} shadow_bounds_m={:?} atmosphere_mode={} aerial_range_m={} clouds_requested={}",
                exposure.ev100,
                direction.to_array(),
                direction.dot(rig.direction).clamp(-1.0, 1.0).asin().to_degrees(),
                sun.illuminance,
                input.ambient.brightness,
                if sun.shadow_maps_enabled { shadows.bounds.as_slice() } else { &[] },
                atmosphere.rendering_method as u32,
                atmosphere.aerial_view_lut_max_distance,
                input.atlas.clouds,
            ).unwrap();
            if rig.near_surface() {
                writeln!(
                    lab.events,
                    "ground cover tiles={}",
                    input.ground_cover.drawn_tiles()
                )
                .unwrap();
            }
            lab.photograph("settled", &rig, terrain, plants, &mut shots);
            Stage::AfterStart
        }
        Stage::AfterStart if std::mem::take(&mut lab.rebase) => {
            input.rebase.write(RebaseLabCamera);
            Stage::Rebased
        }
        Stage::Rebased if now - lab.entered > 0.25 => {
            lab.photograph("rebased", &rig, terrain, plants, &mut shots);
            Stage::AfterStart
        }
        Stage::AfterStart if std::mem::take(&mut lab.max_cycle) => {
            input
                .worker
                .send(Command::Pace(Speed::Max))
                .expect("start lab Max");
            Stage::Max
        }
        Stage::Max
            if input.atlas.latest.speed == Speed::Max
                && terrain.orbital_size() == Some(crate::orbital::COARSE)
                && terrain.world().unwrap().time.years() >= lab.fixture.year + 1_000_000 =>
        {
            lab.photograph("max", &rig, terrain, plants, &mut shots);
            Stage::PauseAfterMax
        }
        Stage::PauseAfterMax => {
            input
                .worker
                .send(Command::Pace(Speed::Paused))
                .expect("pause lab Max");
            Stage::Recover
        }
        Stage::Recover
            if input.atlas.latest.speed == Speed::Paused
                && settled
                && terrain
                    .orbital_size()
                    .is_some_and(|size| size >= crate::orbital::REFINED) =>
        {
            lab.photograph("paused-after-max", &rig, terrain, plants, &mut shots);
            Stage::AfterStart
        }
        Stage::AfterStart if lab.fixture.name == "world-descent" => Stage::PilotDown,
        Stage::PilotDown if rig.on_foot && !input.ground_cover.busy() => {
            lab.landing_clearance = rig.altitude_m;
            lab.photograph("landed", &rig, terrain, plants, &mut shots);
            Stage::PilotWalk
        }
        Stage::PilotDown if rig.altitude_m < 10_000.0 && !lab.descent_capture => {
            lab.descent_capture = true;
            lab.photograph("approach", &rig, terrain, plants, &mut shots);
            return;
        }
        Stage::PilotWalk if now - lab.entered >= 1.4 => {
            let distance = rig.direction.distance(lab.pose.direction) * PLANET_RADIUS_M;
            if !rig.on_foot || distance < 0.5 {
                error!("Unified navigation walk did not advance on dry terrain: {distance:.2} m");
                exit.write(AppExit::error());
                return;
            }
            writeln!(
                lab.events,
                "pilot walked {distance:.2} m at {:.2} m eye clearance",
                lab.landing_clearance
            )
            .unwrap();
            lab.photograph("walked", &rig, terrain, plants, &mut shots);
            Stage::PilotUp
        }
        Stage::PilotUp if rig.altitude_m >= 12_000_000.0 => {
            writeln!(
                lab.events,
                "pilot returned to orbit at {:.2} m clearance",
                rig.altitude_m
            )
            .unwrap();
            Stage::PilotOrbit
        }
        Stage::PilotOrbit if settled => {
            lab.photograph("departed", &rig, terrain, plants, &mut shots);
            Stage::Finish
        }
        Stage::AfterStart => {
            if lab.fixture.end.is_some() {
                lab.record_crossings(terrain);
                Stage::Moving(now)
            } else if lab.advance_season {
                let before = terrain.world().unwrap().time.elapsed_millis();
                input
                    .worker
                    .send(Command::AdvanceSeason)
                    .expect("advance lab season");
                Stage::Seasonal(before)
            } else if lab.water_update {
                let world = terrain.world().unwrap();
                let mut changed = world.clone();
                for c in Arc::make_mut(&mut changed.climate) {
                    c.lake_depth_m += 0.1;
                }
                let revisions = Revisions::of(&changed);
                let previous = terrain.revisions().unwrap();
                assert_eq!(revisions.solid, previous.solid);
                assert_eq!(revisions.appearance, previous.appearance);
                assert_ne!(revisions.water, previous.water);
                input.atlas.lab_publication = Some((Arc::new(changed), revisions));
                Stage::Appearance
            } else if lab.appearance_update {
                let mut world = terrain.world().unwrap().clone();
                for (bed, c) in world.bed_m.iter().zip(Arc::make_mut(&mut world.climate)) {
                    if *bed > 0.0 {
                        c.snow_mm += 150.0;
                        c.temperature_c = -6.0;
                    }
                }
                let revisions = Revisions::of(&world);
                assert_eq!(terrain.revisions().unwrap().water, revisions.water);
                input.atlas.lab_publication = Some((Arc::new(world), revisions));
                Stage::Appearance
            } else if let Some(layer) = lab.switch_overlay.take() {
                input.atlas.overlay = layer;
                Stage::End
            } else {
                Stage::Finish
            }
        }
        Stage::Moving(start) => {
            let fraction = ((now - start) / 8.0).clamp(0.0, 1.0);
            let progress = if lab.fixture.return_trip {
                // Hold the turnaround long enough for an independently settled cut.
                ((fraction * 2.5).min((1.0 - fraction) * 2.5)).clamp(0.0, 1.0)
            } else {
                fraction
            };
            lab.pose.direction = lab
                .fixture
                .pose
                .direction
                .lerp(lab.fixture.end.unwrap(), progress)
                .normalize();
            if let Some(end) = lab.fixture.end_clearance {
                let start_m = lab.fixture.pose.clearance;
                lab.pose.clearance = start_m * (end / start_m).powf(progress);
            }
            if let Some(end) = lab.fixture.end_heading {
                let start = lab.fixture.pose.heading;
                lab.pose.heading = start + progress * (end - start);
            }
            lab.record_crossings(terrain);
            if now - start >= 8.0 {
                Stage::End
            } else {
                if !lab.motion_photos {
                    return;
                }
                let sequence: &[(f64, &str)] = if matches!(
                    lab.fixture.name,
                    "valley-flythrough" | "forest-edge" | "forest-roundtrip"
                ) {
                    &[
                        (0.17, "moving-01"),
                        (0.33, "moving-02"),
                        (0.50, "moving-03"),
                        (0.67, "moving-04"),
                        (0.83, "moving-05"),
                    ]
                } else {
                    &[(0.48, "moving")]
                };
                if let Some(&(threshold, name)) = sequence.get(lab.moving_photos)
                    && fraction >= threshold
                {
                    lab.moving_photos += 1;
                    if matches!(lab.fixture.name, "ground-route" | "valley-walk") {
                        input.rebase.write(RebaseLabCamera);
                    }
                    lab.photograph(name, &rig, terrain, plants, &mut shots);
                }
                return;
            }
        }
        Stage::Seasonal(before)
            if settled && terrain.world().unwrap().time.elapsed_millis() > before =>
        {
            lab.photograph("seasonal", &rig, terrain, plants, &mut shots);
            Stage::AfterSeason
        }
        Stage::Appearance
            if settled
                && terrain.revisions()
                    == input.atlas.lab_publication.as_ref().map(|(_, key)| *key) =>
        {
            lab.photograph(
                if lab.water_update {
                    "water-update"
                } else {
                    "appearance"
                },
                &rig,
                terrain,
                plants,
                &mut shots,
            );
            Stage::AfterSeason
        }
        Stage::AfterSeason => {
            if let Some(layer) = lab.switch_overlay.take() {
                input.atlas.overlay = layer;
                Stage::End
            } else {
                Stage::Finish
            }
        }
        Stage::End if settled && terrain.overlay() == input.atlas.overlay => {
            lab.photograph("final", &rig, terrain, plants, &mut shots);
            Stage::Finish
        }
        Stage::Finish => {
            report(lab.fixture.name, "frame delta", "ms", &mut lab.frame_ms);
            report(
                lab.fixture.name,
                "moving frame delta",
                "ms",
                &mut lab.motion_ms,
            );
            report(lab.fixture.name, "opaque CPU", "ms", &mut lab.opaque_cpu.ms);
            report(lab.fixture.name, "opaque GPU", "ms", &mut lab.opaque_gpu.ms);
            if lab.fixture.name.starts_with("forest-") {
                println!(
                    "{}: opaque GPU sample count {}",
                    lab.fixture.name,
                    lab.opaque_gpu.ms.len()
                );
            }
            writeln!(
                lab.events,
                "route nadir coverage {}/{}",
                lab.route_covered, lab.route_frames
            )
            .unwrap();
            lab.events.flush().unwrap();
            exit.write(AppExit::Success);
            return;
        }
        _ => return,
    };
    lab.stage = stage;
    lab.entered = now;
}

/// Write the ray audit for one still: an 11 × 15 screen grid plus explicit probes.
///
/// Each row records the drawn first hit (solid or water, distance, position and
/// normal), the sampled environment at the hit direction, and — for solid hits
/// within 45 km — the canonical solid height plus the reprojection error in pixels
/// between the canonical point and the same screen ray. Water rows add the drawn
/// water kind/level and, within 45 km, the canonical basin/reach/kind/level/depth.
/// `coverage` is `sky` when the ray misses, and missing canonical fields are left
/// empty rather than filled with a sentinel. The grid is resolution-independent: it
/// samples pixel centres from the actual framebuffer, so two captures with the same
/// viewport produce the same ray set.
fn write_rays(
    path: PathBuf,
    rig: &CameraRig,
    terrain: &TerrainView,
    [width, height_px]: [u32; 2],
    probes: &[[u32; 2]],
    reference: &Landscape,
) {
    let mut out = BufWriter::new(File::create(path).expect("open ray audit"));
    writeln!(out, "pixel_x,pixel_y,coverage,distance_m,x_m,y_m,z_m,nx,ny,nz,outward_dot,bed_m,snow_mm,grounded_ice_m,canonical_radial_delta_m,canonical_reprojection_px,patch_level,draw_water_kind,draw_level_m,canonical_bed_m,canonical_solid_m,canonical_water_kind,canonical_level_m,canonical_water_depth_m,basin,reach_from,reach_to,probe_level,solid_tris,water_tris,has_water,has_cover").unwrap();
    let right = rig.forward.cross(rig.up).normalize();
    let half_height = (27.0_f64.to_radians()).tan();
    let grid = (0..11).flat_map(|row| {
        (0..15).map(move |col| {
            [
                (f64::from(col) * f64::from(width - 1) / 14.0).round(),
                (f64::from(row) * f64::from(height_px - 1) / 10.0).round(),
            ]
        })
    });
    let probes = probes
        .iter()
        .filter(|p| p[0] < width && p[1] < height_px)
        .map(|p| p.map(f64::from));
    for [px, py] in grid.chain(probes) {
        let x = (px + 0.5) / f64::from(width);
        let y = (py + 0.5) / f64::from(height_px);
        let ray = (rig.forward
            + half_height
                * (right * (2.0 * x - 1.0) * f64::from(width) / f64::from(height_px)
                    + rig.up * (1.0 - 2.0 * y)))
            .normalize();
        if let Some(hit) = terrain.hit(rig.eye_m, ray) {
            let DVec3 { x, y, z } = hit.point.position_m;
            let DVec3 {
                x: nx,
                y: ny,
                z: nz,
            } = hit.point.normal;
            let p = hit.point.position_m.normalize();
            let dot = hit.point.normal.dot(p);
            let c = sample_environment(terrain.world().unwrap(), p).unwrap().0;
            let kind = if hit.is_water { "water" } else { "solid" };
            let height =
                (!hit.is_water && hit.distance_m <= 45_000.0).then(|| reference.solid_m(p));
            let canonical = height
                .map(|height| {
                    let radius = PLANET_RADIUS_M + reference.snapshot.sea_level_m + height;
                    let point = p * radius - rig.eye_m;
                    let depth = point.dot(rig.forward);
                    let focal = f64::from(height_px) / (2.0 * half_height);
                    let dx =
                        focal * (point.dot(right) / depth - ray.dot(right) / ray.dot(rig.forward));
                    let dy = focal
                        * (point.dot(rig.up) / depth - ray.dot(rig.up) / ray.dot(rig.forward));
                    format!(
                        "{:.5},{:.5}",
                        radius - hit.point.position_m.length(),
                        dx.hypot(dy)
                    )
                })
                .unwrap_or_else(|| ",".into());
            let probe_fields = terrain.probe_patch(p).map_or_else(
                || ",,,,".into(),
                |q| {
                    format!(
                        "{},{},{},{},{}",
                        q.level,
                        q.solid_triangles,
                        q.water_triangles,
                        u8::from(q.has_water),
                        u8::from(q.has_cover)
                    )
                },
            );
            let water_fields = if hit.distance_m <= 45_000.0 || hit.is_water {
                let patch_level = terrain.patch_at(p).map_or(0, |key| key.level());
                let draw = hit.water_kind.map_or_else(
                    || ",".into(),
                    |kind| {
                        format!(
                            "{kind:?},{:.5}",
                            hit.point.position_m.length()
                                - PLANET_RADIUS_M
                                - reference.snapshot.sea_level_m
                        )
                    },
                );
                let bed = if hit.distance_m <= 45_000.0 {
                    format!(
                        "{:.5},{:.5}",
                        reference.bed_m(p),
                        height.unwrap_or_else(|| reference.solid_m(p))
                    )
                } else {
                    ",".into()
                };
                let water = reference.water_at(p).map_or_else(
                    || ",,,,,".into(),
                    |water| {
                        let basin = water.basin.map_or(String::new(), |id| id.0.to_string());
                        let reach = water
                            .reach
                            .map_or_else(|| ",".into(), |id| format!("{},{}", id.from, id.to));
                        format!(
                            "{:?},{:.5},{:.5},{basin},{reach}",
                            water.kind, water.level_m, water.depth_m
                        )
                    },
                );
                format!("{patch_level},{draw},{bed},{water}")
            } else {
                ",,,,,,,,,,".into()
            };
            writeln!(out, "{px:.2},{py:.2},{kind},{:.3},{x:.3},{y:.3},{z:.3},{nx:.5},{ny:.5},{nz:.5},{dot:.5},{:.3},{:.3},{:.3},{canonical},{water_fields},{probe_fields}",
                    hit.distance_m, c.base_bed_m, c.snow_mm, c.grounded_ice_m).unwrap();
        } else {
            writeln!(out, "{px:.2},{py:.2},sky,,,,,,,,,,,,,,,,,,,,,,,,").unwrap();
        }
    }
}
