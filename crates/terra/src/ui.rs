//! The on-screen interface: a quiet line of facts, the pace of time, and a small panel.

use egui::{
    Align2, Color32, FontId, LayerId, Pos2, Rect, RichText, Sense, Shape, Stroke, pos2, vec2,
};
use egui_wgpu::{RendererOptions, ScreenDescriptor};
use glam::DVec3;
use terra_world::cube;
use wgpu::*;

use crate::pace;
use terra_render::{gpu::Gpu, painter::Facts};
use terra_world::carve::{Climate, Maps, Soil};

/// The slider that sets how fast time runs.
pub struct Pace {
    /// Where it stands: 0 is real time, 1 the fastest.
    pub hand: f32,
    /// Where P moves it.
    other: f32,
}

impl Pace {
    /// Five million years a second or so: fast enough to see continents move at once.
    const DRIFT: f32 = 0.935;

    pub fn set(&mut self, hand: f32) {
        // The ends are easy to hit.
        let hand = match hand {
            h if h < 0.02 => 0.0,
            h if h > 0.99 => 1.0,
            h => h,
        };
        self.hand = hand;
    }

    /// Between real time and drifting continents, whatever pace those had last.
    pub fn toggle(&mut self) {
        let next = if pace::moves_land(self.hand) {
            0.0
        } else if pace::moves_land(self.other) {
            self.other
        } else {
            Self::DRIFT
        };
        self.other = std::mem::replace(&mut self.hand, next);
    }
}

/// Where a plate heads, in interface points.
pub struct Arrow {
    pub from: [f32; 2],
    pub to: [f32; 2],
    /// Centimetres a year.
    pub speed: f32,
    pub ink: f32,
}

/// What the interface shows and may change.
pub struct State {
    pub open: bool,
    /// Local solar time, hours.
    pub local_hours: f64,
    /// Loudness, 0..1.
    pub volume: f32,
    pub muted: bool,
    pub seed: i32,
    /// The planet being chosen in the panel.
    pub draft: i32,
    pub pace: Pace,
    /// Show plates and their edges.
    pub plates: bool,
    /// Million years since the planet was first seen.
    pub elapsed: f64,
    /// How far a new planet has grown up, while there is nothing to see yet.
    pub growing: Option<f32>,
    pub facts: Facts,
    pub arrows: Vec<Arrow>,
    /// How far the plate overlay has faded in, 0..1.
    pub plates_shown: f32,
    /// What the time of year and the ice ages do just now, see `Show::year`.
    pub year: [f32; 3],
    /// Known only where one can land.
    pub place: Option<Place>,
    /// Metres above the ground.
    pub clearance: f64,
    /// Rivers of this moment are being carved.
    pub carving: bool,
    pub problem: Option<String>,
    /// Opacity of the opening hint.
    pub hint: f32,
    /// Set when the user asks for another planet.
    pub wanted: Option<i32>,
}

impl State {
    pub fn new(seed: i32) -> Self {
        Self {
            open: false,
            local_hours: 9.0,
            volume: 0.6,
            muted: false,
            seed,
            draft: seed,
            pace: Pace {
                hand: Pace::DRIFT,
                other: 0.0,
            },
            plates: false,
            elapsed: 0.0,
            growing: None,
            facts: Facts::default(),
            arrows: Vec::new(),
            plates_shown: 0.0,
            year: [0.0; 3],
            place: None,
            clearance: 0.0,
            carving: false,
            problem: None,
            hint: 1.0,
            wanted: None,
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
pub fn place(maps: &Maps, direction: DVec3) -> Place {
    let (face, uv) = cube::locate(direction);
    let i = maps.index(face, uv);
    let Climate {
        warmth: temperature,
        rain,
        relief,
        ..
    } = maps.climate[i];
    let Soil {
        trees, grass, ice, ..
    } = maps.ground[i];
    let land = maps.height[i] > 0.0;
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
            style.spacing.item_spacing = vec2(8.0, 8.0);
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
            at + vec2(1.0, 1.0),
            align,
            words,
            font.clone(),
            Color32::from_black_alpha(ink(0.6)),
        );
        painter.text(at, align, words, font, Color32::from_white_alpha(ink(0.9)));
    };

    if let Some(grown) = state.growing {
        painter.rect_filled(screen, 0.0, Color32::BLACK);
        let line = format!("Continents are taking shape: {:.0} %", grown * 100.0);
        text(screen.center(), Align2::CENTER_CENTER, &line, 20.0, 1.0);
        return;
    }
    for arrow in &state.arrows {
        let (from, to) = (Pos2::from(arrow.from), Pos2::from(arrow.to));
        let along = (to - from).normalized();
        let side = vec2(-along.y, along.x);
        let shade = Color32::from_black_alpha((arrow.ink * 130.0) as u8);
        let ink = Color32::from_white_alpha((arrow.ink * 235.0) as u8);
        painter.line_segment([from, to], Stroke::new(4.5, shade));
        painter.line_segment([from, to], Stroke::new(2.0, ink));
        let head = vec![to + along * 9.0, to + side * 5.0, to - side * 5.0];
        painter.add(Shape::convex_polygon(head, ink, Stroke::new(1.0, shade)));
        text(
            from - along * 12.0,
            Align2::CENTER_CENTER,
            &format!("{:.0} cm", arrow.speed),
            12.0,
            arrow.ink,
        );
    }

    let corner = screen.left_bottom() + vec2(18.0, -STRIP - 14.0);
    let (title, line) = if let Some(place) = state.place {
        let degrees = |v: f64, names: [&str; 2]| {
            let name = names[usize::from(v < 0.0)];
            format!("{:.1}° {name}", v.abs())
        };
        let mut climate = format!("{:.0} °C", place.temperature);
        if place.land {
            climate += &format!(", {:.1} m of rain a year", place.rain);
        }
        (
            place.name.to_owned(),
            format!(
                "{} up  ·  {}  {}  ·  {climate}  ·  {}",
                distance(state.clearance),
                degrees(place.latitude, ["N", "S"]),
                degrees(place.longitude, ["E", "W"]),
                clock(state.local_hours),
            ),
        )
    } else {
        let f = &state.facts;
        let line = format!(
            "{:.0} °C on average  ·  {:.0} % land  ·  {:.0} % under ice",
            f.mean_c,
            f.land * 100.0,
            f.white * 100.0
        );
        (String::from(weather_of(f)), line)
    };
    let title = match season_of(state) {
        Some(season) => format!("{title}  ·  {season}"),
        None => title,
    };
    text(corner, Align2::LEFT_BOTTOM, &line, 13.0, 0.8);
    text(
        corner - vec2(0.0, 20.0),
        Align2::LEFT_BOTTOM,
        &title,
        20.0,
        1.0,
    );
    if state.carving {
        text(
            screen.center_bottom() - vec2(0.0, STRIP + 14.0),
            Align2::CENTER_BOTTOM,
            "Rivers are cutting their valleys. Then you can land.",
            14.0,
            0.9,
        );
    }
    strip(context, screen, state);
    if state.hint > 0.0 {
        text(
            screen.center_bottom() - vec2(0.0, STRIP + 44.0),
            Align2::CENTER_BOTTOM,
            "Click to look around   ·   W A S D to move   ·   Q down, E up   ·   P for real time and back   ·   M shows plates   ·   Tab for more",
            16.0,
            state.hint,
        );
    }
    if state.open {
        panel(context, state);
    }
}

fn panel(context: &egui::Context, state: &mut State) {
    egui::Window::new("Terra")
        .title_bar(false)
        .resizable(false)
        .anchor(Align2::RIGHT_TOP, vec2(-16.0, 16.0))
        .show(context, |ui| {
            ui.label(RichText::new("Time of day").strong());
            ui.add(
                egui::Slider::new(&mut state.local_hours, 0.0..=24.0)
                    .show_value(true)
                    .custom_formatter(|v, _| clock(v)),
            );
            ui.separator();
            ui.label(RichText::new("Sound").strong());
            let loud = ui.add(egui::Slider::new(&mut state.volume, 0.0..=1.0).show_value(false));
            if loud.changed() {
                state.muted = false;
            }
            ui.checkbox(&mut state.muted, "Silent (N)");
            ui.separator();
            ui.label(RichText::new("Planet").strong());
            ui.horizontal(|ui| {
                ui.label("Number");
                ui.add(egui::DragValue::new(&mut state.draft).speed(1.0));
                if ui.button("Surprise me").clicked() {
                    let now = std::time::SystemTime::UNIX_EPOCH.elapsed();
                    state.draft = now.map_or(1, |t| (t.as_millis() % 100_000) as i32);
                    state.wanted = Some(state.draft);
                }
            });
            if ui
                .add_enabled(
                    state.draft != state.seed,
                    egui::Button::new("Watch this planet"),
                )
                .clicked()
            {
                state.wanted = Some(state.draft);
            }
            if let Some(problem) = &state.problem {
                ui.colored_label(Color32::from_rgb(255, 150, 120), problem);
            }
            ui.separator();
            ui.label(
                RichText::new(
                    "Shift faster, Ctrl slower, wheel sets speed\n\
                     , and . slow and quicken time, [ and ] move the sun\n\
                     F11 full screen, F12 saves a photo,\n\
                      Esc frees the mouse, then quits",
                )
                .small(),
            );
        });
}

/// Height of the strip with the slider, points.
const STRIP: f32 = 82.0;

/// What a passer-by would say about the planet now.
/// The time of year in words, while it shows.
fn season_of(state: &State) -> Option<&'static str> {
    let [summer, autumn, chill] = state.year;
    if chill > 3.0 {
        return Some("ice age");
    }
    // Near the equator there is none.
    let north = match &state.place {
        Some(place) if place.latitude.abs() < 20.0 => return None,
        Some(place) => place.latitude.signum() as f32,
        None => return None,
    };
    let (summer, autumn) = (summer * north, autumn * north);
    if summer.hypot(autumn) < 0.5 {
        None
    } else if summer.abs() > autumn.abs() {
        Some(if summer > 0.0 { "summer" } else { "winter" })
    } else {
        Some(if autumn > 0.0 { "autumn" } else { "spring" })
    }
}

fn weather_of(facts: &Facts) -> &'static str {
    match facts {
        f if f.white > 0.17 => "An ice age",
        f if f.gathered > 0.85 => "One megacontinent",
        f if f.white < 0.02 => "A warm world without ice caps",
        f if f.gathered > 0.55 => "A great continent and its islands",
        f if f.gathered < 0.35 => "Continents scattered over the seas",
        _ => "Continents on the move",
    }
}

fn since(million_years: f64) -> String {
    let whole = million_years.floor() as u64;
    if whole >= 1000 {
        format!("{},{:03}", whole / 1000, whole % 1000)
    } else {
        format!("{whole}")
    }
}

fn strip(context: &egui::Context, screen: Rect, state: &mut State) {
    egui::Area::new(egui::Id::unique("time"))
        .anchor(Align2::LEFT_BOTTOM, vec2(0.0, 0.0))
        .show(context, |ui| {
            let (strip, _) = ui.allocate_exact_size(vec2(screen.width(), STRIP), Sense::hover());
            ui.painter()
                .rect_filled(strip, 0.0, Color32::from_black_alpha(155));
            let left = Rect::from_min_size(strip.min + vec2(18.0, 28.0), vec2(120.0, 28.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                ui.checkbox(&mut state.plates, "Plates (M)");
            });

            let bar = Rect::from_min_max(
                pos2(strip.left() + 190.0, strip.top() + 40.0),
                pos2(strip.right() - 230.0, strip.top() + 46.0),
            );
            let x = |hand: f32| bar.left() + hand * bar.width();
            let grip = ui.interact(
                bar.expand2(vec2(14.0, 18.0)),
                ui.scope_id().with("hand"),
                Sense::click_and_drag(),
            );
            if let Some(at) = grip.interact_pointer_pos() {
                state.pace.set((at.x - bar.left()) / bar.width());
            }
            let hand = state.pace.hand;
            let paint = ui.painter();
            paint.rect_filled(bar, 3.0, Color32::from_white_alpha(95));
            let done = Rect::from_x_y_ranges(bar.left()..=x(hand), bar.y_range());
            paint.rect_filled(done, 3.0, Color32::from_rgb(126, 176, 214));
            // Neighbouring words would touch on a narrow window.
            let every = if bar.width() < 760.0 { 2 } else { 1 };
            for (k, (at, _, name)) in pace::MARKS.into_iter().enumerate() {
                let tick = pos2(x(at), bar.bottom() + 4.0);
                paint.line_segment(
                    [tick, tick + vec2(0.0, 4.0)],
                    Stroke::new(1.0, Color32::from_white_alpha(150)),
                );
                if k % every == 0 {
                    paint.text(
                        tick + vec2(0.0, 6.0),
                        Align2::CENTER_TOP,
                        name,
                        FontId::proportional(12.0),
                        Color32::from_white_alpha(190),
                    );
                }
            }
            let size = if grip.hovered() || grip.dragged() {
                9.0
            } else {
                7.5
            };
            paint.circle_filled(pos2(x(hand), bar.center().y), size, Color32::WHITE);
            paint.text(
                pos2(bar.center().x, strip.top() + 8.0),
                Align2::CENTER_TOP,
                pace::name(hand),
                FontId::proportional(18.0),
                Color32::WHITE,
            );

            let right = pos2(strip.right() - 18.0, strip.top() + 14.0);
            paint.text(
                right,
                Align2::RIGHT_TOP,
                since(state.elapsed),
                FontId::proportional(24.0),
                Color32::WHITE,
            );
            paint.text(
                right + vec2(0.0, 30.0),
                Align2::RIGHT_TOP,
                "million years watched",
                FontId::proportional(12.0),
                Color32::from_white_alpha(190),
            );
        });
}
