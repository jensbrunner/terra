//! The interactive window.

use std::{path::Path, sync::Arc, time::Instant};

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
};

pub struct Options {
    pub title: String,
    /// Quit after this many frames; used to smoke-test the window.
    pub frames: Option<u32>,
    pub scale: Option<f32>,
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
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    renderer: Renderer,
    ground: Ground,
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
    flowing: bool,
    started: Instant,
    last: Instant,
    frame: u32,
    slow: Vec<f32>,
}

pub fn run(bake: Bake, options: Options) {
    let site = shots::opening(&bake);
    let events = EventLoop::new().expect("create event loop");
    events.set_control_flow(ControlFlow::Poll);
    let hours = 12.0 - site.y.atan2(site.x) / std::f64::consts::TAU * 24.0 - 3.0;
    let now = Instant::now();
    let mut app = App {
        options,
        bake: Some(bake),
        session: None,
        pilot: Pilot::new(site, 9_000_000.0, 0.0, -89.0),
        keys: Vec::new(),
        look: [0.0; 2],
        captured: false,
        hours,
        flowing: false,
        started: now,
        last: now,
        frame: 0,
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
            KeyCode::KeyT => self.flowing = !self.flowing,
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
            snap: self.frame < 2,
            cut: self.frame == 0,
            // Shade about 1440 lines and let temporal upscaling fill the rest.
            scale: self.options.scale.unwrap_or((1440.0 / height).min(1.0)),
        }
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
        self.hours += sun * dt * 1.5 + if self.flowing { dt / 60.0 } else { 0.0 };
        let input = Input {
            thrust: DVec3::new(
                self.held(KeyCode::KeyD) - self.held(KeyCode::KeyA),
                self.held(KeyCode::KeyE) - self.held(KeyCode::KeyQ),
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
        self.pilot.update(input, session.ground, dt);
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
        let target = texture.texture.create_view(&Default::default());
        let size = [session.config.width, session.config.height];
        session.renderer.render(&session.gpu, &target, size, &view);
        session.window.pre_present_notify();
        session.gpu.queue.present(texture);
        self.frame += 1;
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
                self.options.title,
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
            .with_title(&self.options.title)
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
        let direction = self.pilot.position.normalize();
        let height = renderer.probe(&gpu, &[direction])[0];
        self.session = Some(Session {
            window,
            gpu,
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
                        ElementState::Released => self.keys.retain(|k| *k != key),
                        ElementState::Pressed => {}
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
