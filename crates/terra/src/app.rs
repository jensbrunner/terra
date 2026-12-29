//! The interactive window.

use std::{
    path::Path,
    sync::{Arc, Mutex, mpsc},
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
    bake::Bake,
    cube,
    gpu::Gpu,
    pilot::{Ground, Input, Pilot},
    render::{Renderer, View},
    shots,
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
}

/// A world being made on another thread.
struct Builder {
    world: WorldId,
    step: Arc<Mutex<String>>,
    ready: mpsc::Receiver<std::io::Result<Renderer>>,
}

impl Builder {
    fn start(gpu: &Gpu, format: TextureFormat, world: WorldId, view: &View) -> Self {
        let step = Arc::new(Mutex::new(String::from("starting")));
        let (send, ready) = mpsc::channel();
        let (gpu, camera, clearance) = (gpu.clone(), view.camera, view.clearance);
        let heard = Arc::clone(&step);
        std::thread::spawn(move || {
            let say = |text: &str| {
                if let Ok(mut step) = heard.lock() {
                    text.clone_into(&mut step);
                }
            };
            // A quarter of the processor, so the world on screen stays smooth.
            let cores = std::thread::available_parallelism().map_or(4, usize::from);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads((cores / 4).max(1))
                .build()
                .expect("start builder threads");
            let made = pool.install(|| {
                world::load(world, false, &say).map(|bake| {
                    let mut renderer = Renderer::new(&gpu, bake, format);
                    renderer.settle(&gpu, &camera, clearance);
                    renderer
                })
            });
            // Nobody listens once the window has closed.
            let _ = send.send(made);
        });
        Self { world, step, ready }
    }
}

struct App {
    options: Options,
    bake: Option<Bake>,
    session: Option<Session>,
    pilot: Pilot,
    keys: Vec<KeyCode>,
    look: [f64; 2],
    captured: bool,
    hours: f64,
    state: State,
    builder: Option<Builder>,
    next: Option<(WorldId, Box<Renderer>)>,
    started: Instant,
    last: Instant,
    frame: u32,
    /// Frames since the picture last jumped.
    fresh: u32,
    slow: Vec<f32>,
}

pub fn run(bake: Bake, options: Options) {
    let site = shots::opening(&bake);
    let events = EventLoop::new().expect("create event loop");
    events.set_control_flow(ControlFlow::Poll);
    let hours = 12.0 - site.y.atan2(site.x) / std::f64::consts::TAU * 24.0 - 3.0;
    let now = Instant::now();
    let world = options.world;
    let mut app = App {
        options,
        bake: Some(bake),
        session: None,
        pilot: Pilot::new(site, 9_000_000.0, 0.0, -89.0),
        keys: Vec::new(),
        look: [0.0; 2],
        captured: false,
        hours,
        state: State::new(world),
        builder: None,
        next: None,
        started: now,
        last: now,
        frame: 0,
        fresh: 0,
        slow: Vec::new(),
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
            KeyCode::KeyT => self.state.flowing = !self.state.flowing,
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
        }
    }

    /// Start, follow and finish the change to another world.
    fn change_world(&mut self, dt: f32) {
        if std::mem::take(&mut self.state.wanted) && self.builder.is_none() {
            let view = self.view(dt);
            if let Some(session) = &self.session {
                self.state.problem = None;
                self.builder = Some(Builder::start(
                    &session.gpu,
                    session.config.format,
                    self.state.draft,
                    &view,
                ));
            }
        }
        if let Some(builder) = &self.builder {
            self.state.building = builder.step.lock().ok().map(|step| step.clone());
            match builder.ready.try_recv() {
                Ok(Ok(renderer)) => self.next = Some((builder.world, Box::new(renderer))),
                Ok(Err(error)) => self.state.problem = Some(format!("World not made: {error}")),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state.problem = Some(String::from("World not made: the builder failed"));
                }
            }
            self.builder = None;
            self.state.building = None;
        }
        if self.next.is_none() {
            self.state.fade = (self.state.fade - dt * 1.6).max(0.0);
            return;
        }
        self.state.fade = (self.state.fade + dt * 2.5).min(1.0);
        if self.state.fade < 1.0 {
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        let clearance = self.pilot.clearance(session.ground);
        let (world, renderer) = self.next.take().expect("checked above");
        session.renderer = *renderer;
        let direction = self.pilot.position.normalize();
        let height = session.renderer.probe(&session.gpu, &[direction])[0];
        session.ground = Ground {
            at: direction,
            height,
            slope: DVec3::ZERO,
        };
        self.pilot.rise_to(session.ground, clearance);
        self.state.world = world;
        println!("arrived at seed {} in frame {}", world.seed, self.frame);
        self.fresh = 0;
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
        if let Some(ground) = session
            .renderer
            .ground(&session.gpu, self.pilot.position.normalize())
        {
            session.ground = ground;
        }
        if input.thrust != DVec3::ZERO {
            self.state.hint = (self.state.hint - dt as f32 * 0.5).max(0.0);
        }
        self.pilot.update(input, session.ground, dt);
        if self.frame == 120
            && let Some(seed) = self.options.change
        {
            self.state.draft.seed = seed;
            self.state.wanted = true;
        }
        self.change_world(dt as f32);
        let view = self.view(dt as f32);
        let Some(session) = &mut self.session else {
            return;
        };
        session
            .renderer
            .stream(&session.gpu, &view.camera, view.clearance, 10);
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
        self.state.place = ui::place(&session.renderer.planet.bake, up);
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
            let (_, uv) = cube::locate(self.pilot.position);
            debug_assert!(uv.is_finite());
            session.window.set_title(&format!(
                "{} · {height} up · {:.0} fps",
                format_args!(
                    "Terra · seed {} · {} million years",
                    self.state.world.seed, self.state.world.age_myr
                ),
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
        let bake = self.bake.take().expect("one session per run");
        let renderer = Renderer::new(&gpu, bake, config.format);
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
        let height = renderer.probe(&gpu, &[direction])[0];
        self.session = Some(Session {
            window,
            gpu,
            overlay,
            input,
            surface,
            config,
            renderer,
            ground: Ground {
                at: direction,
                height,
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
