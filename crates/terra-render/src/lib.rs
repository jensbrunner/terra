//! Drawing the planet. It knows nothing of windows, sound or who watches.
//!
//! The frame: what is drawn each time, as a list of passes. Each part owns its pipelines, its
//! images and its drawing; this binds them to one another.

mod air;
pub mod camera;
mod clouds;
mod common;
mod constants;
mod flora;
mod globe;
pub mod gpu;
mod library;
mod light;
pub mod living;
pub mod massif;
mod materials;
mod ocean;
pub mod painter;
pub mod photo;
mod plants;
mod post;
pub mod probe;
mod region;
mod scene;
#[cfg(test)]
mod shader_check;
mod shadows;
mod sky;
mod tiles;
mod timer;
pub mod tree;
mod view;
mod volumes;

use std::time::Duration;

use glam::{DVec3, Mat4};
use wgpu::*;

pub use air::{Air, CHART};
pub use scene::Uploaded;
pub use tiles::{SPOTS, Tiles};
pub use view::{Show, View};

use common::{ALBEDO, HDR, attachment, depth_attachment};
use globe::Globe;
use light::{GBuffer, Light, Lit};
use post::{History, Post};
use scene::{Bound, Shared};
use shadows::{Fit, Shadows};
use sky::{Clouds, Sky};
use tiles::{drawable, runs};
use timer::Timer;
use view::FrameData;
use volumes::Volumetric;

use terra_world::carve::Maps;

use crate::{
    camera::Camera,
    flora::Flora,
    gpu::{Gpu, Layout},
    ocean::Ocean,
    painter::Painter,
    probe::{Ground, Solid, Sounding},
    tree::frustum,
};

/// Size-dependent images.
struct Targets {
    size: [u32; 2],
    output: [u32; 2],
    gbuffer: GBuffer,
    clouds: Clouds,
    lit: Lit,
    history: History,
}

pub struct Renderer {
    pub tiles: Tiles,
    pub stats: Stats,
    pub output: TextureFormat,
    pub painter: Painter,
    scene_layout: Layout,
    shared: Shared,
    frame: Buffer,
    scene: BindGroup,
    flora: Flora,
    ocean: Ocean,
    shadows: Shadows,
    sky: Sky,
    light: Light,
    post: Post,
    globe: Globe,
    /// Over the ground, and over the globe.
    pub air: Air,
    veil: Air,
    /// How far the wind has carried the clouds around the eye, metres, and `View::wind` by then.
    carried: DVec3,
    blown: Option<f64>,
    stored: Volumetric,
    targets: Option<Targets>,
    previous: Option<(Mat4, DVec3)>,
    count: u32,
    timer: Timer,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub drawn: usize,
    pub leaves: usize,
    pub generated: usize,
    pub passes: Vec<(&'static str, f32)>,
}

impl Renderer {
    /// Starts with nothing but sea; see [`Self::settle_on`].
    pub fn new(gpu: &Gpu, output: TextureFormat) -> Self {
        let world = Uploaded::new(gpu, Maps::blank());
        let linear = scene::sampler(gpu, AddressMode::ClampToEdge, None);
        let luts = sky::luts(gpu, &linear);
        let painter = Painter::new(gpu, &linear);
        let scene_layout = Shared::layout(gpu);
        let shared = Shared::new(gpu, luts, linear, clouds::shape(gpu));
        let frame = gpu.buffer(
            "frame",
            size_of::<FrameData>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        // Nobody sees the first; the other hangs over the globe.
        let air = Air::young(gpu, &world.textures, shared.shape(), 0);
        let veil = Air::new(gpu, &world.textures, shared.shape(), SALT, Duration::ZERO);
        let painter_textures = painter.textures.clone();
        let tiles = Tiles::new(gpu, &scene_layout, world);
        let bound = Bound {
            frame: &frame,
            tiles: &tiles.instances,
            heights: &tiles.heights,
            normals: &tiles.normals,
        };
        let painter_scene = shared.bind(gpu, &scene_layout, &bound, &painter_textures, &veil);
        let scene = shared.bind(gpu, &scene_layout, &bound, &tiles.blank, &air);
        let flora = Flora::new(gpu, &scene_layout, &scene, &[ALBEDO, HDR]);
        let ocean = Ocean::new(gpu, tiles.terrain());
        let globe = Globe::new(gpu, &scene_layout, painter_scene, &painter.strata, output);
        let stored = Volumetric::new(gpu, &scene_layout);
        Self {
            shadows: Shadows::new(gpu, &scene_layout),
            sky: Sky::new(gpu, &scene_layout, &stored.layouts.draw),
            light: Light::new(gpu, &scene_layout, &stored.layouts.draw),
            post: Post::new(gpu, &scene_layout, output),
            stats: Stats::default(),
            output,
            painter,
            scene_layout,
            shared,
            frame,
            scene,
            flora,
            ocean,
            globe,
            air,
            veil,
            carried: DVec3::ZERO,
            blown: None,
            tiles,
            stored,
            targets: None,
            previous: None,
            count: 0,
            timer: Timer::new(gpu),
        }
    }

    pub fn reload_shaders(&mut self, gpu: &Gpu) {
        let scene = &self.scene_layout;
        self.tiles.reload(gpu, scene);
        self.shadows.reload(gpu, scene);
        self.stored.reload(gpu, scene);
        self.sky.reload(gpu, scene, &self.stored.layouts.draw);
        self.light.reload(gpu, scene, &self.stored.layouts.draw);
        self.post.reload(gpu, scene);
        self.globe.reload(gpu, scene);
        self.flora.reload(gpu, scene, &[ALBEDO, HDR]);
        self.painter.reload(gpu);
        self.air.reload(gpu);
        self.veil.reload(gpu);
    }

    /// Replace the ground one can land on. Its tiles come in with the next calls to `stream`.
    pub fn settle_on(&mut self, gpu: &Gpu, mut world: Uploaded) {
        self.air = world
            .air
            .take()
            .unwrap_or_else(|| Air::new(gpu, &world.textures, self.shape(), SALT, Duration::ZERO));
        self.bind_world(gpu, &world);
        self.tiles.settle_on(world.maps);
        self.flora.uproot();
    }

    /// Have a worn-down region lie over the land from the next [`Self::settle_on`] on, or none.
    pub fn lay(&mut self, gpu: &Gpu, region: Option<&terra_world::region::Region>) {
        let laid = region.map_or_else(|| region::Laid::none(gpu), |r| region::Laid::new(gpu, r));
        self.tiles.lay(laid);
    }

    /// The noise that shapes clouds, for [`Uploaded::breathe`].
    pub fn shape(&self) -> &TextureView {
        self.shared.shape()
    }

    /// The same land, some time later.
    pub fn renew(&mut self, gpu: &Gpu, world: Uploaded) {
        self.air.over(gpu, &world.textures);
        self.bind_world(gpu, &world);
        self.tiles.tree.renew(world.maps);
    }

    /// Clouds are grown once, in the background; pictures wait for them.
    pub fn await_clouds(&mut self) {
        self.stored.await_library();
    }

    fn bind_world(&mut self, gpu: &Gpu, world: &Uploaded) {
        self.stored.forget();
        let bound = Bound {
            frame: &self.frame,
            tiles: &self.tiles.instances,
            heights: &self.tiles.heights,
            normals: &self.tiles.normals,
        };
        self.scene = self
            .shared
            .bind(gpu, &self.scene_layout, &bound, &world.textures, &self.air);
        self.tiles.bind_land(gpu, world);
    }

    fn resize(&mut self, gpu: &Gpu, size: [u32; 2], output: [u32; 2]) {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.size == size && t.output == output)
        {
            return;
        }
        let gbuffer = GBuffer::new(gpu, size);
        let clouds = self.sky.resize(gpu, size, &gbuffer.depth);
        let lit = self.light.resize(
            gpu,
            size,
            &gbuffer,
            &clouds,
            [&self.shadows.map, &self.sky.mirror],
            &self.ocean,
        );
        let history = self.post.resize(gpu, output, &lit.hdr);
        self.targets = Some(Targets {
            size,
            output,
            gbuffer,
            clouds,
            lit,
            history,
        });
        self.previous = None;
    }

    pub fn probe(&self, gpu: &Gpu, directions: &[DVec3]) -> Vec<f64> {
        self.tiles.probe(gpu, directions)
    }

    pub fn ground(
        &self,
        gpu: &Gpu,
        direction: DVec3,
        spots: [DVec3; SPOTS],
    ) -> Vec<(Ground, [Sounding; SPOTS])> {
        self.tiles.ground(gpu, direction, spots)
    }

    /// Trunks and boulders within some 24 m of the camera, a few frames old.
    pub fn solids(&mut self, gpu: &Gpu, camera: DVec3) -> Option<Vec<Solid>> {
        self.flora
            .solids(gpu, &self.scene, &self.tiles.tree, camera)
    }

    /// Generate up to `budget` missing tiles for a camera. Returns how many are outstanding.
    pub fn stream(&mut self, gpu: &Gpu, camera: &Camera, clearance: f64, budget: usize) -> usize {
        let _ = gpu.device.poll(PollType::Poll);
        self.tiles.collect(|key| self.flora.replant(key));
        let planet = &mut self.tiles.tree;
        planet.select(camera.position, clearance);
        // Trees before grass, near before far, so a fast flight still has its forests.
        planet.stands.sort_by(|a, b| {
            (a.kind, a.gap)
                .partial_cmp(&(b.kind, b.gap))
                .expect("finite distances")
        });
        let (generated, in_flight) = self.tiles.generate(gpu, budget);
        self.stats.generated = generated;
        let waiting = self.flora.grow(
            gpu,
            &self.scene,
            &self.tiles.tree,
            camera.position,
            budget * 3,
        );
        in_flight + waiting
    }

    /// Generate everything a still camera needs.
    pub fn settle(&mut self, gpu: &Gpu, camera: &Camera, clearance: f64) {
        while self.stream(gpu, camera, clearance, 64) > 0 {
            gpu.device
                .poll(PollType::wait_indefinitely())
                .expect("wait for tiles");
        }
    }

    pub fn render(&mut self, gpu: &Gpu, target: &TextureView, output: [u32; 2], view: &View) {
        let size = output.map(|s| ((s as f32 * view.scale).round() as u32).max(16));
        self.resize(gpu, size, output);
        let camera = &view.camera;
        let clip = camera.clip_from_view(output[0] as f32 / output[1] as f32);
        let fit = Fit::new(view);
        let show = view.show;
        let above_horizon = view.sun.dot(camera.position.normalize()) > -0.1;
        let shadowed = fit.applies && above_horizon && !show.globe;
        let gone = view.wind - self.blown.unwrap_or(view.wind);
        self.blown = Some(view.wind);
        let above = if show.globe {
            &mut self.veil
        } else {
            &mut self.air
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.timer.begin();
        above.pass(gpu, &mut encoder, self.timer.compute("air"), gone);
        let sky = above.seen();
        // The clouds around the eye go where the wind blows there.
        let breeze = above.wind_at(camera.position.normalize());
        let moved = if view.cut {
            self.carried = breeze * view.wind;
            DVec3::ZERO
        } else {
            breeze * gone
        };
        self.carried += moved;
        let data = FrameData::new(view, self.count, size, clip, self.previous, &fit, shadowed)
            .under(view, sky, self.carried, moved);
        let (patches, group) = self.tiles.patches();
        self.ocean.update(
            gpu,
            patches,
            group,
            self.tiles.tree.maps.size,
            camera.position,
            view.clearance,
            view.time,
        );
        gpu.queue
            .write_buffer(&self.frame, 0, bytemuck::bytes_of(&data));
        self.previous = Some((clip, camera.position));
        self.count += 1;

        // Every leaf is uploaded; each pass draws the runs it can see.
        let planet = &self.tiles.tree;
        let leaves = drawable(planet);
        let tiles: Vec<_> = leaves
            .iter()
            .map(|leaf| planet.tile(leaf.key, leaf.layer, camera.position))
            .collect();
        gpu.queue
            .write_buffer(&self.tiles.instances, 0, bytemuck::cast_slice(&tiles));
        let planes = frustum(clip);
        let seen = runs(leaves, |center, radius| {
            planes.iter().all(|p| p.dot(center.extend(1.0)) > -radius)
        });
        self.stats.leaves = leaves.len();
        self.stats.drawn = seen.count();

        let targets = self.targets.as_ref().expect("targets exist after resize");
        let scene = if show.globe {
            &self.globe.scene
        } else {
            &self.scene
        };
        // Which plants are in sight.
        if !show.globe {
            self.flora.cull(
                gpu,
                &self.scene,
                planet,
                camera.position,
                &mut encoder,
                self.timer.compute("cull"),
            );
        }
        if shadowed {
            self.shadows.draw(
                &mut encoder,
                &self.timer,
                &self.scene,
                &fit,
                leaves,
                (&self.tiles, &self.flora),
            );
        }
        // The G-buffer: the ground and what grows on it, or the planet seen whole.
        {
            let gbuffer = &targets.gbuffer;
            let clear = Operations {
                load: LoadOp::Clear(Color::TRANSPARENT),
                store: StoreOp::Store,
            };
            // Depth first among the trees: the ground is costly to paint, and leaves and hills hide
            // much of it. From higher up hardly any is hidden.
            let depth_first = !show.globe && view.clearance < 400.0;
            if depth_first {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("ground depth"),
                    depth_stencil_attachment: Some(depth_attachment(&gbuffer.depth, true)),
                    timestamp_writes: self.timer.raster("ground"),
                    ..Default::default()
                });
                pass.set_bind_group(0, scene, &[]);
                self.tiles.draw_depth(&mut pass, &seen);
            }
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("ground"),
                color_attachments: &[
                    attachment(&gbuffer.albedo, clear),
                    attachment(&gbuffer.normal, clear),
                ],
                depth_stencil_attachment: Some(depth_attachment(&gbuffer.depth, !depth_first)),
                timestamp_writes: self.timer.raster("ground"),
                ..Default::default()
            });
            pass.set_bind_group(0, scene, &[]);
            if show.globe {
                self.globe.draw(&mut pass);
            } else {
                if depth_first {
                    self.flora.draw(&mut pass);
                }
                self.tiles.draw(&mut pass, &seen);
                if !depth_first {
                    self.flora.draw(&mut pass);
                }
            }
        }
        self.stored
            .update(gpu, &mut encoder, &self.timer, scene, view, self.carried);
        let sky = [scene, &self.stored.draw];
        self.sky
            .draw_clouds(&mut encoder, &self.timer, sky, &targets.clouds);
        self.ocean.draw(&mut encoder, self.timer.compute("waves"));
        self.sky.draw_mirror(&mut encoder, &self.timer, sky);
        self.light
            .draw(&mut encoder, &self.timer, sky, &targets.lit);
        self.post.draw(
            &mut encoder,
            &self.timer,
            [scene, &self.scene],
            &targets.history,
            self.count,
            target,
        );
        if show.plates > 0.0 {
            self.globe.draw_plates(&mut encoder, &self.timer, target);
        }
        self.timer.resolve(&mut encoder);
        gpu.queue.submit([encoder.finish()]);
    }

    /// GPU milliseconds per pass of the last frame. Blocks; for benchmarks only.
    pub fn read_timings(&mut self, gpu: &Gpu) {
        self.stats.passes = self.timer.read(gpu);
    }
}

/// Tiles built each frame while moving. More brings detail sooner in a fast descent; above this the
/// slowest frames pass 11 ms at 4K.
pub const TILES_PER_FRAME: usize = 6;

/// The weather of pictures that are compared.
const SALT: u32 = 5;

pub fn read_buffer(gpu: &Gpu, buffer: &Buffer) -> Vec<f32> {
    buffer.map_async(MapMode::Read, .., |result| result.expect("map readback"));
    gpu.device
        .poll(PollType::wait_indefinitely())
        .expect("wait for the GPU");
    let data = bytemuck::pod_collect_to_vec(&buffer.get_mapped_range(..).expect("mapped range"));
    buffer.unmap();
    data
}
