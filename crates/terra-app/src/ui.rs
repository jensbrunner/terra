use std::path::PathBuf;

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
    window::PrimaryWindow,
};
use bevy_egui::{EguiContexts, egui};
use terra_landscape::Overlay;

use crate::{
    Atlas, CameraRig, Mode, Origin,
    camera::{PlayerCamera, cursor_ray, rotate_front},
    photo::Photo,
    terrain_render::TerrainView,
    worker::{Command, Speed, Worker},
};

pub fn controls(
    mut contexts: EguiContexts,
    worker: Res<Worker>,
    mut atlas: ResMut<Atlas>,
    mut camera: ResMut<CameraRig>,
    terrain: Res<TerrainView>,
    diagnostics: Res<DiagnosticsStore>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let aircraft = camera.mode == Mode::Flight;
    if atlas.panel_open {
        let snapshot = atlas.latest.snapshot.clone();
        let speed = atlas.latest.speed;
        egui::Window::new("Terra")
            .interactable(!aircraft)
            .default_pos([16.0, 16.0]).default_width(248.0).resizable(false)
            .show(ctx, |ui| {
                if let Some(world) = &snapshot {
                    ui.label(world.time.to_string());
                } else {
                    ui.horizontal(|ui| { ui.spinner(); ui.label("Generating planet"); });
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut camera.mode, Mode::Orbit, "Orbit");
                    ui.selectable_value(&mut camera.mode, Mode::Flight, "Aircraft");
                    ui.selectable_value(&mut camera.mode, Mode::Ground, "Ground");
                });
                if aircraft {
                    ui.small("Move the mouse to look around. Esc returns to Orbit.");
                }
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
                if let Some(legend) = legend(atlas.overlay) {
                    ui.small(legend);
                }
                if let Some(world) = &snapshot {
                    if camera.mode == Mode::Ground {
                        if speed == Speed::Max {
                            ui.small("Ground refinement suspended at Max speed");
                        } else if !camera.ground_ready {
                            ui.small("Refining ground geometry");
                        } else {
                            let button = if world.marker.deployed { "Stow survey marker" } else { "Deploy survey marker" };
                            if ui.button(button).clicked() {
                                send(&worker, &mut atlas, Command::Marker(world.world_id, world.marker.id, !world.marker.deployed));
                            }
                            if ui.button("Rebase origin").clicked() {
                                camera.force_rebase = true;
                            }
                        }
                    }
                    ui.collapsing("Scenic views", |ui| {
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
                                if camera.mode == Mode::Ground {
                                    camera.mode = Mode::Flight;
                                }
                                rotate_front(&mut camera, p);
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
                    ui.small("Scroll to zoom. In Aircraft, move the mouse to look around and press Esc to return to Orbit. In other views, right drag looks around. Left drag pans in Orbit. WASD moves. Shift-click inspects. Space pauses or resumes. Tab toggles the atlas. F11 toggles fullscreen. F12 captures.");
                    if let Some(frame) = diagnostics.get(&FrameTimeDiagnosticsPlugin::FRAME_TIME).and_then(|d| d.smoothed()) {
                        ui.small(format!("{frame:.1} ms/frame · {} terrain patches", terrain.tiles()));
                    }
                    if terrain.busy() {
                        ui.small("Terrain update in progress");
                    }
                });
            });
        if let (Some(location), Some(world)) = (atlas.selected, terrain.world())
            && let Some((i, _)) = world.surface.locate(location)
        {
            let climate = &world.climate[i];
            let geology = &world.geology[i];
            let bed = terrain
                .ground_at(location, 0)
                .map_or(world.bed_m[i], |sample| {
                    sample.position_m.length() - terra_core::PLANET_RADIUS_M - world.sea_level_m
                });
            egui::Window::new("Surface inspection")
                .interactable(!aircraft)
                .default_pos([320.0, 16.0])
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{:.3}°, {:.3}°",
                        location.z.asin().to_degrees(),
                        location.y.atan2(location.x).to_degrees()
                    ));
                    ui.label(format!("Displayed solid surface {bed:+.0} m"));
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
    atlas.cancel_pointer = ctx.egui_wants_pointer_input() || ctx.is_pointer_over_egui();
    atlas.cancel_keyboard = ctx.egui_wants_keyboard_input();
    Ok(())
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct Shortcuts<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    window: Single<'w, 's, &'static mut Window, With<PrimaryWindow>>,
    camera: Single<'w, 's, (&'static Camera, &'static GlobalTransform), With<PlayerCamera>>,
}

pub fn shortcuts(
    mut photos: MessageWriter<Photo>,
    mut atlas: ResMut<Atlas>,
    mut input: Shortcuts,
    worker: Res<Worker>,
    terrain: Res<TerrainView>,
    origin: Res<Origin>,
    mut resume: Local<Speed>,
) {
    if atlas.cancel_keyboard {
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
    if !atlas.cancel_pointer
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
    }
}

fn send(worker: &Worker, atlas: &mut Atlas, command: Command) {
    atlas.status = worker.send(command).err().map(str::to_owned);
}
