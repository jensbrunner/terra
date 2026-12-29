//! Flat maps of a planet's life: `life SEED GRID UNTIL EVERY OUT`.
use glam::Vec3;
use std::time::Instant;
use terra_core::{
    planet::Planet,
    record::{Moment, Packed},
};

const W: usize = 720;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: usize| a.get(i).map_or(d, |v| v.parse().expect("number"));
    let (seed, n, until, every) = (num(0, 7), num(1, 128), num(2, 4500), num(3, 250));
    let out = a
        .get(4)
        .cloned()
        .unwrap_or_else(|| "build/look/life".into());
    std::fs::create_dir_all(&out).expect("folder");
    let mut p = Planet::new(seed as i32, n);
    let began = Instant::now();
    let mut joined = 0;
    for step in 0..=until {
        if step % every == 0 {
            let m = p.moment();
            let packed = Packed::new(&m).len();
            let share = |f: &dyn Fn(usize) -> bool| {
                (0..m.cells.len())
                    .filter(|&i| f(i))
                    .map(|i| p.grid.area[i])
                    .sum::<f32>()
                    / 12.566
                    * 100.0
            };
            let speed = m
                .shells
                .iter()
                .map(|s| s.omega.length() * s.area)
                .sum::<f32>()
                * 637.1;
            println!(
                "{step:4} Myr land {:4.1}% continent {:4.1}% >2km {:4.1}% >4km {:4.1}% peak {:5.0} deep {:4.1}% oldsea {:4.1}% \
                 plates {:2} ({joined} ids) terranes {:3} {speed:3.1} cm/yr {:5.1}°C CO2 {:6.0} ice {:4.1}% trees {:4.1}% {packed} B {:.1} s",
                share(&|i| p.height[i] > 0.0),
                share(&|i| p.plates.felsic[i] > 13.0),
                share(&|i| p.height[i] > 2000.0),
                share(&|i| p.height[i] > 4000.0),
                p.height.iter().copied().fold(0.0, f32::max),
                share(&|i| p.height[i] < -2500.0),
                share(&|i| m.cells[i].age < 255 && m.cells[i].age > 180),
                m.shells.len(),
                p.plates.terranes.len(),
                m.mean_c,
                m.carbon_ppm,
                m.white * 100.0,
                {
                    let (mut a, mut b) = (0.0, 0.0);
                    for i in 0..m.cells.len() {
                        if p.height[i] > 0.0 {
                            a += p.climate.rain[i];
                            b += 1.0;
                        }
                    }
                    print!("rain {:.2} ", a / b);
                    share(&|i| p.climate.trees[i] > 0.4)
                },
                began.elapsed().as_secs_f32()
            );
            draw(&p, &m, &format!("{out}/{step:04}.png"));
        }
        joined = p.plates.plates.iter().map(|q| q.id).max().unwrap_or(0);
        p.step();
    }
}

fn draw(p: &Planet, m: &Moment, path: &str) {
    let mut px = vec![0_u8; W * W * 4];
    for y in 0..W {
        for x in 0..W {
            let half = W / 2;
            let lon = (x as f32 + 0.5) / W as f32 * std::f32::consts::TAU;
            let lat = (0.5 - ((y % half) as f32 + 0.5) / half as f32) * std::f32::consts::PI;
            let at = |lon: f32, lat: f32| {
                Vec3::new(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin())
            };
            let d = at(lon, lat);
            let g = &p.grid;
            let h = g.sample(&p.height, d);
            let e = 0.012;
            let shade = 1.0
                + ((g.sample(&p.height, at(lon + e, lat)) - h)
                    - (g.sample(&p.height, at(lon, lat + e)) - h))
                    * -0.0002;
            let i = g.index(d);
            let c = m.cells[i];
            let mut k = if h < 0.0 {
                mix(
                    [92.0, 150.0, 170.0],
                    [12.0, 30.0, 74.0],
                    (-h / 6000.0).sqrt(),
                )
            } else {
                let bare = mix([190.0, 150.0, 105.0], [130.0, 112.0, 100.0], h / 3500.0);
                let grass = mix(
                    bare,
                    [142.0, 140.0, 78.0],
                    g.sample(&p.climate.grass, d) * 1.2,
                );
                mix(
                    grass,
                    [44.0, 76.0, 40.0],
                    g.sample(&p.climate.trees, d) * 1.2,
                )
            };
            k = mix(k, [236.0, 242.0, 246.0], g.sample(&p.climate.ice, d) / 60.0);
            if y >= half {
                let id = m.shells[c.plate as usize].id.wrapping_mul(2_654_435_761);
                k = mix(
                    k,
                    [
                        (id >> 24) as f32,
                        ((id >> 16) & 255) as f32,
                        ((id >> 8) & 255) as f32,
                    ],
                    0.45,
                );
                k = match c.edge / 32 {
                    1 => [255.0, 220.0, 60.0],
                    2 => [60.0, 120.0, 255.0],
                    3 => [255.0, 50.0, 40.0],
                    _ => k,
                };
            }
            for j in 0..3 {
                px[(y * W + x) * 4 + j] = (k[j] * shade.clamp(0.5, 1.5)).clamp(0.0, 255.0) as u8;
            }
            px[(y * W + x) * 4 + 3] = 255;
        }
    }
    let mut e = png::Encoder::new(
        std::fs::File::create(path).expect("file"),
        W as u32,
        W as u32,
    );
    e.set_color(png::ColorType::Rgba);
    e.set_compression(png::Compression::Fast);
    e.write_header()
        .and_then(|mut w| w.write_image_data(&px))
        .expect("png");
}
