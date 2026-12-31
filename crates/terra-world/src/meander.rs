//! One long river on level ground that lived through many thousand years, once, for all rivers to take their bends from.
//!
//! Water runs fastest along the outer bank, a little downstream of where a bend is sharpest, and eats into it there
//! (Howard and Knutson 1984). So bends grow and move, until they touch and are cut off. All lengths are widths of the
//! river. `rivers.rs` lays pieces of it along every river that has room.

use std::sync::LazyLock;

use glam::DVec2;

/// How long the river is; near its ends it is not used.
const LONG: f64 = 2400.0;
const END: f64 = 60.0;
/// Longest piece one can take.
pub const PIECE: f64 = 1500.0;
/// How far downstream a bend is still felt, and how far apart the points of the line are.
const FELT: f64 = 3.5;
const SPACING: f64 = 1.0;
/// Share of a width a bank gives way in one step, for a bend as sharp as its river is wide.
const BITE: f64 = 0.35;
/// How far to each side its valley lets it, where it is narrow and where it is wide.
const ROOM: [f64; 2] = [3.0, 17.0];
/// How near two bends come before the water breaks through between them.
const NECK: f64 = 2.0;
/// Steps before its first picture, between two, and how many pictures there are.
const YOUTH: usize = 1500;
const STRIDE: usize = 5;
const PICTURES: usize = 60;
/// Years between two pictures. After the last a river goes on from the first.
const YEARS: f64 = 2000.0;
/// Steps for which a loop that was cut off stays a lake.
const LAKE_STEPS: usize = 260;

#[derive(Default)]
pub struct Picture {
    pub course: Vec<DVec2>,
    /// Each with how full it still is, 1 when it was just cut off.
    pub lakes: Vec<(f64, Vec<DVec2>)>,
}

/// All of them, for judging.
pub fn pictures() -> &'static [Picture] {
    &LIFE
}

static LIFE: LazyLock<Vec<Picture>> = LazyLock::new(live);

/// Work it out ahead, on a thread of its own, so that the first landing need not wait for it.
pub fn prepare() {
    std::thread::spawn(|| LazyLock::force(&LIFE));
}

/// The river as some river finds it after so many years; `luck`, 0 to 1, tells them apart.
pub fn after(years: f64, luck: f64) -> &'static Picture {
    let k = (years / YEARS + luck * PICTURES as f64) as usize;
    &LIFE[k % PICTURES]
}

/// Where a piece `long` widths long begins.
pub fn begin(long: f64, luck: f64) -> f64 {
    END + luck * (LONG - 2.0 * END - long.min(PIECE))
}

fn live() -> Vec<Picture> {
    let mut line: Vec<DVec2> = (0..=(LONG / SPACING) as usize)
        .map(|i| {
            let x = i as f64 * SPACING;
            DVec2::new(
                x,
                (x * 0.43).sin() * (x * 0.031).sin() + 0.8 * (x * 0.29).cos(),
            )
        })
        .collect();
    let mut lakes: Vec<(usize, Vec<DVec2>)> = Vec::new();
    let mut pictures = Vec::new();
    for step in 0..YOUTH + STRIDE * PICTURES {
        if step >= YOUTH && (step - YOUTH).is_multiple_of(STRIDE) {
            lakes.retain(|(cut, _)| step - cut < LAKE_STEPS);
            pictures.push(Picture {
                course: line.clone(),
                lakes: lakes
                    .iter()
                    .flat_map(|(cut, lake)| {
                        let full = 1.0 - (step - cut) as f64 / LAKE_STEPS as f64;
                        dry(lake, &line).into_iter().map(move |part| (full, part))
                    })
                    .collect(),
            });
        }
        erode(&mut line, step);
        line = even(&line);
        cut(&mut line, |left| {
            if left.len() > 11 {
                lakes.push((step, left.to_vec()));
            }
        });
    }
    pictures
}

/// What is left of a lake where the river has not come back to it since.
fn dry(lake: &[DVec2], line: &[DVec2]) -> Option<Vec<DVec2>> {
    let middle = lake[lake.len() / 2];
    let near: Vec<DVec2> = line
        .iter()
        .copied()
        .filter(|p| p.distance(middle) < 40.0)
        .collect();
    lake.split(|b| near.iter().any(|p| p.distance(*b) < 2.4))
        .max_by_key(|part| part.len())
        .filter(|part| part.len() > 8 && part.len() * 2 > lake.len())
        .map(<[DVec2]>::to_vec)
}

/// Valleys widen and narrow, so that no two stretches are alike.
fn room(x: f64) -> f64 {
    let t = 0.5
        + 0.28 * (x * 0.041).sin()
        + 0.24 * (x * 0.0173 + 1.0).sin()
        + 0.16 * (x * 0.093 + 2.0).sin();
    ROOM[0] + (ROOM[1] - ROOM[0]) * t.clamp(0.0, 1.0)
}

fn erode(line: &mut [DVec2], step: usize) {
    let n = line.len();
    let mut push = 0.0;
    let mut before = line[0];
    for i in 1..n - 1 {
        let at = line[i];
        let (a, b) = (at - before, line[i + 1] - at);
        before = at;
        let far = 0.5 * (a.length() + b.length());
        let curve = a.perp_dot(b).atan2(a.dot(b)) / far;
        // Bends sharper than two widths and a half are eaten into more slowly.
        let bite = curve / (1.0 + (curve / 0.4).powi(2));
        let keep = (-far / FELT).exp();
        push = push * keep + bite * (1.0 - keep);
        // Banks are harder here and softer there, and floods nudge the river about.
        let bank = 1.0
            + 0.45
                * (at.x * 0.21 + (at.y * 0.17).sin() * 2.0).sin()
                * (at.y * 0.23 + at.x * 0.06).cos();
        let nudge = 0.004 * (at.x * 0.35 + step as f64 * 0.013).sin() * (at.x * 0.083).cos();
        let ends = (i.min(n - 1 - i) as f64 / 25.0).min(1.0);
        let mut go =
            -(a + b).normalize().perp() * ((2.5 * push - bite) * BITE * bank + nudge) * ends;
        // The sides of the valley lean on it, softly, or bends would come out square.
        go.y -= at.y.signum() * 0.10 * (at.y.abs() / room(at.x)).powi(5).min(1.5) * ends;
        // The sharpest corners round off by themselves.
        let blunt = 0.05 + 0.35 * ((curve.abs() - 0.25) / 0.35).clamp(0.0, 1.0);
        line[i] += go + ((at - a + line[i + 1]) * 0.5 - at) * blunt * ends;
    }
}

/// Take out loops whose ends touch.
fn cut(line: &mut Vec<DVec2>, mut left: impl FnMut(&[DVec2])) {
    let mut i = 0;
    while i < line.len() {
        let mut j = i + 5;
        while j < line.len() && j < i + 250 {
            let gap = line[i].distance(line[j]);
            if gap < NECK {
                left(&line[i + 2..j - 1]);
                line.drain(i + 1..j);
                j = i + 5;
            } else {
                // It takes this many points at least to come back.
                j += (((gap - NECK) / (1.3 * SPACING)) as usize).max(1);
            }
        }
        i += 1;
    }
}

/// The same line with its points evenly apart.
fn even(line: &[DVec2]) -> Vec<DVec2> {
    let whole: f64 = line.windows(2).map(|p| p[0].distance(p[1])).sum();
    let step = whole / (whole / SPACING).round();
    let mut out = Vec::with_capacity(line.len() + 8);
    out.push(line[0]);
    let mut left = step;
    for pair in line.windows(2) {
        let long = pair[0].distance(pair[1]);
        while left <= long {
            out.push(pair[0].lerp(pair[1], left / long));
            left += step;
        }
        left -= long;
    }
    // Rounding decides whether the end was reached.
    let end = line[line.len() - 1];
    if out[out.len() - 1].distance(end) > 0.5 * step {
        out.push(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_river_bends_and_leaves_lakes_at_every_age() {
        for picture in LIFE.iter() {
            let course = &picture.course;
            let long: f64 = course.windows(2).map(|p| p[0].distance(p[1])).sum();
            assert!(
                (1.5..4.0).contains(&(long / LONG)),
                "{} times as long as straight",
                long / LONG
            );
            assert!(course.iter().all(|p| p.y.abs() < ROOM[1] + 3.0));
            // They silt up, so only a few are left at any time.
            assert!(picture.lakes.len() > 2, "{} lakes", picture.lakes.len());
        }
    }
}
