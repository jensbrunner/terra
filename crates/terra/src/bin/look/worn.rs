//! Worn tiles as shaded maps, what they cost, and whether neighbours agree.

use std::{path::Path, time::Instant};

use terra_render::{
    Renderer,
    gpu::{Gpu, on_read},
    tree::TileKey,
    wear::{CORE, FIRST, KEPT, LAST, PAD},
};
use wgpu::PollType;

use crate::shots::{Site, find};

/// Height, square metres drained and which way, of each cell kept.
fn read(gpu: &Gpu, renderer: &mut Renderer, key: TileKey) -> Vec<[f32; 3]> {
    let cells = renderer.tiles.wear().show(gpu, key);
    let (send, receive) = std::sync::mpsc::channel();
    on_read(cells, move |v: Vec<[u32; 2]>| {
        send.send(v).expect("still waiting")
    });
    wait(gpu);
    let cells = receive.recv().expect("the cells");
    let row = cells.len() / KEPT;
    (cells.chunks(row).flat_map(|r| &r[..KEPT]))
        .map(|[height, flow]| {
            let half = |v: u32| half::f16::from_bits(v as u16).to_f32();
            [
                f32::from_bits(*height),
                half(*flow).exp2(),
                half(flow >> 16),
            ]
        })
        .collect()
}

fn wait(gpu: &Gpu) {
    gpu.device
        .poll(PollType::wait_indefinitely())
        .expect("wait for the card");
}

pub fn run(gpu: &Gpu, renderer: &mut Renderer, site: &str) {
    let center = find(&renderer.tiles.tree.maps, Site::named(site));
    read(gpu, renderer, TileKey::of(center, LAST));
    let started = Instant::now();
    let before = renderer.tiles.wear().made;
    for _ in 0..10 {
        renderer.tiles.wear().start_over();
        renderer.tiles.wear().show(gpu, TileKey::of(center, LAST));
        wait(gpu);
    }
    println!(
        "{:.2} ms a tile",
        started.elapsed().as_secs_f64() * 1e3 / (renderer.tiles.wear().made - before) as f64
    );
    // The same ground from the tile next door.
    for level in [FIRST + 3, FIRST + 7, LAST] {
        let key = TileKey::of(center, level);
        let a = read(gpu, renderer, key);
        let b = read(
            gpu,
            renderer,
            TileKey {
                x: key.x + 1,
                ..key
            },
        );
        let (mut differ, mut worst, mut all) = (0, 0.0_f32, 0);
        for y in 0..KEPT {
            for x in CORE..KEPT {
                let (p, q) = (a[y * KEPT + x], b[y * KEPT + x - CORE]);
                all += 1;
                if p != q {
                    differ += 1;
                    worst = worst.max((p[0] - q[0]).abs());
                }
            }
        }
        println!("level {level}: {differ} of {all} shared cells differ, {worst} m at most");
    }
    let site = site.replace('/', "_");
    for level in FIRST..=LAST {
        let key = TileKey::of(center, level);
        let cells = read(gpu, renderer, key);
        // The steepest step between neighbours, and what either of them is.
        let step = |i: usize| (cells[i][0] - cells[i + 1][0]).abs();
        let inner = (PAD..PAD + CORE)
            .flat_map(|y| (PAD..PAD + CORE).map(move |x| y * KEPT + x))
            .max_by(|a, b| step(*a).total_cmp(&step(*b)))
            .expect("cells");
        println!(
            "level {level}, {:.1} m a cell: steepest from {:?} to {:?}",
            key.cell_m(),
            cells[inner],
            cells[inner + 1]
        );
        let path = format!("build/look/worn/{site}-{level:02}.png");
        picture(&cells, key.cell_m() as f32, path.as_ref());
        let path = format!("build/look/worn/{site}-{level:02}-water.png");
        waters(&cells, key.cell_m() as f32, path.as_ref());
    }
}

/// Where water runs: brighter the more it is, rivers of the planet in blue, hollows that hold it in red.
fn waters(cells: &[[f32; 3]], cell: f32, path: &Path) {
    const ZOOM: usize = 4;
    let w = 1024;
    let inner = PAD..PAD + CORE;
    let all = || {
        inner
            .clone()
            .flat_map(|y| inner.clone().map(move |x| y * KEPT + x))
    };
    let land = all().filter(|i| cells[*i][0] > 0.0).count();
    let stuck = all().filter(|i| cells[*i][0] > 0.0 && cells[*i][2] == -1.0);
    println!(
        "  {:.1} % of the land are hollows",
        stuck.count() as f32 * 100.0 / land.max(1) as f32
    );
    let pixels: Vec<u8> = (0..w * w)
        .flat_map(|i| {
            let (x, y) = (i % w / ZOOM + PAD, (w - 1 - i / w) / ZOOM + PAD);
            let [_, drained, way] = cells[y * KEPT + x];
            let v = ((drained / cell / cell).log2() * 20.0).clamp(0.0, 255.0) as u8;
            match way {
                -2.0 => [30, 110, 255, 255],
                -1.0 => [160, 30, 0, 255],
                _ => [v, v, v, 255],
            }
        })
        .collect();
    terra_render::photo::write_png(path, [w as u32; 2], &pixels).expect("write picture");
}

fn picture(cells: &[[f32; 3]], cell: f32, path: &Path) {
    const ZOOM: usize = 2;
    let w = CORE * ZOOM;
    let (low, high) = cells
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v[0]), h.max(v[0])));
    let pixels: Vec<u8> = (0..w * w)
        .flat_map(|i| {
            let (x, y) = (i % w / ZOOM + PAD, (w - 1 - i / w) / ZOOM + PAD);
            let h = |x: usize, y: usize| cells[y * KEPT + x][0];
            let (dx, dy) = (
                (h(x + 1, y) - h(x - 1, y)) / (2.0 * cell),
                (h(x, y + 1) - h(x, y - 1)) / (2.0 * cell),
            );
            // Wide country is gently sloped, so it is drawn steeper.
            let more = (cell / 20.0).max(1.0).powf(0.55) * 1.4;
            let n = glam::Vec3::new(-dx * more, -dy * more, 1.0).normalize();
            let light = n.dot(glam::Vec3::new(-0.5, 0.6, 0.62)).max(0.0) * 0.95 + 0.12;
            let [height, drained, ..] = cells[y * KEPT + x];
            if height < 0.0 || drained > 2e7 && drained > 300.0 * cell * cell {
                return [40, 80, 150, 255];
            }
            let t = (height - low) / (high - low).max(1.0);
            let tint = [0.55 + 0.45 * t, 0.62 + 0.30 * t, 0.42 + 0.45 * t];
            let [r, g, b] = tint.map(|c| (c * light * 255.0).min(255.0) as u8);
            [r, g, b, 255]
        })
        .collect();
    println!("{}: {low:.0} to {high:.0} m", path.display());
    terra_render::photo::write_png(path, [w as u32; 2], &pixels).expect("write picture");
}
