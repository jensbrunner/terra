//! egui atlas: world controls, surface inspection and input suppression.
//!
//! Two systems live here. [`controls`] runs in the egui primary pass and draws the
//! `Terra` panel and the optional `Surface inspection` window. [`shortcuts`] runs in
//! `Update` and owns the keys that do not belong in a widget: `Tab`, `F11`, `F12`,
//! `Space` and shift-click picking.
//!
//! # What the panel can change
//!
//! Only presentation state in [`Atlas`] and commands to the worker: speed, map
//! layer, day/night illumination, clouds, marker deployment, origin
//! rebase, scenic pose, world settings and checkpoint paths. Nothing here allocates a
//! world directly; `Generate`/`Save`/`Load`/`Pace`/`Marker` go through
//! [`Worker::send`], and a rejected command (full channel) becomes panel status text
//! rather than a blocked UI.
//!
//! # Input suppression
//!
//! At the end of [`controls`] the atlas records two latches from egui:
//! `cancel_pointer` (egui wants the pointer or the cursor is over egui) and
//! `cancel_keyboard` (egui wants keyboard input). They are recomputed every frame
//! even while the panel is closed, so `shortcuts` and `camera::update` never see a
//! stale "typing" state. `shortcuts` also suppresses itself, and the camera checks
//! the pointer latch; this is what stops a text field from panning or pausing the
//! world.
//!
//! While mouse look is captured, both windows stop accepting pointer input and
//! a reticle marks the centre ray used for inspection.
//!
//! # Inspection semantics
//!
//! Shift-click ray-casts into the **displayed** cut (`TerrainView::hit`). The panel
//! then reports the displayed solid height from `ground_at`, displayed water from
//! `drawn_water_at`, and canonical basin/reach/sea-ice from `canonical_water_at`.
//! Per-cell geology and climate come from the displayed snapshot, which is why the
//! heading says "at displayed time" and not the newest publication's time. Heights
//! are relative to that snapshot's sea datum; depth is `level - solid` clamped at 0.
//!
//! See `docs/05-rendering-app.md` §9 and §4 (publication).

use std::path::PathBuf;

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
    window::PrimaryWindow,
};
use bevy_egui::{EguiContexts, egui};
use terra_landscape::Overlay;

use crate::{
    Atlas, CameraRig, Illumination, Origin, RenderOptions, SunMode,
    camera::{PlayerCamera, cursor_ray, mountain_approach},
    lab::Pose,
    photo::Photo,
    terrain_render::TerrainView,
    worker::{Command, Speed, Worker},
};

fn water_summary(
    kind: Option<terra_landscape::WaterKind>,
    level: f64,
    solid: Option<f64>,
) -> String {
    let name = kind.map_or_else(|| "Water".to_owned(), |kind| format!("{kind:?}"));
    match solid {
        Some(height) => format!("{name} · {:.2} m deep", (level - height).max(0.0)),
        None => format!("{name} · depth unavailable"),
    }
}

fn flight_status(
    ui: &mut egui::Ui,
    camera: &CameraRig,
    clock: &str,
    max_speed: bool,
    show_hint: bool,
) {
    let remedy = camera.landing_hint(max_speed);
    ui.strong(clock);
    let clearance = camera.altitude_m;
    if clearance >= 1000.0 {
        ui.label(format!("{:.1} km above surface", clearance / 1000.0));
    } else {
        ui.label(format!("{clearance:.1} m above surface"));
    }
    let travel_speed = camera.settled_speed_m_s();
    let speed_label = if travel_speed >= 1000.0 {
        format!("{:.1} km/s", travel_speed / 1000.0)
    } else {
        format!("{travel_speed:.1} m/s")
    };
    ui.label(format!(
        "Travel {speed_label} · {:.2}×",
        camera.travel_scale
    ));
    let hint = if camera.look_locked {
        "F to inspect · Esc to release"
    } else if camera.on_foot {
        "WASD to walk · E to rise"
    } else {
        "Right-click to look · Q to descend"
    };
    let alpha = ui
        .ctx()
        .animate_bool_with_time(egui::Id::new("flight-help"), show_hint, 0.45);
    if let Some(reason) = remedy {
        ui.strong(reason);
    } else if max_speed && camera.near_surface() {
        ui.small("Max speed · Space to pause and refine");
    } else if camera.waiting_for_ground {
        ui.small("Refining landing area");
    } else {
        // Keep the row's height stable while the hint fades.
        ui.label(
            egui::RichText::new(hint).color(ui.visuals().strong_text_color().gamma_multiply(alpha)),
        );
    }
}

/// Draw the atlas and the inspection window, then latch egui's input claims.
///
/// `Tab`-collapsed (`panel_open == false`) skips both windows but still refreshes
/// `cancel_pointer`/`cancel_keyboard`, because egui may want input for something
/// else (drag, focus) even with no Terra window open.
pub fn controls(
    mut contexts: EguiContexts,
    worker: Res<Worker>,
    mut atlas: ResMut<Atlas>,
    mut camera: ResMut<CameraRig>,
    terrain: Res<TerrainView>,
    diagnostics: Res<DiagnosticsStore>,
    options: Res<RenderOptions>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let locked = camera.look_locked;
    if locked {
        let center = ctx.content_rect().center();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("flight-reticle"),
        ));
        painter.circle_stroke(center, 4.0, egui::Stroke::new(2.0, egui::Color32::BLACK));
        painter.circle_stroke(center, 4.0, egui::Stroke::new(1.0, egui::Color32::WHITE));
    }
    let snapshot = atlas.latest.snapshot.clone();
    let speed = atlas.latest.speed;
    let mut clock = snapshot.as_ref().map_or_else(
        || "Generating planet".to_owned(),
        |world| format!("Simulation {}", world.time),
    );
    if let Some(world) = &snapshot {
        match terrain.world() {
            None => clock.push_str(" · Terrain pending"),
            Some(shown) if shown.world_id != world.world_id => {
                clock.push_str(&format!(" · Previous planet {}", shown.time));
            }
            Some(shown) if shown.time != world.time => {
                clock.push_str(&format!(" · Visible terrain {}", shown.time));
            }
            _ => {}
        }
    }
    let max_speed = speed == Speed::Max;
    if !atlas.panel_open {
        // Paint directly so the clock never claims pointer input.
        let painter = ctx.layer_painter(egui::LayerId::background());
        if let Some(reason) = camera.landing_hint(max_speed) {
            clock.push('\n');
            clock.push_str(reason);
        }
        let pos = ctx.content_rect().min + egui::vec2(16.0, 16.0);
        let galley = painter.layout(
            clock,
            egui::FontId::proportional(14.0),
            egui::Color32::WHITE,
            (ctx.content_rect().width() - 32.0).max(1.0),
        );
        painter.rect_filled(
            egui::Rect::from_min_size(pos, galley.size()).expand(6.0),
            5.0,
            egui::Color32::from_black_alpha(190),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
    } else {
        egui::Window::new("Terra")
            .interactable(!locked)
            .default_pos([16.0, 16.0]).default_width(248.0).resizable(false)
            .show(ctx, |ui| {
                flight_status(ui, &camera, &clock, max_speed, atlas.selected.is_none() && !atlas.cancel_keyboard);
                let mut pace = speed;
                egui::ComboBox::from_label("Time speed").selected_text(speed.label()).show_ui(ui, |ui| {
                    for speed in [Speed::Paused, Speed::Realtime, Speed::Years, Speed::Millennium, Speed::Max] {
                        ui.selectable_value(&mut pace, speed, speed.label());
                    }
                });
                if pace != speed {
                    send(&worker, &mut atlas, Command::Pace(pace));
                }
                if speed != Speed::Paused {
                    let achieved = atlas.latest.achieved_years_s;
                    if achieved > 100_000.0 {
                        ui.label(format!("{:.2} million years/s", achieved / 1e6));
                    } else {
                        ui.label(format!("{achieved:.4} years/s"));
                    }
                }
                let mut selected_label = "Natural";
                for (layer, name) in Overlay::OPTIONS {
                    if layer == atlas.overlay {
                        selected_label = name;
                    }
                }
                egui::ComboBox::from_label("Map layer").selected_text(selected_label).show_ui(ui, |ui| {
                    for (layer, name) in Overlay::OPTIONS {
                        ui.selectable_value(&mut atlas.overlay, layer, name);
                    }
                });
                if atlas.overlay == Overlay::Natural && matches!(options.sun_mode, SunMode::Game) {
                    // Only the Game sun follows `illumination`; Fixture and Calendar
                    // suns are fixed, so the toggle would be a lie there.
                    let mut day_night = atlas.illumination == Illumination::Physical;
                    if ui.checkbox(&mut day_night, "Day/night lighting").changed() {
                        atlas.illumination = if day_night {
                            Illumination::Physical
                        } else {
                            Illumination::Inspection
                        };
                    }
                }
                if atlas.overlay == Overlay::Natural && options.atmosphere && options.sun {
                    // Same gates as the cloud layer itself. At Max the toggle is shown
                    // disabled: clouds are suspended, so it must not claim otherwise.
                    ui.add_enabled_ui(speed != Speed::Max, |ui| {
                        ui.checkbox(&mut atlas.clouds, "Clouds")
                            .on_hover_text("Weather-driven layer visible from above. Suspended at Max.");
                    });
                }
                if let Some(legend) = legend(atlas.overlay) {
                    ui.small(legend);
                }
                if let Some(world) = &snapshot {
                    if camera.near_surface() && !max_speed && camera.ground_ready {
                        let button = if world.marker.deployed { "Stow survey marker" } else { "Deploy survey marker" };
                        if ui.button(button).clicked() {
                            send(&worker, &mut atlas, Command::Marker(world.world_id, world.marker.id, !world.marker.deployed));
                        }
                        if ui.button("Rebase origin").clicked() {
                            camera.force_rebase = true;
                        }
                    }
                    ui.collapsing("Scenic views", |ui| {
                        // Highest bed cell, the lowest cell that is above water and
                        // touches a submerged neighbour, or the survey marker.
                        if ui.button("View globe").clicked() {
                            let pose = Pose::globe(camera.direction);
                            camera.bookmark(pose);
                        }
                        if let Some(p) = atlas.selected
                            && ui.button("Approach inspected site").clicked()
                        {
                            camera.bookmark(Pose { clearance: 350.0, tilt: 0.0, ..Pose::approach(p) });
                        }
                        for name in ["Highest relief", "Low coast", "Survey site"] {
                            if ui.button(name).clicked() {
                                let p = match name {
                                    "Highest relief" => world.bed_m.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))
                                        .map(|(i, _)| world.surface.cells()[i].center).unwrap(),
                                    "Low coast" => world.surface.cells().iter().enumerate()
                                        .filter(|(i, cell)| world.bed_m[*i] > 1.0 && cell.edge_neighbors().iter().any(|j| world.bed_m[*j as usize] < 0.0))
                                        .min_by(|(a, _), (b, _)| world.bed_m[*a].total_cmp(&world.bed_m[*b]))
                                        .map_or(world.marker.direction, |(_, cell)| cell.center),
                                    _ => world.marker.direction,
                                };
                                let pose = if name == "Highest relief" {
                                    mountain_approach(p)
                                } else {
                                    Pose { clearance: 750.0, ..Pose::approach(p) }
                                };
                                camera.bookmark(pose);
                            }
                        }
                    });
                }
                ui.collapsing("World settings", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Seed");
                        ui.add(egui::DragValue::new(&mut atlas.settings.seed));
                    });
                    ui.add(egui::Slider::new(&mut atlas.settings.frequency, 1..=128).text("Grid frequency"));
                    ui.add(egui::Slider::new(&mut atlas.settings.terrain.mountain_relief, 0.0..=0.6).text("Initial relief"));
                    ui.add(egui::Slider::new(&mut atlas.settings.terrain.erosion_strength, 0.0..=1.0).text("Initial erosion"));
                    ui.add(egui::Slider::new(&mut atlas.settings.terrain.sea_level, 0.15..=0.55).text("Initial sea level"));
                    if ui.button("Generate").clicked() {
                        let settings = atlas.settings;
                        send(&worker, &mut atlas, Command::Generate(settings));
                    }
                });
                ui.collapsing("Checkpoint", |ui| {
                    ui.text_edit_singleline(&mut atlas.save_path);
                    let path = PathBuf::from(atlas.save_path.trim());
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!path.as_os_str().is_empty(), egui::Button::new("Save")).clicked() {
                            send(&worker, &mut atlas, Command::Save(path.clone()));
                        }
                        if ui.add_enabled(!path.as_os_str().is_empty(), egui::Button::new("Load")).clicked() {
                            send(&worker, &mut atlas, Command::Load(path));
                        }
                    });
                });
                if let Some(status) = atlas.status.as_ref().or(atlas.latest.status.as_ref()) {
                    ui.small(status);
                }
                ui.collapsing("Controls and diagnostics", |ui| {
                    ui.small("Right-click to look. Esc releases the mouse. Home looks down. WASD moves, E rises and Q descends. Scroll adjusts speed. Hold Shift to boost or Control for precision.");
                    ui.small("F inspects the centre while looking. Shift-click inspects with the mouse free. Space pauses or resumes. Tab folds the atlas. F11 toggles fullscreen. F12 captures.");
                    if let Some(frame) = diagnostics.get(&FrameTimeDiagnosticsPlugin::FRAME_TIME).and_then(|d| d.smoothed()) {
                        ui.small(format!("{frame:.1} ms/frame · {} terrain patches", terrain.tiles()));
                    }
                    ui.small(terrain.world().map_or_else(
                        || "Terrain snapshot pending".into(),
                        |shown| format!("Terrain snapshot {}", shown.time),
                    ));
                    ui.small(if terrain.busy() || terrain.overlay() != atlas.overlay {
                        "Terrain update in progress"
                    } else {
                        "Terrain ready"
                    });
                });
            });
        if let (Some(location), Some(world)) = (atlas.selected, terrain.world())
            && let Some((i, _)) = world.surface.locate(location)
        {
            let climate = &world.climate[i];
            let geology = &world.geology[i];
            let elevation = |position: bevy::math::DVec3| {
                position.length() - terra_core::PLANET_RADIUS_M - world.sea_level_m
            };
            let solid = terrain
                .ground_at(location, 0)
                .map(|sample| elevation(sample.position_m));
            let water_hit = terrain.drawn_water_at(location);
            egui::Window::new("Surface inspection")
                .interactable(!locked)
                .default_pos([320.0, 16.0])
                .show(ctx, |ui| {
                    if let Some(hit) = water_hit.as_ref() {
                        let level = elevation(hit.point.position_m);
                        ui.strong(water_summary(hit.water_kind, level, solid));
                        ui.label(format!("Water level {level:+.2} m"));
                    }
                    ui.label(solid.map_or_else(
                        || "Surface elevation unavailable".to_owned(),
                        |h| format!("Surface elevation {h:+.1} m"),
                    ));
                    ui.small(format!(
                        "{:.3}°, {:.3}° · heights relative to sea level",
                        location.z.asin().to_degrees(),
                        location.y.atan2(location.x).to_degrees()
                    ));
                    if water_hit.is_some()
                        && let Some(water) = terrain.canonical_water_at(location)
                    {
                        if let Some(reach) = water.reach {
                            ui.label(format!("Reach {} → {}", reach.from, reach.to));
                        }
                        if let Some(basin) = water.basin {
                            ui.label(format!("Basin {}", basin.0));
                        } else if water.reach.is_some() {
                            ui.small("Basin unavailable");
                        }
                        if water.sea_ice_fraction > 0.0 {
                            ui.label(format!("Sea ice {:.0}%", 100.0 * water.sea_ice_fraction));
                        }
                    }
                    ui.separator();
                    ui.small(format!(
                        "Physical cell fields at displayed time {}",
                        world.time
                    ));
                    // Plate/crust/climate are per icosphere cell from the displayed
                    // snapshot; they are not interpolated for the picked point.
                    ui.label(format!(
                        "Cell {i} · Plate {} · {:?}",
                        geology.plate_id, geology.boundary
                    ));
                    ui.label(format!(
                        "Crust {:.1} km · {:.0} Myr",
                        geology.thickness_m / 1000.0,
                        geology.crust_age_myr
                    ));
                    ui.label(format!(
                        "Annual mean {:.1} °C · Rain {:.0} mm/yr",
                        climate.annual_temperature_c, climate.annual_precipitation_mm
                    ));
                    ui.label(format!(
                        "Runoff {:.0} mm/yr · Ice {:.1} m",
                        climate.annual_runoff_mm, climate.grounded_ice_m
                    ));
                    ui.label(format!(
                        "River flow {:.1} m³/s",
                        climate.river_discharge_m3_s
                    ));
                    if ui.button("Clear selection").clicked() {
                        atlas.selected = None;
                    }
                });
        }
    }
    // Latch after drawing: these flags are the only channel through which egui tells
    // the camera and keyboard handler to stand down for this frame.
    atlas.cancel_pointer = ctx.egui_wants_pointer_input() || ctx.is_pointer_over_egui();
    atlas.cancel_keyboard = ctx.egui_wants_keyboard_input();
    Ok(())
}

/// Inputs [`shortcuts`] needs, bundled into one system parameter.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Shortcuts<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    window: Single<'w, 's, &'static mut Window, With<PrimaryWindow>>,
    camera: Single<'w, 's, (&'static Camera, &'static GlobalTransform), With<PlayerCamera>>,
    rig: Res<'w, CameraRig>,
}

/// Global keys and shift-click picking.
///
/// Keys handled here are `Tab` (atlas), `F11` (fullscreen), `F12` (`terra.png`) and
/// `Space` (pause/resume). Suppressed entirely while egui wants the keyboard. Space
/// remembers the previous non-paused speed in a `Local`, so resume returns to it and
/// only falls back to real time when the world was already paused.
///
/// Shift+left-click casts the cursor ray through the displayed cut (`TerrainView::hit`)
/// and stores the hit direction in `Atlas::selected`; it is ignored while the pointer
/// is claimed by egui. No canonical query happens here: the inspection panel resolves
/// the point against the displayed snapshot.
pub fn shortcuts(
    mut photos: MessageWriter<Photo>,
    mut atlas: ResMut<Atlas>,
    mut input: Shortcuts,
    worker: Res<Worker>,
    terrain: Res<TerrainView>,
    origin: Res<Origin>,
    mut resume: Local<Speed>,
) {
    if atlas.cancel_keyboard || !input.window.focused {
        return;
    }
    if input.keys.just_pressed(KeyCode::Tab) {
        atlas.panel_open = !atlas.panel_open;
    }
    if input.keys.just_pressed(KeyCode::F11) {
        input.window.mode = match input.window.mode {
            bevy::window::WindowMode::Windowed => bevy::window::WindowMode::BorderlessFullscreen(
                bevy::window::MonitorSelection::Current,
            ),
            _ => bevy::window::WindowMode::Windowed,
        };
    }
    if input.keys.just_pressed(KeyCode::F12) {
        photos.write(Photo(PathBuf::from("terra.png")));
    }
    if input.keys.just_pressed(KeyCode::Space) {
        let current = atlas.latest.speed;
        // Pause remembers the speed to resume to. A pause while already paused
        // (e.g. a loaded checkpoint) cannot restore anything useful, so use Realtime.
        let next = if current == Speed::Paused {
            if *resume == Speed::Paused {
                Speed::Realtime
            } else {
                *resume
            }
        } else {
            *resume = current;
            Speed::Paused
        };
        send(&worker, &mut atlas, Command::Pace(next));
    }
    if input.rig.look_locked && input.keys.just_pressed(KeyCode::KeyF) {
        atlas.selected = terrain
            .hit(input.rig.eye_m, input.rig.forward)
            .map(|hit| hit.point.position_m.normalize());
    } else if !input.rig.look_locked
        && !atlas.cancel_pointer
        && input
            .keys
            .any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
        && input.mouse.just_pressed(MouseButton::Left)
    {
        let (camera, transform) = *input.camera;
        atlas.selected = cursor_ray(&input.window, camera, transform, origin.0)
            .and_then(|(origin, direction)| terrain.hit(origin, direction))
            .map(|hit| hit.point.position_m.normalize());
    }
}

/// One-line colour key for the diagnostic overlays; `Natural` and `Plates` need none.
fn legend(layer: Overlay) -> Option<&'static str> {
    match layer {
        Overlay::Natural | Overlay::Plates => None,
        Overlay::Elevation => Some("Ocean depths · Lowland · Highlands"),
        Overlay::CrustAge => Some("Red is young · Gold is old"),
        Overlay::Temperature => Some("Blue is cold · Red is warm"),
        Overlay::Rainfall => Some("Tan is dry · Blue is wet"),
        Overlay::Runoff => Some("Brown is low flow · Blue is high"),
        Overlay::Ice => Some("White indicates ice"),
        Overlay::Wind => Some("Dark is calm · Gold is strong"),
        _ => None,
    }
}

/// Send a worker command and surface rejection as panel status.
///
/// The channel is bounded and non-blocking (`try_send`), so this cannot stall the
/// UI; an error string replaces the previous status until a later command succeeds.
fn send(worker: &Worker, atlas: &mut Atlas, command: Command) {
    atlas.status = worker.send(command).err().map(str::to_owned);
}

#[cfg(test)]
mod tests {
    use super::water_summary;
    use terra_landscape::WaterKind;

    #[test]
    fn flight_header_fits_the_atlas_at_both_display_scales() {
        use super::{CameraRig, egui, flight_status};
        for (width, height, scale) in [(1280.0, 800.0, 1.0), (3024.0, 1654.0, 2.0)] {
            let ctx = egui::Context::default();
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, height) / scale,
                )),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut camera = CameraRig::default();
            for locked in [false, true] {
                camera.look_locked = locked;
                let mut output = ctx.run_ui(input.clone(), |ui| {
                    ui.set_width(234.0);
                    flight_status(ui, &camera, "Simulation Year 45000000 · Day 1 00:00:00.000 · Visible terrain Year 44900000 · Day 1 00:00:00.000", false, true);
                    assert!(ui.min_rect().width() <= 235.0);
                    assert!(ui.min_rect().height() < 180.0);
                });
                output.textures_delta.clear();
            }
        }
    }

    #[test]
    fn displayed_depth_needs_a_displayed_solid() {
        assert_eq!(
            water_summary(Some(WaterKind::River), 2.5, Some(1.9)),
            "River · 0.60 m deep"
        );
        assert_eq!(
            water_summary(Some(WaterKind::Lake), 2.5, None),
            "Lake · depth unavailable"
        );
        assert_eq!(water_summary(None, 0.0, Some(0.01)), "Water · 0.00 m deep");
    }
}
