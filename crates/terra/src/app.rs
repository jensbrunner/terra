//! The interactive window.

use std::{
    path::Path,
    sync::{Arc, mpsc},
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
    chronicle::{Chronicle, END},
    ear::{Around, Ear},
    film,
    gpu::Gpu,
    pilot::{Ground, Input, Pilot, Solid},
    render::{Era, Prepared, Renderer, View},
    shots,
    sound::Speaker,
    ui::{self, Overlay, State},
    world::{self, WorldId},
};

pub struct Options {
    pub world: WorldId,
    /// Whether that age was asked for, or is only the default.
    pub aged: bool,
    /// Quit after this many frames; used to smoke-test the window.
    pub frames: Option<u32>,
    pub scale: Option<f32>,
    /// Change to this seed after a second; used to smoke-test world changes.
    pub change: Option<i32>,
}

/// Sun direction for a time of day at the prime meridian, in hours.
fn sun_at(hours: f64) -> DVec3 {
    let tilt = 12_f64.to_radians();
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

/// Rivers being carved on another thread, so the world on screen can be landed on.
struct Builder {
    age: f32,
    ready: mpsc::Receiver<std::io::Result<Prepared>>,
}

impl Builder {
    fn start(gpu: &Gpu, film: &film::Film, seed: i32, age: f32) -> Self {
        let id = WorldId {
            seed,
            age_myr: age as u32,
            size: film::SIZE,
        };
        let (send, ready) = mpsc::channel();
        let land = film.expose(gpu);
        let gpu = gpu.clone();
        std::thread::spawn(move || {
            // Half the processor, so the picture stays smooth.
            let cores = std::thread::available_parallelism().map_or(4, usize::from);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads((cores / 2).max(1))
                .build()
                .expect("start builder threads");
            let made = pool.install(|| {
                let bake = match world::known(id) {
                    Some(bake) => bake,
                    None => world::carve(&gpu, id, land)?,
                };
                Ok(Prepared::new(&gpu, bake))
            });
            // Nobody listens once the window has closed.
            let _ = send.send(made);
        });
        Self { age, ready }
    }
}

/// What the renderer shows and what it could show.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The film, moving or still.
    Film,
    /// The film, while tiles of the carved world of this age come in.
    Arriving(f32),
    /// The carved world of this age.
    Land(f32),
}

struct App {
    options: Options,
    chronicle: Chronicle,
    stage: Stage,
    /// Million years since the planet formed.
    now: f64,
    /// Seconds since time last moved.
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
    state: State,
    builder: Option<Builder>,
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
    let chronicle = Chronicle::open(world.seed, END);
    // A planet met for the first time is watched from its birth.
    let old = options.aged || chronicle.has(world.age_myr as f32);
    let mut state = State::new(world.seed);
    state.time.playing = !old;
    // A scripted run makes no noise.
    state.muted = options.frames.is_some();
    let mut app = App {
        options,
        chronicle,
        stage: Stage::Film,
        now: if old { f64::from(world.age_myr) } else { 0.0 },
        still: 0.0,
        landed: 0.0,
        rising: false,
        session: None,
        pilot: Pilot::new(site, VANTAGE, 0.0, -89.0),
        keys: Vec::new(),
        look: [0.0; 2],
        captured: false,
        hours,
        state,
        builder: None,
        started: now,
        last: now,
        frame: 0,
        fresh: 0,
        slow: Vec::new(),
        ear: Ear::default(),
        speaker: Speaker::new(),
    };
    events.run_app(&mut app).expect("run event loop");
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
            KeyCode::KeyT => self.state.flowing = !self.state.flowing,
            KeyCode::KeyP => self.state.time.playing = !self.state.time.playing,
            KeyCode::KeyM => self.state.time.plates = !self.state.time.plates,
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
            sun: sun_at(self.hours),
            time: self.started.elapsed().as_secs_f64(),
            delta,
            clearance: self.pilot.clearance(ground),
            snap: self.fresh < 2,
            cut: self.fresh == 0,
            // Shade about 1440 lines and let temporal upscaling fill the rest.
            scale: self.options.scale.unwrap_or((1440.0 / height).min(1.0)),
            era: self.era(),
        }
    }

    fn era(&self) -> Era {
        let now = self.now as f32;
        let mut era = Era::passing(now);
        if let Stage::Land(age) = self.stage {
            // Clouds gather again once time stands still.
            let calm = (self.landed / 2.5).min(1.0) as f32;
            let cloud = era.cloud + (1.0 - era.cloud) * calm * calm * (3.0 - 2.0 * calm);
            era = Era {
                cloud,
                ..Era::at(age)
            };
        }
        // Seen from close up, the lines would only hide the land.
        let far = ((self.pilot.altitude() - 0.5e6) / 1.5e6).clamp(0.0, 1.0) as f32;
        era.plates = self.state.plates_shown * far;
        era
    }

    /// Follow another planet from its beginning.
    fn change_planet(&mut self, seed: i32) {
        self.chronicle = Chronicle::open(seed, END);
        self.now = 0.0;
        self.stage = Stage::Film;
        self.builder = None;
        self.rising = self.pilot.altitude() < FILM_START;
        let state = &mut self.state;
        state.seed = seed;
        state.time.playing = true;
        state.time.curve.clear();
        if let Some(session) = &mut self.session {
            session.renderer.film.rewind();
        }
    }

    /// Let millions of years pass, or carve and enter the world at which they stopped.
    fn pass_time(&mut self, dt: f64) {
        if let Some(seed) = self.state.wanted.take() {
            self.change_planet(seed);
        }
        let recorded = f64::from(self.chronicle.recorded());
        let altitude = self.pilot.altitude();
        let time = &mut self.state.time;
        let mut moved = false;
        if let Some(to) = time.seek.take() {
            self.now = f64::from(to).min(recorded);
            moved = true;
        }
        if time.playing && !self.rising {
            if altitude > FILM_STOP {
                let next = self.now + dt * f64::from(time.speed);
                if next >= f64::from(END) {
                    time.playing = false;
                }
                moved |= next.min(recorded) > self.now;
                self.now = next.min(recorded).max(self.now);
            } else if self.stage == Stage::Film {
                // Flying down is asking for this moment.
                time.playing = false;
            } else {
                self.rising = true;
            }
        }
        if moved && altitude < FILM_START {
            self.rising = true;
        }
        if self.rising {
            self.pilot.rise(FILM_START * 2.2, dt);
            if self.pilot.altitude() > FILM_START * 1.6 {
                self.rising = false;
            }
        }
        if moved || time.playing {
            self.still = 0.0;
            self.stage = Stage::Film;
            self.builder = None;
        } else {
            self.still += dt;
        }
        self.landed += dt;
        let Some(session) = &mut self.session else {
            return;
        };
        // Up to the moment recorded so far, whole years only: that is how carved worlds are named.
        let age = self.now.round() as f32;
        if self.stage == Stage::Film && self.still > 0.35 && self.builder.is_none() {
            self.now = f64::from(age);
            if session
                .renderer
                .film
                .show(&session.gpu, &self.chronicle, age, None)
                .is_some()
            {
                self.builder = Some(Builder::start(
                    &session.gpu,
                    &session.renderer.film,
                    self.chronicle.seed,
                    age,
                ));
            }
        }
        if let Some(builder) = &self.builder {
            match builder.ready.try_recv() {
                Ok(Ok(world)) => {
                    session.renderer.settle_on(&session.gpu, world);
                    self.stage = Stage::Arriving(builder.age);
                    self.builder = None;
                }
                Ok(Err(error)) => {
                    self.state.problem = Some(format!("This moment cannot be visited: {error}"));
                    self.stage = Stage::Arriving(-1.0);
                    self.builder = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state.problem = Some(String::from("This moment cannot be visited."));
                    self.stage = Stage::Arriving(-1.0);
                    self.builder = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.state.carving = self.builder.is_some() || matches!(self.stage, Stage::Arriving(_));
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
        self.hours += sun * dt * 1.5 + if self.state.flowing { dt / 60.0 } else { 0.0 };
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
        if !matches!(self.stage, Stage::Land(_)) {
            self.pilot.keep_above(FILM_FLOOR);
        }
        if self.frame == 120
            && let Some(seed) = self.options.change
        {
            self.state.wanted = Some(seed);
        }
        self.pass_time(dt);
        let shown = f32::from(u8::from(self.state.time.plates));
        self.state.plates_shown += (shown - self.state.plates_shown) * (dt as f32 * 6.0).min(1.0);
        let view = self.view(dt as f32);
        let Some(session) = &mut self.session else {
            return;
        };
        match self.stage {
            Stage::Land(_) => {
                session
                    .renderer
                    .stream(&session.gpu, &view.camera, view.clearance, 10);
            }
            Stage::Arriving(age) if age >= 0.0 => {
                let left = session
                    .renderer
                    .stream(&session.gpu, &view.camera, view.clearance, 24);
                if left == 0 && !session.renderer.planet.leaves.is_empty() {
                    self.stage = Stage::Land(age);
                    self.landed = 0.0;
                    println!("arrived in year {age} million in frame {}", self.frame);
                }
            }
            _ => {}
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
                    .show(&session.gpu, &self.chronicle, self.now as f32, eye)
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
        self.state.place = matches!(self.stage, Stage::Land(_))
            .then(|| ui::place(&session.renderer.planet.bake, up));
        let time = &mut self.state.time;
        time.now = self.now as f32;
        time.recorded = self.chronicle.recorded();
        time.curve.extend(self.chronicle.glances(time.curve.len()));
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
            now: self.now as f32,
            land: matches!(self.stage, Stage::Land(_)).then_some(&session.renderer.planet.bake),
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
                "Terra · planet {} · year {:.0} million · {height} up · {:.0} fps",
                self.state.seed,
                self.now,
                1000.0 / times[30]
            ));
            if self.options.frames.is_some() {
                println!(
                    "frame {}: median {:.1} ms, worst {:.1} ms, {} tiles",
                    self.frame, times[30], times[59], session.renderer.stats.leaves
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
    if view.era.plates < 0.05 {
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
                ink: view.era.plates,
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
