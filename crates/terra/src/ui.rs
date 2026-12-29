//! The on-screen interface: a quiet line of facts, and a panel to change time and world.

use egui::{Align2, Color32, FontId, LayerId, RichText};
use egui_wgpu::{RendererOptions, ScreenDescriptor};
use glam::DVec3;
use wgpu::*;

use crate::{bake::Bake, cube, gpu::Gpu, world::WorldId};

pub const OLDEST_MYR: u32 = 200;

/// What the interface shows and may change.
pub struct State {
    pub open: bool,
    /// Local solar time, hours.
    pub local_hours: f64,
    pub flowing: bool,
    pub world: WorldId,
    /// The world being chosen in the panel.
    pub draft: WorldId,
    pub place: Place,
    /// Metres above the ground.
    pub clearance: f64,
    /// What the background builder is doing.
    pub building: Option<String>,
    pub problem: Option<String>,
    /// Black over the whole picture, 0..1.
    pub fade: f32,
    /// Opacity of the opening hint.
    pub hint: f32,
    /// Set when the user asks for the drafted world.
    pub wanted: bool,
}

impl State {
    pub fn new(world: WorldId) -> Self {
        Self {
            open: false,
            local_hours: 9.0,
            flowing: false,
            world,
            draft: world,
            place: Place::default(),
            clearance: 0.0,
            building: None,
            problem: None,
            fade: 0.0,
            hint: 1.0,
            wanted: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    latitude: f64,
    longitude: f64,
    name: &'static str,
    temperature: f32,
    rain: f32,
    land: bool,
}

/// The simulated climate under a direction from the planet's centre.
pub fn place(bake: &Bake, direction: DVec3) -> Place {
    let (face, uv) = cube::locate(direction);
    let i = bake.index(face, uv);
    let [temperature, rain, _, relief] = bake.climate[i];
    let [trees, grass, ice, _] = bake.ground[i];
    let land = bake.height[i] > 0.0;
    let name = match () {
        () if ice > 50.0 => "Ice sheet",
        () if !land => "Open sea",
        () if relief > 0.55 && temperature < 2.0 => "High mountains",
        () if trees > 0.45 => "Forest",
        () if relief > 0.55 => "Mountains",
        () if rain < 0.25 => "Desert",
        () if temperature < 0.0 => "Tundra",
        () if grass > 0.3 => "Grassland",
        () => "Open country",
    };
    let up = direction.normalize();
    Place {
        latitude: up.z.asin().to_degrees(),
        longitude: up.y.atan2(up.x).to_degrees(),
        name,
        temperature,
        rain,
        land,
    }
}

pub struct Overlay {
    pub context: egui::Context,
    painter: egui_wgpu::Renderer,
}

impl Overlay {
    pub fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let context = egui::Context::default();
        context.set_theme(egui::Theme::Dark);
        context.all_styles_mut(|style| {
            style.visuals.window_fill = Color32::from_black_alpha(215);
            style.visuals.window_stroke = egui::Stroke::new(1.0, Color32::from_white_alpha(24));
            style.visuals.window_shadow = egui::Shadow::NONE;
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.slider_width = 170.0;
        });
        Self {
            context,
            painter: egui_wgpu::Renderer::new(&gpu.device, format, RendererOptions::default()),
        }
    }

    /// Lay out one frame of interface and paint it over `target`.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &TextureView,
        size: [u32; 2],
        input: egui::RawInput,
        state: &mut State,
    ) -> egui::PlatformOutput {
        let output = self.context.run_ui(input, |ui| compose(ui.ctx(), state));
        let scale = output.pixels_per_point;
        let shapes = self.context.tessellate(output.shapes, scale);
        let screen = ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: scale,
        };
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.painter
                    .update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.painter
            .update_buffers(&gpu.device, &gpu.queue, &mut encoder, &shapes, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&RenderPassDescriptor {
                    label: Some("interface"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.painter.render(&mut pass, &shapes, &screen);
        }
        gpu.queue.submit([encoder.finish()]);
        for id in &output.textures_delta.free {
            self.painter.free_texture(id);
        }
        output.platform_output
    }
}

fn distance(metres: f64) -> String {
    if metres >= 10_000.0 {
        format!("{:.0} km", metres / 1000.0)
    } else if metres >= 1000.0 {
        format!("{:.1} km", metres / 1000.0)
    } else {
        format!("{metres:.0} m")
    }
}

fn clock(hours: f64) -> String {
    let minutes = (hours.rem_euclid(24.0) * 60.0) as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn compose(context: &egui::Context, state: &mut State) {
    let screen = context.content_rect();
    let painter = context.layer_painter(LayerId::background());
    let text = |at: egui::Pos2, align: Align2, words: &str, size: f32, alpha: f32| {
        let ink = |a: f32| (a * alpha * 255.0) as u8;
        let font = FontId::proportional(size);
        painter.text(
            at + egui::vec2(1.0, 1.0),
            align,
            words,
            font.clone(),
            Color32::from_black_alpha(ink(0.6)),
        );
        painter.text(at, align, words, font, Color32::from_white_alpha(ink(0.9)));
    };

    let place = state.place;
    let corner = screen.left_bottom() + egui::vec2(18.0, -16.0);
    let degrees = |v: f64, names: [&str; 2]| {
        let name = names[usize::from(v < 0.0)];
        format!("{:.1}° {name}", v.abs())
    };
    let mut climate = format!("{:.0} °C", place.temperature);
    if place.land {
        climate += &format!(", {:.1} m of rain a year", place.rain);
    }
    text(
        corner,
        Align2::LEFT_BOTTOM,
        &format!(
            "{} up  ·  {}  {}  ·  {climate}  ·  {}",
            distance(state.clearance),
            degrees(place.latitude, ["N", "S"]),
            degrees(place.longitude, ["E", "W"]),
            clock(state.local_hours),
        ),
        13.0,
        0.8,
    );
    text(
        corner - egui::vec2(0.0, 20.0),
        Align2::LEFT_BOTTOM,
        place.name,
        20.0,
        1.0,
    );
    if state.hint > 0.0 {
        text(
            screen.center_bottom() - egui::vec2(0.0, 80.0),
            Align2::CENTER_BOTTOM,
            "Click to look around   ·   W A S D to move   ·   Q down, E up (or look up and go)   ·   Tab for time and world",
            16.0,
            state.hint,
        );
    }
    if let Some(step) = &state.building {
        text(
            screen.center_top() + egui::vec2(0.0, 18.0),
            Align2::CENTER_TOP,
            &format!("New world: {step}. Keep exploring meanwhile."),
            15.0,
            1.0,
        );
    }
    if state.open {
        panel(context, state);
    }
    if state.fade > 0.0 {
        context.layer_painter(LayerId::debug()).rect_filled(
            screen,
            0.0,
            Color32::from_black_alpha((state.fade * 255.0) as u8),
        );
    }
}

fn panel(context: &egui::Context, state: &mut State) {
    egui::Window::new("Terra")
        .title_bar(false)
        .resizable(false)
        .anchor(Align2::RIGHT_TOP, egui::vec2(-16.0, 16.0))
        .show(context, |ui| {
            ui.label(RichText::new("Time of day").strong());
            ui.add(
                egui::Slider::new(&mut state.local_hours, 0.0..=24.0)
                    .show_value(true)
                    .custom_formatter(|v, _| clock(v)),
            );
            ui.checkbox(&mut state.flowing, "Let time pass (T)");
            ui.separator();
            ui.label(RichText::new("World").strong());
            ui.horizontal(|ui| {
                ui.label("Seed");
                ui.add(egui::DragValue::new(&mut state.draft.seed).speed(1.0));
                if ui.button("Surprise me").clicked() {
                    let now = std::time::SystemTime::UNIX_EPOCH.elapsed();
                    state.draft.seed = now.map_or(1, |t| (t.as_millis() % 100_000) as i32);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Age");
                ui.add(
                    egui::Slider::new(&mut state.draft.age_myr, 5..=OLDEST_MYR)
                        .step_by(5.0)
                        .suffix(" million years"),
                );
            });
            let changed = state.draft != state.world;
            let idle = state.building.is_none();
            if ui
                .add_enabled(changed && idle, egui::Button::new("Make this world"))
                .clicked()
            {
                state.wanted = true;
            }
            ui.label(
                RichText::new("Takes half a minute to a few minutes; older takes longer.").small(),
            );
            if let Some(problem) = &state.problem {
                ui.colored_label(Color32::from_rgb(255, 150, 120), problem);
            }
            ui.separator();
            ui.label(
                RichText::new(
                    "Shift faster, Ctrl slower, wheel sets speed\n\
                     [ and ] move the sun, F11 full screen\n\
                     F12 saves a photo, Esc frees the mouse, then quits",
                )
                .small(),
            );
        });
}
