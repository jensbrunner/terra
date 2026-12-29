//! The interactive window.

use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread::JoinHandle,
    time::Instant,
};

use glam::{DQuat, DVec3};
use wgpu::*;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{CursorGrabMode, Fullscreen, Window, WindowId},
};

use crate::{
    ear::{Around, Ear},
    film,
    gpu::Gpu,
    land::Land,
    life::{self, Life},
    pace,
    pilot::{Ground, Input, Pilot, Solid},
    render::{Prepared, Renderer, Show, View},
    shots,
    sound::Speaker,
    ui::{self, Overlay, State},
    world::{self, WorldId},
};

pub struct Options {
    pub world: WorldId,
    /// Quit after this many frames; used to smoke-test the window.
    pub frames: Option<u32>,
    pub scale: Option<f32>,
    /// Change to this seed after a second; used to smoke-test world changes.
    pub change: Option<i32>,
    /// Where the time slider stands at first, 0..1.
    pub hand: Option<f32>,
    /// Save the planet even in a scripted run.
    pub keep: bool,
    /// Press P at this frame, and start at this height in metres; for smoke tests as well.
    pub toggle: Option<u32>,
    pub height: Option<f64>,
}

/// How far north the sun stands over the equator when no season is under way, degrees.
const MILD: f64 = 12.0;

/// Sun direction for a time of day at the prime meridian, in hours, and degrees north.
fn sun_at(hours: f64, tilt: f64) -> DVec3 {
    let tilt = tilt.to_radians();
    let base = DVec3::new(tilt.cos(), 0.0, tilt.sin());
    DQuat::from_rotation_z(-(hours - 12.0) / 24.0 * std::f64::consts::TAU) * base
}

struct Session {
    window: Arc<Window>,
    gpu: Gpu,
    overlay: Overlay,
    input: egui_winit::State,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    renderer: Renderer,
    ground: Ground,
    solids: Vec<Solid>,
}

/// Below this the film is too coarse to look at, metres.
const FILM_FLOOR: f64 = 280_000.0;
/// Height at which time starts to run, and below which it stops.
const FILM_START: f64 = 2_500_000.0;
const FILM_STOP: f64 = 1_600_000.0;
/// Where watching begins.
const VANTAGE: f64 = 11_000_000.0;

/// Threads that are still writing down a land that was left.
type Leaving = Vec<JoinHandle<()>>;

/// Rivers being carved on another thread, so the world on screen can be landed on.
struct Builder {
    id: WorldId,
    ready: mpsc::Receiver<std::io::Result<(Prepared, Land)>>,
}

impl Builder {
    fn start(gpu: &Gpu, film: &film::Film, seed: i32, age: f64, leaving: Leaving) -> Self {
        let id = WorldId {
            seed,
            age_myr: age as u32,
            size: film::SIZE,
        };
        let (send, ready) = mpsc::channel();
        let exposure = film.expose(gpu);
        let gpu = gpu.clone();
        std::thread::spawn(move || {
            // It may be the land just left that is asked for again.
            for thread in leaving {
                let _ = thread.join();
            }
            // Somebody waits for this, but the picture must stay smooth.
            let cores = std::thread::available_parallelism().map_or(4, usize::from);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads((cores - cores / 6).max(1))
                .build()
                .expect("start builder threads");
            let made = pool.install(|| {
                let (land, bake) = match world::known(id) {
                    Some(known) => known,
                    None => world::carve(&gpu, id, exposure)?,
                };
                Ok((Prepared::new(&gpu, bake), land))
            });
            // Nobody listens once the window has closed.
            let _ = send.send(made);
        });
        Self { id, ready }
    }
}

/// Years that pass over the land before its maps are drawn up again.
const DUE: f64 = 400.0;

/// The land one stands on, growing older on threads of its own.
struct Ages {
    ask: mpsc::Sender<Vec<[f64; 2]>>,
    ready: mpsc::Receiver<Prepared>,
    thread: JoinHandle<()>,
    busy: bool,
    /// Degrees of cold and years, not yet lived through.
    owed: Vec<[f64; 2]>,
}

impl Ages {
    /// With `keep`, a land that has changed is written down when it is left.
    fn start(gpu: &Gpu, mut land: Land, id: WorldId, keep: bool) -> Self {
        let (ask, asked) = mpsc::channel::<Vec<[f64; 2]>>();
        let (send, ready) = mpsc::channel();
        let gpu = gpu.clone();
        let thread = std::thread::spawn(move || {
            let cores = std::thread::available_parallelism().map_or(4, usize::from);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads((cores / 2).max(1))
                .build()
                .expect("start threads for the ice");
            let mut changed = false;
            // Ends when the land is left and nobody asks any more.
            for spans in asked {
                let world = pool.install(|| {
                    for [chill, years] in spans {
                        land.live(chill as f32, years as f32);
                    }
                    Prepared::new(&gpu, land.maps())
                });
                changed = true;
                if send.send(world).is_err() {
                    break;
                }
            }
            if changed
                && keep
                && let Err(error) = world::keep(id, &mut land)
            {
                eprintln!("the changed land was not saved: {error}");
            }
        });
        Self {
            ask,
            ready,
            thread,
            busy: false,
            owed: Vec::new(),
        }
    }

    /// Stop, and hand over the thread that may still be writing.
    fn leave(self) -> JoinHandle<()> {
        self.thread
    }

    /// Note that time has passed, and return the land as it has become, if that is known.
    fn pass(&mut self, chill: f64, years: f64) -> Option<Prepared> {
        match self.owed.last_mut() {
            Some(span) if span[1] < 2000.0 => {
                span[0] = (span[0] * span[1] + chill * years) / (span[1] + years).max(1e-9);
                span[1] += years;
            }
            _ => self.owed.push([chill, years]),
        }
        let world = self.ready.try_recv().ok();
        if world.is_some() {
            self.busy = false;
        }
        if !self.busy && self.owed.iter().map(|s| s[1]).sum::<f64>() > DUE {
            self.busy = self.ask.send(std::mem::take(&mut self.owed)).is_ok();
        }
        world
    }
}

/// What the renderer shows and what it could show.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The film, moving or still.
    Film,
    /// The film, while tiles of the carved world come in.
    Arriving,
    /// The carved world.
    Land,
    /// The film, because this moment could not be carved.
    Lost,
}

struct App {
    options: Options,
    life: Life,
    /// Whether the planet has grown up and can be seen.
    begun: bool,
    stage: Stage,
    /// Million years since the planet was first seen.
    now: f64,
    /// The time on screen. It stays behind while land is too slow to be drawn anew.
    scene: f64,
    /// Seconds since continents last moved.
    still: f64,
    /// Seconds since the carved world appeared.
    landed: f64,
    /// Rising to where the whole planet can be watched.
    rising: bool,
    session: Option<Session>,
    pilot: Pilot,
    keys: Vec<KeyCode>,
    look: [f64; 2],
    captured: bool,
    hours: f64,
    /// Share of the year gone by, and where that has brought the sun, degrees north.
    season: f64,
    tilt: f64,
    /// What the year does to snow and leaves, see `Show::year`.
    year: [f64; 2],
    /// Share of an ice age gone by, and the degrees it takes away.
    ice_age: f64,
    chill: f64,
    /// Years the last frame took.
    aged: f64,
    /// Seconds the wind has blown.
    wind: f64,
    /// How far the sky has turned while time rushed, radians.
    swirl: f64,
    state: State,
    builder: Option<Builder>,
    ages: Option<Ages>,
    leaving: Leaving,
    started: Instant,
    last: Instant,
    frame: u32,
    /// Frames since the picture last jumped.
    fresh: u32,
    slow: Vec<f32>,
    ear: Ear,
    speaker: Speaker,
}

pub fn run(options: Options) {
    let site = DVec3::new(0.7, 0.5, 0.35).normalize();
    let events = EventLoop::new().expect("create event loop");
    events.set_control_flow(ControlFlow::Poll);
    let hours = 12.0 - site.y.atan2(site.x) / std::f64::consts::TAU * 24.0 - 3.0;
    let now = Instant::now();
    let world = options.world;
    let mut state = State::new(world.seed);
    if let Some(hand) = options.hand {
        state.pace.hand = hand.clamp(0.0, 1.0);
    }
    // A scripted run makes no noise and leaves no trace.
    let scripted = options.frames.is_some();
    state.muted = scripted;
    let height = options.height.unwrap_or(VANTAGE);
    let mut app = App {
        life: Life::open(world.seed, !scripted || options.keep),
        options,
        begun: false,
        stage: Stage::Film,
        now: 0.0,
        scene: 0.0,
        still: 0.0,
        landed: 0.0,
        rising: false,
        session: None,
        pilot: Pilot::new(site, height, 0.0, -89.0),
        keys: Vec::new(),
        look: [0.0; 2],
        captured: false,
        hours,
        season: (MILD / 23.4).asin() / std::f64::consts::TAU,
        tilt: MILD,
        year: [0.0; 2],
        ice_age: 0.0,
        chill: 0.0,
        aged: 0.0,
        wind: 0.0,
        swirl: 0.0,
        state,
        builder: None,
        ages: None,
        leaving: Vec::new(),
        started: now,
        last: now,
        frame: 0,
        fresh: 0,
        slow: Vec::new(),
        ear: Ear::default(),
        speaker: Speaker::new(),
    };
    events.run_app(&mut app).expect("run event loop");
    app.leave_land();
    for thread in app.leaving.drain(..) {
        let _ = thread.join();
    }
}

impl App {
    /// Stop letting the land grow older; it is written down if it has changed.
    fn leave_land(&mut self) {
        if let Some(ages) = self.ages.take() {
            self.leaving.push(ages.leave());
        }
    }

    fn held(&self, key: KeyCode) -> f64 {
        f64::from(u8::from(self.keys.contains(&key)))
    }

    fn capture(&mut self, on: bool) {
        let Some(session) = &self.session else { return };
        if on {
            let _ = session
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| session.window.set_cursor_grab(CursorGrabMode::Confined));
        } else {
            let _ = session.window.set_cursor_grab(CursorGrabMode::None);
        }
        session.window.set_cursor_visible(!on);
        self.captured = on;
    }

    fn press(&mut self, events: &ActiveEventLoop, key: KeyCode) {
        match key {
            KeyCode::Escape if self.captured => self.capture(false),
            KeyCode::Escape => events.exit(),
            KeyCode::Tab => {
                self.state.open = !self.state.open;
                if self.state.open {
                    self.capture(false);
                }
            }
            KeyCode::KeyN => self.state.muted = !self.state.muted,
            KeyCode::KeyP => self.state.pace.toggle(),
            KeyCode::KeyM => self.state.plates = !self.state.plates,
            KeyCode::F11 => {
                if let Some(session) = &self.session {
                    let next = match session.window.fullscreen() {
                        Some(_) => None,
                        None => Some(Fullscreen::Borderless(None)),
                    };
                    session.window.set_fullscreen(next);
                }
            }
            KeyCode::F5 => {
                if let Some(session) = &mut self.session {
                    session.renderer.reload_shaders(&session.gpu);
                }
            }
            KeyCode::F12 => self.photograph(),
            _ => {}
        }
    }

    fn view(&self, delta: f32) -> View {
        let ground = self.session.as_ref().expect("session").ground;
        let height = self.session.as_ref().expect("session").config.height as f32;
        View {
            camera: self.pilot.camera(),
            sun: sun_at(self.hours, self.tilt),
            time: self.started.elapsed().as_secs_f64(),
            delta,
            wind: self.wind,
            clearance: self.pilot.clearance(ground),
            snap: self.fresh < 2,
            cut: self.fresh == 0,
            // Shade about 1440 lines and let temporal upscaling fill the rest.
            scale: self.options.scale.unwrap_or((1440.0 / height).min(1.0)),
            show: self.show(),
        }
    }

    fn show(&self) -> Show {
        let mut show = Show {
            swirl: self.swirl as f32,
            ..Show::FILM
        };
        if self.stage == Stage::Land {
            // Clouds gather again once time has slowed down.
            let calm = (self.landed / 2.5).min(1.0) as f32;
            show = Show::LAND;
            show.cloud = Show::FILM.cloud
                + (show.cloud - Show::FILM.cloud) * calm * calm * (3.0 - 2.0 * calm);
        }
        // Seen from close up, the lines would only hide the land.
        let far = ((self.pilot.altitude() - 0.5e6) / 1.5e6).clamp(0.0, 1.0) as f32;
        show.plates = self.state.plates_shown * far;
        show.year = self.state.year;
        show
    }

    /// Watch another planet: from where it was left, or new.
    fn change_planet(&mut self, seed: i32) {
        self.life = Life::open(seed, self.options.frames.is_none() || self.options.keep);
        self.begun = false;
        self.now = 0.0;
        self.scene = 0.0;
        self.stage = Stage::Film;
        self.builder = None;
        self.rising = self.pilot.altitude() < FILM_START;
        self.state.seed = seed;
        self.state.draft = seed;
        if !pace::moves_land(self.state.pace.hand) {
            self.state.pace.toggle();
        }
        if let Some(session) = &mut self.session {
            session.renderer.film.rewind();
        }
    }

    /// Move the sun and the clouds as fast as time runs, but never so fast that they flicker.
    fn pass_days(&mut self, dt: f64) {
        let hand = self.state.pace.hand;
        let rate = pace::rate(hand);
        self.wind += pace::wind(hand) * dt;
        if pace::moves_land(hand) {
            // One storm for a hundred million years would look frozen.
            self.swirl = (self.swirl + dt * 0.05).rem_euclid(std::f64::consts::TAU);
        }
        let days = pace::sun_moves(hand);
        self.hours += rate * days * dt / 3600.0;
        let up = self.pilot.position.normalize();
        let zone = up.y.atan2(up.x) / std::f64::consts::TAU * 24.0;
        // Once days would flicker it stays a clear morning wherever one looks.
        let off = (9.5 - self.hours - zone + 12.0).rem_euclid(24.0) - 12.0;
        self.hours += off * (1.0 - days) * (1.0 - (-1.5 * dt).exp());
        let seasons = pace::seasons_move(hand);
        self.season = (self.season + rate * seasons * dt / pace::YEAR).rem_euclid(1.0);
        let tilt = 23.4 * (self.season * std::f64::consts::TAU).sin();
        let goal = MILD + (tilt - MILD) * seasons;
        let soon = 1.0 - (-6.0 * dt).exp();
        self.tilt += (goal - self.tilt) * soon;
        for (now, goal) in self.year.iter_mut().zip(pace::year(self.season)) {
            *now += (goal * seasons - *now) * soon;
        }
        let ages = pace::ice_ages(hand);
        self.aged = rate * ages * dt / pace::YEAR;
        self.ice_age =
            (self.ice_age + rate * ages * dt / pace::YEAR / pace::ICE_AGE).rem_euclid(1.0);
        let soon = 1.0 - (-2.0 * dt).exp();
        self.chill += (pace::chill(self.ice_age) * ages - self.chill) * soon;
        self.state.year = [self.year[0], self.year[1], self.chill].map(|v| v as f32);
    }

    /// Let millions of years pass, or carve and enter the world at which they slowed down.
    fn pass_time(&mut self, dt: f64) {
        if let Some(seed) = self.state.wanted.take() {
            self.change_planet(seed);
        }
        self.pass_days(dt);
        self.landed += dt;
        self.state.growing = None;
        if !self.begun {
            let Some(at) = self.life.begun() else {
                self.state.growing = Some(self.life.grown());
                return;
            };
            self.begun = true;
            if self.pilot.altitude() > FILM_START
                && let Some(moment) = self.life.moment((at / life::EVERY) as i64)
            {
                let side = life::land_side(&moment);
                self.pilot = Pilot::new(side, self.pilot.altitude(), 0.0, -89.0);
                self.hours = 9.5 - side.y.atan2(side.x) / std::f64::consts::TAU * 24.0;
                self.fresh = 0;
            }
            self.now = at;
            self.scene = at;
        }
        let altitude = self.pilot.altitude();
        let deep = pace::moves_land(self.state.pace.hand);
        if deep && !self.rising && altitude < FILM_STOP {
            if self.stage == Stage::Film {
                // Flying down is asking for this moment.
                self.state.pace.toggle();
            } else {
                self.rising = true;
            }
        }
        if self.rising {
            self.pilot.rise(FILM_START * 2.2, dt);
            if self.pilot.altitude() > FILM_START * 1.6 {
                self.rising = false;
            }
        }
        let deep = pace::moves_land(self.state.pace.hand);
        if !(deep && self.rising) {
            let next = self.now + pace::deep(self.state.pace.hand) * dt;
            self.now = next.min(self.life.latest()).max(self.now);
        }
        if deep && (!self.rising || self.pilot.altitude() > FILM_FLOOR * 1.5) {
            self.scene = self.now;
            self.still = 0.0;
            self.stage = Stage::Film;
            self.builder = None;
        } else {
            self.still += dt;
        }
        self.life.watch(self.scene);
        let Some(session) = &mut self.session else {
            return;
        };
        if self.stage == Stage::Film && self.still > 0.35 && self.builder.is_none() {
            // Whole millions of years only: that is how carved worlds are named.
            self.scene = self.scene.round().min(self.life.latest());
            if session
                .renderer
                .film
                .show(&session.gpu, &self.life, self.scene, None)
                .is_some()
            {
                self.builder = Some(Builder::start(
                    &session.gpu,
                    &session.renderer.film,
                    self.life.seed,
                    self.scene,
                    std::mem::take(&mut self.leaving),
                ));
            }
        }
        if let Some(builder) = &self.builder {
            let problem = match builder.ready.try_recv() {
                Ok(Ok((world, land))) => {
                    session.renderer.settle_on(&session.gpu, world);
                    // The ice age goes on where this land left it; a new one is mild.
                    self.ice_age = (land.years / pace::ICE_AGE).rem_euclid(1.0);
                    self.chill = pace::chill(self.ice_age) * pace::ice_ages(self.state.pace.hand);
                    let keep = self.options.frames.is_none() || self.options.keep;
                    let ages = Ages::start(&session.gpu, land, builder.id, keep);
                    if let Some(old) = self.ages.replace(ages) {
                        self.leaving.push(old.leave());
                    }
                    // Its weather belongs to this land.
                    self.swirl = 0.0;
                    self.stage = Stage::Arriving;
                    self.builder = None;
                    None
                }
                Ok(Err(error)) => Some(format!("This moment cannot be visited: {error}")),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(String::from("This moment cannot be visited."))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if problem.is_some() {
                self.state.problem = problem;
                self.stage = Stage::Lost;
                self.builder = None;
            }
        }
        if self.stage == Stage::Film
            && let Some(ages) = self.ages.take()
        {
            self.leaving.push(ages.leave());
        }
        if let Some(ages) = &mut self.ages
            && let Some(world) = ages.pass(self.chill, self.aged)
        {
            session.renderer.renew(&session.gpu, world);
        }
        self.state.carving = self.builder.is_some() || self.stage == Stage::Arriving;
    }

    fn photograph(&mut self) {
        let view = self.view(0.0);
        if let Some(session) = &mut self.session {
            let size = [session.config.width, session.config.height];
            let seconds = std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .map_or(0, |t| t.as_secs());
            let path = format!("build/photos/{seconds}.png");
            shots::photograph(
                &session.gpu,
                &mut session.renderer,
                size,
                &view,
                32,
                Path::new(&path),
            );
            println!("saved {path}");
        }
    }

    fn draw(&mut self, events: &ActiveEventLoop) {
        let now = Instant::now();
        let real = (now - self.last).as_secs_f64();
        self.last = now;
        // A long stall should not fling the camera.
        let dt = real.min(0.05);
        self.slow.push(real as f32 * 1e3);
        let sun = self.held(KeyCode::BracketRight) - self.held(KeyCode::BracketLeft);
        self.hours += sun * dt * 1.5;
        let faster = self.held(KeyCode::Period) - self.held(KeyCode::Comma);
        if faster != 0.0 {
            self.state
                .pace
                .set(self.state.pace.hand + (faster * dt * 0.25) as f32);
        }
        let input = Input {
            thrust: DVec3::new(
                self.held(KeyCode::KeyD) - self.held(KeyCode::KeyA),
                self.held(KeyCode::KeyE).max(self.held(KeyCode::Space)) - self.held(KeyCode::KeyQ),
                self.held(KeyCode::KeyW) - self.held(KeyCode::KeyS),
            ),
            fast: self.keys.contains(&KeyCode::ShiftLeft),
            slow: self.keys.contains(&KeyCode::ControlLeft),
            look: std::mem::take(&mut self.look),
        };
        let Some(session) = &mut self.session else {
            return;
        };
        let spots = self.ear.spots(self.pilot.position);
        let answers = session
            .renderer
            .ground(&session.gpu, self.pilot.position.normalize(), spots);
        for (ground, soundings) in answers {
            session.ground = ground;
            self.ear.hear(soundings);
        }
        if input.thrust != DVec3::ZERO {
            self.state.hint = (self.state.hint - dt as f32 * 0.5).max(0.0);
        }
        if let Some(solids) = session.renderer.solids(&session.gpu, self.pilot.position) {
            session.solids = solids;
        }
        self.pilot
            .update(input, session.ground, &session.solids, dt);
        if self.stage != Stage::Land {
            self.pilot.keep_above(FILM_FLOOR);
        }
        if self.frame == 120
            && let Some(seed) = self.options.change
        {
            self.state.wanted = Some(seed);
        }
        if self.options.toggle == Some(self.frame) {
            self.state.pace.toggle();
        }
        self.pass_time(dt);
        let shown = f32::from(u8::from(self.state.plates));
        self.state.plates_shown += (shown - self.state.plates_shown) * (dt as f32 * 6.0).min(1.0);
        let view = self.view(dt as f32);
        let Some(session) = &mut self.session else {
            return;
        };
        match self.stage {
            Stage::Land => {
                session
                    .renderer
                    .stream(&session.gpu, &view.camera, view.clearance, 10);
            }
            Stage::Arriving => {
                let left = session
                    .renderer
                    .stream(&session.gpu, &view.camera, view.clearance, 24);
                if left == 0 && !session.renderer.tiles.planet.leaves.is_empty() {
                    self.stage = Stage::Land;
                    self.landed = 0.0;
                    println!(
                        "arrived in year {:.0} million in frame {}",
                        self.scene, self.frame
                    );
                }
            }
            Stage::Film | Stage::Lost => {}
        }
        // The film also feeds the plate overlay and the facts of a world one stands on.
        {
            // Once it holds still, the far side is painted as well and then left alone.
            let turning = self.still < 0.35;
            let eye = turning.then(|| (self.pilot.position, view.camera.altitude()));
            if let Some(facts) =
                session
                    .renderer
                    .film
                    .show(&session.gpu, &self.life, self.scene, eye)
            {
                self.state.facts = facts;
            }
        }
        let texture = match session.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(t) | CurrentSurfaceTexture::Suboptimal(t) => t,
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost => {
                session
                    .surface
                    .configure(&session.gpu.device, &session.config);
                return;
            }
            _ => return,
        };
        let up = self.pilot.position.normalize();
        self.state.place =
            (self.stage == Stage::Land).then(|| ui::place(&session.renderer.tiles.planet.bake, up));
        self.state.elapsed = self.now;
        let points = session.input.egui_ctx().pixels_per_point();
        self.state.arrows = arrows(
            &view,
            &self.state.facts,
            [
                session.config.width as f32 / points,
                session.config.height as f32 / points,
            ],
        );
        let around = Around {
            camera: &view.camera,
            clearance: view.clearance,
            sun: view.sun,
            land: (self.stage == Stage::Land).then_some(&session.renderer.tiles.planet.bake),
            volume: if self.state.muted {
                0.0
            } else {
                self.state.volume
            },
        };
        self.speaker.play(self.ear.listen(&around, dt), dt);
        self.state.clearance = view.clearance;
        let zone = up.y.atan2(up.x) / std::f64::consts::TAU * 24.0;
        let before = (self.hours + zone).rem_euclid(24.0);
        self.state.local_hours = before;
        let target = texture.texture.create_view(&Default::default());
        let size = [session.config.width, session.config.height];
        session.renderer.render(&session.gpu, &target, size, &view);
        let raw = session.input.take_egui_input(&session.window);
        let output = session
            .overlay
            .draw(&session.gpu, &target, size, raw, &mut self.state);
        if !self.captured {
            session
                .input
                .handle_platform_output(&session.window, output);
        }
        self.hours += self.state.local_hours - before;
        session.window.pre_present_notify();
        session.gpu.queue.present(texture);
        self.frame += 1;
        self.fresh += 1;
        if self.slow.len() >= 60 {
            let mut times = std::mem::take(&mut self.slow);
            times.sort_by(f32::total_cmp);
            let clearance = view.clearance;
            let height = if clearance > 10_000.0 {
                format!("{:.0} km", clearance / 1000.0)
            } else {
                format!("{clearance:.0} m")
            };
            session.window.set_title(&format!(
                "Terra · planet {} · {:.0} million years · {height} up · {:.0} fps",
                self.state.seed,
                self.now,
                1000.0 / times[30]
            ));
            if self.options.frames.is_some() {
                println!(
                    "frame {}: median {:.1} ms, worst {:.1} ms, {} tiles, {height} up, year {:.1} million",
                    self.frame, times[30], times[59], session.renderer.stats.leaves, self.now
                );
            }
        }
        if self.options.frames.is_some_and(|limit| self.frame >= limit) {
            events.exit();
        }
    }
}

/// Arrows on screen for where plates head, in interface points.
fn arrows(view: &View, facts: &film::Facts, size: [f32; 2]) -> Vec<ui::Arrow> {
    if view.show.plates < 0.05 {
        return Vec::new();
    }
    let clip = view.camera.clip_from_view(size[0] / size[1]);
    let eye = view.camera.position;
    let up = eye.normalize();
    let edge = terra_core::PLANET_RADIUS_M / eye.length();
    let place = |d: glam::Vec3| {
        let d = d.as_dvec3();
        if d.dot(up) < edge + 0.06 {
            return None;
        }
        let p = clip
            * (d * terra_core::PLANET_RADIUS_M - eye)
                .as_vec3()
                .extend(1.0);
        (p.w > 0.0).then(|| {
            [
                (p.x / p.w * 0.5 + 0.5) * size[0],
                (0.5 - p.y / p.w * 0.5) * size[1],
            ]
        })
    };
    facts
        .shells
        .iter()
        .filter(|s| s.area > 0.012)
        .filter_map(|shell| {
            let (from, to, speed) = film::arrow(shell);
            Some(ui::Arrow {
                from: place(from)?,
                to: place(to)?,
                speed,
                ink: view.show.plates,
            })
        })
        .collect()
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.session.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Terra")
            .with_inner_size(LogicalSize::new(1600.0, 900.0))
            .with_maximized(self.options.frames.is_none());
        let window = Arc::new(events.create_window(attributes).expect("create window"));
        let instance = crate::gpu::instance();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("create surface");
        let gpu = Gpu::new(&instance, Some(&surface));
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
            .expect("surface support");
        let formats = surface.get_capabilities(&gpu.adapter).formats;
        config.format = formats
            .iter()
            .copied()
            .find(TextureFormat::is_srgb)
            .unwrap_or(config.format);
        config.present_mode = PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 2;
        surface.configure(&gpu.device, &config);
        let renderer = Renderer::new(&gpu, config.format);
        let overlay = Overlay::new(&gpu, config.format);
        let input = egui_winit::State::new(
            overlay.context.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        let direction = self.pilot.position.normalize();
        self.session = Some(Session {
            window,
            gpu,
            overlay,
            input,
            surface,
            config,
            renderer,
            solids: Vec::new(),
            ground: Ground {
                at: direction,
                height: 0.0,
                slope: DVec3::ZERO,
            },
        });
        self.last = Instant::now();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        // The panel hears the mouse unless it steers the camera, and keys only while a number is
        // being typed. It never hides the release of a key, or that key would stay held.
        let ours = match &event {
            WindowEvent::KeyboardInput { event, .. } => {
                event.state == ElementState::Released
                    || event.physical_key == PhysicalKey::Code(KeyCode::Tab)
                    || !self
                        .session
                        .as_ref()
                        .is_some_and(|s| s.overlay.context.text_edit_focused())
            }
            _ => false,
        };
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && event.state == ElementState::Released
            && let PhysicalKey::Code(key) = event.physical_key
        {
            self.keys.retain(|k| *k != key);
        }
        if let Some(session) = &mut self.session
            && !self.captured
            && !ours
            && session
                .input
                .on_window_event(&session.window, &event)
                .consumed
        {
            return;
        }
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) => {
                if let Some(session) = &mut self.session
                    && size.width > 0
                    && size.height > 0
                {
                    session.config.width = size.width;
                    session.config.height = size.height;
                    session
                        .surface
                        .configure(&session.gpu.device, &session.config);
                }
            }
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.capture(false);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    match event.state {
                        ElementState::Pressed if !event.repeat => {
                            self.keys.push(key);
                            self.press(events, key);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left | MouseButton::Right,
                ..
            } => self.capture(!self.captured),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    MouseScrollDelta::PixelDelta(p) => p.y / 60.0,
                };
                self.pilot.throttle = (self.pilot.throttle * 1.2_f64.powf(lines)).clamp(0.05, 20.0);
            }
            WindowEvent::RedrawRequested => self.draw(events),
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event
            && self.captured
        {
            self.look[0] += delta.0 * 0.0016;
            self.look[1] -= delta.1 * 0.0016;
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(session) = &self.session {
            session.window.request_redraw();
        }
    }
}
