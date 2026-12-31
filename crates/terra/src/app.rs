//! The interactive window.

use std::{path::Path, sync::Arc, time::Instant};

use glam::DVec3;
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
    clock::Clock,
    ear::{Around, Ear},
    journey::{Journey, Travel},
    pace,
    pilot::{Input, Pilot},
    sound::Speaker,
    ui::{self, Overlay, State},
};
use terra_render::{
    Renderer, Show, View,
    gpu::Gpu,
    painter, photo,
    probe::{Ground, Solid},
};
use terra_world::{
    life::{self, Life},
    region::Region,
    store::LandId,
};

pub struct Options {
    pub world: LandId,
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
    /// Country worn down by water, to stand over at first: a trial.
    pub region: Option<Region>,
}

impl Options {
    /// Whether what happens to planets is written down: a scripted run leaves no trace.
    fn keeps(&self) -> bool {
        self.frames.is_none() || self.keep
    }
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

/// Below this the globe is too coarse to look at, metres.
const WATCH_FLOOR: f64 = 280_000.0;
/// Height at which time starts to run, and below which it stops.
const WATCH_START: f64 = 2_500_000.0;
const WATCH_STOP: f64 = 1_600_000.0;
/// Where watching begins.
const VANTAGE: f64 = 11_000_000.0;
/// How high above the sea a region is first seen from.
const ABOVE_REGION: f64 = 5_000.0;

struct App {
    options: Options,
    life: Life,
    /// Whether the planet has grown up and can be seen.
    begun: bool,
    /// Set down over the region it was started with.
    brought: bool,
    travel: Travel,
    clock: Clock,
    /// The time on screen. It stays behind while land is too slow to be drawn anew.
    scene: f64,
    /// Seconds since continents last moved.
    still: f64,
    /// Rising to where the whole planet can be watched.
    rising: bool,
    session: Option<Session>,
    pilot: Pilot,
    keys: Vec<KeyCode>,
    look: [f64; 2],
    captured: bool,
    state: State,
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
    terra_world::meander::prepare();
    let site =
        (options.region.as_ref()).map_or(DVec3::new(0.7, 0.5, 0.35).normalize(), |r| r.center);
    let events = EventLoop::new().expect("create event loop");
    events.set_control_flow(ControlFlow::Poll);
    let hours = 12.0 - site.y.atan2(site.x) / std::f64::consts::TAU * 24.0 - 3.0;
    let now = Instant::now();
    let world = options.world;
    let mut state = State::new(world.seed);
    if let Some(hand) = options.hand {
        state.pace.hand = hand.clamp(0.0, 1.0);
    } else if options.region.is_some() {
        state.pace.hand = 0.0;
    }
    // A scripted run makes no noise and leaves no trace.
    let scripted = options.frames.is_some();
    state.muted = scripted;
    let height = match options.region {
        Some(_) => WATCH_FLOOR,
        None => options.height.unwrap_or(VANTAGE),
    };
    let mut app = App {
        life: Life::open(world.seed, options.keeps()),
        options,
        begun: false,
        brought: false,
        travel: Travel::default(),
        clock: Clock::new(hours),
        scene: 0.0,
        still: 0.0,
        rising: false,
        session: None,
        pilot: Pilot::new(site, height, 0.0, -89.0),
        keys: Vec::new(),
        look: [0.0; 2],
        captured: false,
        state,
        started: now,
        last: now,
        frame: 0,
        fresh: 0,
        slow: Vec::new(),
        ear: Ear::default(),
        speaker: Speaker::new(),
    };
    events.run_app(&mut app).expect("run event loop");
    app.travel.end();
}

impl App {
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
            sun: self.clock.sun(),
            time: self.started.elapsed().as_secs_f64(),
            delta,
            wind: self.clock.wind,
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
            swirl: self.clock.swirl as f32,
            ..Show::GLOBE
        };
        if let Journey::Landed { since, .. } = self.travel.at {
            // Clouds gather again once time has slowed down.
            let calm = (since / 2.5).min(1.0) as f32;
            show = Show::LAND;
            show.cloud = Show::GLOBE.cloud
                + (show.cloud - Show::GLOBE.cloud) * calm * calm * (3.0 - 2.0 * calm);
        }
        // Seen from close up, the lines would only hide the land.
        let far = ((self.pilot.altitude() - 0.5e6) / 1.5e6).clamp(0.0, 1.0) as f32;
        show.plates = self.state.plates_shown * far;
        show.year = self.state.year;
        show
    }

    /// Watch another planet: from where it was left, or new.
    fn change_planet(&mut self, seed: i32) {
        self.life = Life::open(seed, self.options.keeps());
        self.begun = false;
        self.clock.now = 0.0;
        self.scene = 0.0;
        self.travel.watch();
        self.rising = self.pilot.altitude() < WATCH_START;
        self.state.seed = seed;
        self.state.draft = seed;
        if !pace::moves_land(self.state.pace.hand) {
            self.state.pace.toggle();
        }
        if let Some(session) = &mut self.session {
            session.renderer.painter.rewind();
        }
    }

    /// Let millions of years pass, or carve and enter the world at which they slowed down.
    fn pass_time(&mut self, dt: f64) {
        if let Some(seed) = self.state.wanted.take() {
            self.change_planet(seed);
        }
        let hand = self.state.pace.hand;
        let altitude = self.pilot.altitude();
        self.clock
            .pass(hand, self.pilot.position.normalize(), altitude, dt);
        self.state.year = self.clock.year();
        self.state.growing = None;
        if !self.begun {
            let Some(at) = self.life.begun() else {
                self.state.growing = Some(self.life.grown());
                return;
            };
            let at = match &self.options.region {
                Some(_) => f64::from(self.options.world.age_myr),
                None => at,
            };
            self.begun = true;
            if self.pilot.altitude() > WATCH_START
                && let Some(moment) = self.life.moment((at / life::EVERY) as i64)
            {
                let side = life::land_side(&moment);
                self.pilot = Pilot::new(side, self.pilot.altitude(), 0.0, -89.0);
                self.clock.hours = 9.5 - side.y.atan2(side.x) / std::f64::consts::TAU * 24.0;
                self.fresh = 0;
            }
            self.clock.now = at;
            self.scene = at;
        }
        let altitude = self.pilot.altitude();
        let deep = pace::moves_land(self.state.pace.hand);
        if deep && !self.rising && altitude < WATCH_STOP {
            if matches!(self.travel.at, Journey::Watching | Journey::Carving(_)) {
                // Flying down is asking for this moment.
                self.state.pace.toggle();
            } else {
                self.rising = true;
            }
        }
        if self.rising {
            self.pilot.rise(WATCH_START * 2.2, dt);
            if self.pilot.altitude() > WATCH_START * 1.6 {
                self.rising = false;
            }
        }
        let deep = pace::moves_land(self.state.pace.hand);
        if !(deep && self.rising) {
            self.clock
                .drift(self.state.pace.hand, self.life.latest(), dt);
        }
        if deep && (!self.rising || self.pilot.altitude() > WATCH_FLOOR * 1.5) {
            self.scene = self.clock.now;
            self.still = 0.0;
            self.travel.watch();
        } else {
            self.still += dt;
        }
        self.life.watch(self.scene);
        let Some(session) = &mut self.session else {
            return;
        };
        if matches!(self.travel.at, Journey::Watching) && self.still > 0.35 {
            // Whole millions of years only: that is how carved worlds are named.
            self.scene = self.scene.round().min(self.life.latest());
            if session
                .renderer
                .painter
                .show(&session.gpu, &self.life, self.scene, None)
                .is_some()
            {
                self.travel
                    .carve(&session.gpu, &session.renderer, self.life.seed, self.scene);
            }
        }
        match self.travel.found(&session.gpu, self.options.keeps()) {
            Some(Ok(found)) => {
                // A region belongs to the moment it was made for.
                if let Some(region) = &self.options.region {
                    let same = self.life.seed == self.options.world.seed
                        && self.scene as u32 == self.options.world.age_myr;
                    session.renderer.lay(&session.gpu, same.then_some(region));
                }
                session.renderer.settle_on(&session.gpu, found.world);
                self.clock.take_up(found.years, self.state.pace.hand);
            }
            Some(Err(problem)) => self.state.problem = Some(problem),
            None => {}
        }
        if let Some(world) = self.travel.pass(dt, self.clock.chill, self.clock.aged) {
            session.renderer.renew(&session.gpu, world);
        }
        if self.travel.landed() {
            let years = pace::rate(self.state.pace.hand) * dt / pace::YEAR;
            session.renderer.tiles.tree.blow(years, dt);
        }
        self.state.carving = self.travel.expecting();
    }

    fn photograph(&mut self) {
        let view = self.view(0.0);
        if let Some(session) = &mut self.session {
            let size = [session.config.width, session.config.height];
            let seconds = std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .map_or(0, |t| t.as_secs());
            let path = format!("build/photos/{seconds}.png");
            photo::photograph(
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

    /// One frame: move, let time pass, then show and sound what is there.
    fn draw(&mut self, events: &ActiveEventLoop) {
        let now = Instant::now();
        let real = (now - self.last).as_secs_f64();
        self.last = now;
        self.slow.push(real as f32 * 1e3);
        // A long stall should not fling the camera.
        let dt = real.min(0.05);
        self.steer(dt);
        if self.session.is_none() {
            return;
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
        self.stream(&view);
        if !self.show_frame(&view, dt) {
            return;
        }
        self.frame += 1;
        self.fresh += 1;
        self.report(view.clearance);
        if self.options.frames.is_some_and(|limit| self.frame >= limit) {
            events.exit();
        }
    }

    /// Keys and mouse into motion.
    fn steer(&mut self, dt: f64) {
        let sun = self.held(KeyCode::BracketRight) - self.held(KeyCode::BracketLeft);
        self.clock.hours += sun * dt * 1.5;
        let faster = self.held(KeyCode::Period) - self.held(KeyCode::Comma);
        if faster != 0.0 {
            self.state
                .pace
                .set(self.state.pace.hand + (faster * dt * 0.25) as f32);
        }
        let input = Input {
            thrust: DVec3::new(
                self.held(KeyCode::KeyD) - self.held(KeyCode::KeyA),
                self.held(KeyCode::Space),
                self.held(KeyCode::KeyW) - self.held(KeyCode::KeyS),
            ),
            lift: self.held(KeyCode::KeyE) - self.held(KeyCode::KeyQ),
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
        if input.thrust != DVec3::ZERO || input.lift != 0.0 {
            self.state.hint = (self.state.hint - dt as f32 * 0.5).max(0.0);
        }
        if let Some(solids) = session.renderer.solids(&session.gpu, self.pilot.position) {
            session.solids = solids;
        }
        self.pilot
            .update(input, session.ground, &session.solids, dt);
        if !self.travel.landed() {
            self.pilot.keep_above(WATCH_FLOOR);
        }
    }

    /// Bring in what the view needs: tiles of a carved world, and the maps of the globe.
    fn stream(&mut self, view: &View) {
        let Some(session) = &mut self.session else {
            return;
        };
        match self.travel.at {
            Journey::Landed { .. } => {
                session.renderer.stream(
                    &session.gpu,
                    &view.camera,
                    view.clearance,
                    terra_render::TILES_PER_FRAME,
                );
            }
            Journey::Arriving(_) => {
                let left = session
                    .renderer
                    .stream(&session.gpu, &view.camera, view.clearance, 24);
                if left == 0 && !session.renderer.tiles.tree.leaves.is_empty() {
                    self.travel.arrive();
                    // Straight down to a region, the first time.
                    if let Some(region) = &self.options.region
                        && !std::mem::replace(&mut self.brought, true)
                    {
                        let height = self.options.height.unwrap_or(ABOVE_REGION);
                        self.pilot = Pilot::new(region.center, height, 30.0, -20.0);
                        self.fresh = 0;
                    }
                    println!(
                        "arrived in year {:.0} million in frame {}",
                        self.scene, self.frame
                    );
                }
            }
            Journey::Watching | Journey::Carving(_) | Journey::Lost => {}
        }
        // The globe also feeds the plate overlay and the facts of a world one stands on.
        {
            // Once it holds still, the far side is painted as well and then left alone.
            let turning = self.still < 0.35;
            let eye = turning.then(|| (self.pilot.position, view.camera.altitude()));
            if let Some(facts) =
                session
                    .renderer
                    .painter
                    .show(&session.gpu, &self.life, self.scene, eye)
            {
                self.state.facts = facts;
            }
        }
    }

    /// Picture, sound and panel. False if the window had nothing to draw into.
    fn show_frame(&mut self, view: &View, dt: f64) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        let texture = match session.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(t) | CurrentSurfaceTexture::Suboptimal(t) => t,
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost => {
                session.gpu.configure(&session.surface, &session.config);
                return false;
            }
            _ => return false,
        };
        let up = self.pilot.position.normalize();
        self.state.place = self
            .travel
            .landed()
            .then(|| ui::place(&session.renderer.tiles.tree.maps, up));
        self.state.elapsed = self.clock.now;
        let points = session.input.egui_ctx().pixels_per_point();
        self.state.arrows = arrows(
            view,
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
            land: self
                .travel
                .landed()
                .then_some(&session.renderer.tiles.tree.maps),
            volume: if self.state.muted {
                0.0
            } else {
                self.state.volume
            },
        };
        self.speaker.play(self.ear.listen(&around, dt), dt);
        self.state.clearance = view.clearance;
        let zone = up.y.atan2(up.x) / std::f64::consts::TAU * 24.0;
        let before = (self.clock.hours + zone).rem_euclid(24.0);
        self.state.local_hours = before;
        let target = texture.texture.create_view(&Default::default());
        let size = [session.config.width, session.config.height];
        session.renderer.render(&session.gpu, &target, size, view);
        let raw = session.input.take_egui_input(&session.window);
        let output = session
            .overlay
            .draw(&session.gpu, &target, size, raw, &mut self.state);
        if !self.captured {
            session
                .input
                .handle_platform_output(&session.window, output);
        }
        self.clock.hours += self.state.local_hours - before;
        session.window.pre_present_notify();
        session.gpu.queue.present(texture);
        true
    }

    /// Every sixty frames, say how fast they came.
    fn report(&mut self, clearance: f64) {
        let Some(session) = &self.session else { return };
        if self.slow.len() < 60 {
            return;
        }
        let mut times = std::mem::take(&mut self.slow);
        times.sort_by(f32::total_cmp);
        let height = if clearance > 10_000.0 {
            format!("{:.0} km", clearance / 1000.0)
        } else {
            format!("{clearance:.0} m")
        };
        session.window.set_title(&format!(
            "Terra · planet {} · {:.0} million years · {height} up · {:.0} fps",
            self.state.seed,
            self.clock.now,
            1000.0 / times[30]
        ));
        if self.options.frames.is_some() {
            println!(
                "frame {}: median {:.1} ms, worst {:.1} ms, {} tiles, {height} up, year {:.1} million",
                self.frame, times[30], times[59], session.renderer.stats.leaves, self.clock.now
            );
        }
    }
}

/// Arrows on screen for where plates head, in interface points.
fn arrows(view: &View, facts: &painter::Facts, size: [f32; 2]) -> Vec<ui::Arrow> {
    if view.show.plates < 0.05 {
        return Vec::new();
    }
    let clip = view.camera.clip_from_view(size[0] / size[1]);
    let eye = view.camera.position;
    let up = eye.normalize();
    let edge = terra_world::PLANET_RADIUS_M / eye.length();
    let place = |d: glam::Vec3| {
        let d = d.as_dvec3();
        if d.dot(up) < edge + 0.06 {
            return None;
        }
        let p = clip
            * (d * terra_world::PLANET_RADIUS_M - eye)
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
            let (from, to, speed) = painter::arrow(shell);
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
        let instance = terra_render::gpu::instance();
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
        gpu.configure(&surface, &config);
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
                    session.gpu.configure(&session.surface, &session.config);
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
