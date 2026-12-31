//! The living land: what a step of it costs, whether it is sound, and whether its rivers stay put.

use std::{io, path::Path, time::Instant};

use glam::{DVec3, Vec3};
use rayon::prelude::*;
use terra_render::{Renderer, gpu::Gpu, painter};
use terra_world::{
    life::{EVERY, Life},
    record::Moment,
    sphere::Cells,
};

use super::image;

/// Water that makes a river worth following: km² of a metre of rain.
const RIVER: f32 = 15.0;

/// Live from moment to moment up to `until`, and report every `every` moments.
pub fn run(
    gpu: &Gpu,
    renderer: &mut Renderer,
    seed: i32,
    until: f64,
    every: i64,
    out: &Path,
) -> io::Result<()> {
    std::fs::create_dir_all(out)?;
    let life = Life::open(seed, false);
    let cells = Cells(painter::SIZE);
    let mut before: Option<(Vec<[f32; 2]>, Vec<f32>)> = None;
    for index in 0..=(until / EVERY) as i64 {
        let now = index as f64 * EVERY;
        life.wait(now);
        let started = Instant::now();
        renderer.painter.show(gpu, &life, now, None);
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("wait for the land");
        let took = started.elapsed().as_secs_f64() * 1e3;
        if index % every > 1 && index != 0 {
            before = None;
            continue;
        }
        let worn = painter::worn_of(gpu, &renderer.painter, index);
        let height = renderer.painter.read_back(gpu).read(gpu).height;
        if index % every == 1 || every == 1 {
            let stays = before.as_ref().map(|(old, _)| {
                let past = life.moment(index - 1).expect("still remembered");
                let here = life.moment(index).expect("just shown");
                steady(cells, (&past, old), (&here, &worn))
            });
            println!("  since the moment before: {}", stays.unwrap_or_default());
        }
        if index % every == 0 {
            println!(
                "{now:5.0} Myr · {took:6.1} ms · {}",
                facts(cells, &worn, &height)
            );
            image::relief(cells, &height, &worn, &out.join(format!("{now:06.0}.png")))?;
        }
        before = Some((worn, height));
    }
    Ok(())
}

fn facts(cells: Cells, worn: &[[f32; 2]], height: &[f32]) -> String {
    let land: Vec<usize> = (0..height.len()).filter(|&i| height[i] > 0.0).collect();
    let share = |n: usize| 100.0 * n as f64 / land.len().max(1) as f64;
    let pits = land
        .par_iter()
        .filter(|&&i| (0..8).all(|k| height[cells.neighbor(i, k)] >= height[i]))
        .count();
    let rivers = land.iter().filter(|&&i| worn[i][1] > RIVER).count();
    let mean = |f: &dyn Fn(usize) -> f32| {
        land.iter().map(|&i| f64::from(f(i))).sum::<f64>() / land.len().max(1) as f64
    };
    let cell = cells.mean_km2();
    let arrives: f64 = land
        .iter()
        .filter(|&&i| (0..8).any(|k| height[cells.neighbor(i, k)] <= 0.0))
        .map(|&i| f64::from(worn[i][1]).exp2())
        .sum();
    format!(
        "land {:.1} %, mean {:.0} m, highest {:.0} m, worn {:.0} m in the mean, left lying on {:.1} %, pits {:.3} %, rivers {:.2} %, longest drains {:.2} million km², at the coast {:.0} m a cell, lost {}",
        100.0 * land.len() as f64 / height.len() as f64,
        mean(&|i| height[i]),
        height.iter().copied().fold(0.0, f32::max),
        mean(&|i| -worn[i][0]),
        share(land.iter().filter(|&&i| worn[i][0] > 5.0).count()),
        share(pits),
        share(rivers),
        land.iter()
            .map(|&i| f64::from(worn[i][1]))
            .fold(0.0, f64::max)
            .exp2()
            / 1e6,
        arrives / land.len().max(1) as f64 / f64::from(cell),
        height.iter().filter(|h| !h.is_finite()).count(),
    )
}

/// Of the river cells of one moment, how many are still river, or next to one, at the next, once
/// carried along with their rock.
fn steady(cells: Cells, past: (&Moment, &[[f32; 2]]), here: (&Moment, &[[f32; 2]])) -> String {
    let coarse = Cells(past.0.n);
    let count = |big: f32| {
        let (kept, all) = (0..past.1.len())
            .into_par_iter()
            .filter(|&i| past.1[i][1] > big)
            .filter_map(|i| {
                let d = cells.direction(i);
                let slot = usize::from(past.0.cells[coarse.index(d)].terrane);
                let name = past.0.names[slot][0];
                let now = here.0.names.iter().position(|n| n[0] == name)?;
                let turn = here.0.turns[now] * past.0.turns[slot].conjugate();
                let to: Vec3 = turn * d.as_vec3();
                let j = cells.index(DVec3::from(to).normalize());
                let near = here.1[j][1] > big - 1.0
                    || (0..8).any(|k| here.1[cells.neighbor(j, k)][1] > big - 1.0);
                Some((usize::from(near), 1))
            })
            .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        100.0 * kept as f64 / all.max(1) as f64
    };
    format!(
        "{:.1} % of rivers stay, {:.1} % of the great ones",
        count(RIVER),
        count(RIVER + 3.0)
    )
}
