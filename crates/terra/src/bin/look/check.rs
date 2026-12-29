//! The net under changes that must change nothing: a life, the land carved from it and the fixed views, compared with
//! what an earlier state of the code made of them.
//!
//! `terra check --keep` writes down what there is now; `terra check` compares with it.

use crate::image::read_png;
use std::{fs, io, path::Path};

use terra_world::planet::Planet;

use crate::shots;
use terra_render::Renderer;
use terra_render::gpu::Gpu;
use terra_world::store::LandId;

const KEPT: &str = "build/check/kept";
const NOW: &str = "build/check/now";
/// Pictures may differ in this share of their pixels: plants are drawn in whatever order the
/// graphics card listed them, and where two blades meet that decides.
const SPECKS: f64 = 0.005;

/// FNV-1a; all that matters is that any change shows.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A short life on a coarse grid, written down whole.
fn life() -> io::Result<Vec<u8>> {
    let mut planet = Planet::young(7, 48);
    for _ in 0..600 {
        planet.step();
    }
    let mut bytes = Vec::new();
    planet.save(&mut bytes)?;
    planet.moment().write(&mut bytes)?;
    Ok(bytes)
}

pub fn run(gpu: &Gpu, renderer: &mut Renderer, keep: bool) -> io::Result<bool> {
    let folder = Path::new(if keep { KEPT } else { NOW });
    fs::create_dir_all(folder)?;
    let mut facts = vec![("life", digest(&life()?))];
    shots::land(gpu, renderer, LandId::default(), true);
    facts.extend(renderer.tiles.tree.maps.digests(digest));
    shots::run(
        gpu,
        renderer,
        folder,
        [960, 540],
        &shots::Shot::fixed(None),
        1.0,
        false,
        [0.0; 3],
    );
    let text: String = facts
        .iter()
        .map(|(name, value)| format!("{name} {value:016x}\n"))
        .collect();
    fs::write(folder.join("facts.txt"), &text)?;
    if keep {
        println!("kept in {KEPT}");
        return Ok(true);
    }
    let kept = Path::new(KEPT);
    let mut same = true;
    let before = fs::read_to_string(kept.join("facts.txt"))?;
    for line in text.lines() {
        if !before.lines().any(|l| l == line) {
            println!("CHANGED {line}");
            same = false;
        }
    }
    for shot in shots::Shot::fixed(None) {
        let name = format!("{}.png", shot.name);
        let (size, a) = read_png(&kept.join(&name))?;
        let (other, b) = read_png(&folder.join(&name))?;
        let differ = a
            .as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        let share = differ as f64 / f64::from(size[0] * size[1]);
        if size != other || share > SPECKS {
            println!("CHANGED {name}: {:.2} % of its pixels", share * 100.0);
            same = false;
        } else if differ > 0 {
            println!("specks in {name}: {differ} pixels");
        }
    }
    println!(
        "{}",
        if same {
            "all as kept"
        } else {
            "differs from what was kept"
        }
    );
    Ok(same)
}
