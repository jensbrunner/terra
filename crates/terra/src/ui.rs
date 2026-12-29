//! The on-screen interface: a quiet line of facts, the planet's timeline, and a small panel.

use egui::{
    Align2, Color32, FontId, LayerId, Pos2, Rect, RichText, Sense, Shape, Stroke, pos2, vec2,
};
use egui_wgpu::{RendererOptions, ScreenDescriptor};
use glam::DVec3;
use terra_core::cube;
use wgpu::*;

use crate::{
    bake::Bake,
    chronicle::{END, Glance},
    film::Facts,
    gpu::Gpu,
};

/// The planet's life as the timeline shows it.
pub struct Timeline {
    /// Million years since the planet formed.
    pub now: f32,
    /// Up to where it has been simulated.
    pub recorded: f32,
    pub playing: bool,
    /// Million years a second.
    pub speed: f32,
    /// Show plates and their edges.
    pub plates: bool,
    pub curve: Vec<Glance>,
    /// Where the user dragged the hand.
    pub seek: Option<f32>,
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
    pub flowing: bool,
    /// Loudness, 0..1.
    pub volume: f32,
    pub muted: bool,
    pub seed: i32,
    /// The planet being chosen in the panel.
    pub draft: i32,
    pub time: Timeline,
    pub facts: Facts,
    pub arrows: Vec<Arrow>,
    /// How far the plate overlay has faded in, 0..1.
    pub plates_shown: f32,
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
            flowing: false,
            volume: 0.6,
            muted: false,
            seed,
            draft: seed,
            time: Timeline {
                now: 0.0,
                recorded: 0.0,
                playing: false,
                speed: 20.0,
                plates: false,
                curve: Vec::new(),
                seek: None,
            },
            facts: Facts::default(),
            arrows: Vec::new(),
            plates_shown: 0.0,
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

    let corner = screen.left_bottom() + vec2(18.0, -TIMELINE - 14.0);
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
        let mut line = format!("{} on average", warmth(f.mean_c));
        if f.now > 250.0 {
            line += &format!("  ·  {:.0} % land", f.land * 100.0);
            line += &format!("  ·  {:.0} % under ice", f.white * 100.0);
        }
        line += &format!("  ·  CO₂ {}", gas(f.carbon_ppm));
        (String::from(chapter(state.time.now, f)), line)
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
            screen.center_bottom() - vec2(0.0, TIMELINE + 14.0),
            Align2::CENTER_BOTTOM,
            "Rivers are cutting their valleys. Then you can land.",
            14.0,
            0.9,
        );
    }
    timeline(context, screen, &mut state.time);
    if state.hint > 0.0 {
        text(
            screen.center_bottom() - vec2(0.0, TIMELINE + 44.0),
            Align2::CENTER_BOTTOM,
            "Click to look around   ·   W A S D to move   ·   Q down, E up   ·   P stops and starts time   ·   M shows plates   ·   Tab for more",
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
            ui.checkbox(&mut state.flowing, "Let the day pass (T)");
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
                    egui::Button::new("Watch it from its birth"),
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
                     [ and ] move the sun, F11 full screen\n\
                     F12 saves a photo, Esc frees the mouse, then quits",
                )
                .small(),
            );
        });
}

/// Height of the timeline's strip, points.
const TIMELINE: f32 = 78.0;

fn warmth(c: f32) -> String {
    if c > 95.0 {
        String::from("Far above boiling")
    } else {
        format!("{c:.0} °C")
    }
}

fn gas(ppm: f32) -> String {
    if ppm > 10_000.0 {
        format!("{:.0} %", ppm / 10_000.0)
    } else {
        format!("{ppm:.0} ppm")
    }
}

/// What a passer-by would say about the planet at this time.
fn chapter(now: f32, facts: &Facts) -> &'static str {
    match now {
        t if t < 60.0 => "An ocean of lava",
        t if t < 125.0 => "The crust hardens",
        t if t < 265.0 => "The first rain falls for millions of years",
        _ if facts.white > 0.45 => "A snowball",
        _ if facts.white > 0.17 => "An ice age",
        t if t < 900.0 => "First islands in a green sea",
        t if t < 2200.0 => "Young continents under an orange sky",
        t if t < 2600.0 => "Oxygen: the sky clears, the rocks rust",
        t if t < 4040.0 => "Red continents, blue seas",
        t if t < 4160.0 => "Life goes ashore",
        t if t <= 4567.0 => "Forests and grass",
        _ => "The future",
    }
}

const ERAS: [(f32, f32, &str, [u8; 3]); 6] = [
    (0.0, 125.0, "", [196, 74, 34]),
    (125.0, 900.0, "Islands", [70, 104, 96]),
    (900.0, 2300.0, "Orange sky", [128, 104, 62]),
    (2300.0, 4040.0, "Red land", [140, 78, 54]),
    (4040.0, 4567.0, "Green", [76, 122, 62]),
    (4567.0, END, "Future", [84, 92, 118]),
];

fn timeline(context: &egui::Context, screen: Rect, time: &mut Timeline) {
    egui::Area::new(egui::Id::unique("timeline"))
        .anchor(Align2::LEFT_BOTTOM, vec2(0.0, 0.0))
        .show(context, |ui| {
            let (strip, _) = ui.allocate_exact_size(vec2(screen.width(), TIMELINE), Sense::hover());
            ui.painter()
                .rect_filled(strip, 0.0, Color32::from_black_alpha(120));
            let left = Rect::from_min_size(strip.min + vec2(16.0, 14.0), vec2(212.0, 50.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                ui.horizontal(|ui| {
                    let word = if time.playing { "Stop" } else { "Play" };
                    let button = egui::Button::new(RichText::new(word).size(15.0).strong())
                        .min_size(vec2(58.0, 26.0));
                    if ui.add(button).clicked() {
                        time.playing = !time.playing;
                        if time.playing && time.now >= END - 1.0 {
                            time.seek = Some(0.0);
                        }
                    }
                    ui.checkbox(&mut time.plates, "Plates (M)");
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (speed, name) in [(5.0, "5"), (20.0, "20"), (60.0, "60"), (150.0, "150")] {
                        ui.selectable_value(&mut time.speed, speed, name);
                    }
                    ui.label(RichText::new("million years/s").small());
                });
            });

            let bar = Rect::from_min_max(
                pos2(strip.left() + 270.0, strip.top() + 14.0),
                pos2(strip.right() - 200.0, strip.bottom() - 22.0),
            );
            let x = |t: f32| bar.left() + t / END * bar.width();
            let paint = ui.painter();
            for (from, to, name, [r, g, b]) in ERAS {
                let part = Rect::from_x_y_ranges(x(from)..=x(to), bar.y_range());
                paint.rect_filled(part, 0.0, Color32::from_rgba_unmultiplied(r, g, b, 90));
                let known = Rect::from_x_y_ranges(
                    x(from)..=x(to.min(time.recorded).max(from)),
                    bar.y_range(),
                );
                paint.rect_filled(known, 0.0, Color32::from_rgba_unmultiplied(r, g, b, 150));
                paint.text(
                    part.center_bottom() + vec2(0.0, 4.0),
                    Align2::CENTER_TOP,
                    name,
                    FontId::proportional(11.0),
                    Color32::from_white_alpha(170),
                );
            }
            // Share of the globe that is land, with ice on top of the picture.
            let every = (time.curve.len() / 700).max(1);
            let line = |value: &dyn Fn(&Glance) -> f32| -> Vec<Pos2> {
                time.curve
                    .iter()
                    .step_by(every)
                    .map(|g| {
                        let v = value(g).clamp(0.0, 1.0);
                        pos2(x(g.now), bar.bottom() - v * bar.height())
                    })
                    .collect()
            };
            let ice = Color32::from_rgb(214, 234, 255);
            for g in time.curve.iter().step_by(every) {
                if g.now > 260.0 && g.white > 0.01 {
                    let top = bar.top() + (g.white * 1.6).min(1.0) * bar.height();
                    paint.line_segment(
                        [pos2(x(g.now), bar.top()), pos2(x(g.now), top)],
                        Stroke::new(1.3, ice.gamma_multiply(0.55)),
                    );
                }
            }
            paint.add(Shape::line(
                line(&|g| if g.now < 200.0 { 0.0 } else { g.land * 2.0 }),
                Stroke::new(1.5, Color32::from_rgb(236, 206, 140)),
            ));
            paint.add(Shape::line(
                line(&|g| (g.mean_c + 5.0) / 60.0),
                Stroke::new(1.5, Color32::from_rgb(255, 126, 98)),
            ));
            let hand = x(time.now);
            paint.line_segment(
                [pos2(hand, bar.top() - 5.0), pos2(hand, bar.bottom() + 3.0)],
                Stroke::new(2.0, Color32::WHITE),
            );
            paint.circle_filled(pos2(hand, bar.top() - 5.0), 5.0, Color32::WHITE);

            let grip = ui.interact(
                bar.expand(7.0),
                ui.scope_id().with("hand"),
                Sense::click_and_drag(),
            );
            if let Some(at) = grip.interact_pointer_pos() {
                let to = (at.x - bar.left()) / bar.width() * END;
                time.seek = Some(to.clamp(0.0, time.recorded));
                if grip.drag_started() || grip.clicked() {
                    time.playing = false;
                }
            }
            if let Some(at) = grip.hover_pos() {
                let t = ((at.x - bar.left()) / bar.width() * END).clamp(0.0, END);
                if let Some(g) = time.curve.iter().rfind(|g| g.now <= t) {
                    grip.clone().on_hover_text_at_pointer(format!(
                        "Year {t:.0} million\n{}, {:.0} % land, {:.0} % ice",
                        warmth(g.mean_c),
                        if t < 200.0 { 0.0 } else { g.land * 100.0 },
                        g.white * 100.0
                    ));
                }
            }

            let right = pos2(strip.right() - 18.0, strip.top() + 10.0);
            let paint = ui.painter();
            paint.text(
                right,
                Align2::RIGHT_TOP,
                format!("{:.0} million years", time.now),
                FontId::proportional(24.0),
                Color32::WHITE,
            );
            let ago = terra_core::planet::TODAY - time.now;
            let sub = if ago.abs() < 2.0 {
                String::from("as old as Earth today")
            } else if ago > 0.0 {
                String::from("since its birth")
            } else {
                format!("{:.0} million years older than Earth", -ago)
            };
            paint.text(
                right + vec2(0.0, 30.0),
                Align2::RIGHT_TOP,
                sub,
                FontId::proportional(12.0),
                Color32::from_white_alpha(190),
            );
        });
}
