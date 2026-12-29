//! Lives a planet for as long as asked and tells whether it stays interesting:
//! `life SEED GRID UNTIL EVERY OUT`. Draws a flat map every `EVERY` million years.
use glam::Vec3;
use terra_world::{planet::Planet, record::Moment};

const W: usize = 720;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Lowest, middle and highest value of a life.
fn range(mut v: Vec<f32>) -> String {
    v.sort_by(f32::total_cmp);
    format!("{:6.1} {:6.1} {:6.1}", v[0], v[v.len() / 2], v[v.len() - 1])
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: usize| a.get(i).map_or(d, |v| v.parse().expect("number"));
    let (seed, n, until, every) = (num(0, 7), num(1, 112), num(2, 3000), num(3, 250));
    let out = a
        .get(4)
        .cloned()
        .unwrap_or_else(|| "build/look/life".into());
    std::fs::create_dir_all(&out).expect("folder");
    let mut p = Planet::new(seed as i32, n);
    let names = [
        "land %",
        "over 2 km %",
        "over 4 km %",
        "crust %",
        "largest continent %",
        "continents",
        "plates",
        "speed cm/yr",
        "mean C",
        "ice %",
        "forest % of land",
        "desert % of land",
        "rain m",
        "water km",
        "CO2 ppm",
        "terranes",
        "peak m",
    ];
    let mut life: Vec<Vec<f32>> = vec![Vec::new(); names.len()];
    let mut told = String::new();
    for step in 0..=until {
        if step % 20 == 0 {
            let globe = 12.566_37;
            let share = |f: &dyn Fn(usize) -> bool| {
                (0..p.grid.len())
                    .filter(|&i| f(i))
                    .map(|i| p.grid.area[i])
                    .sum::<f32>()
                    / globe
                    * 100.0
            };
            let dry = |i: usize| p.height[i] > 0.0;
            let land = share(&dry);
            let (largest, count) = p.gathered();
            let rain = (0..p.grid.len())
                .filter(|&i| dry(i))
                .map(|i| p.climate.rain[i] * p.grid.area[i])
                .sum::<f32>();
            let speed = p
                .plates
                .plates
                .iter()
                .map(|q| q.omega.length() as f32 * q.area / globe)
                .sum::<f32>();
            let values = [
                land,
                share(&|i| p.height[i] > 2000.0),
                share(&|i| p.height[i] > 4000.0),
                share(&|i| p.plates.felsic[i] > 20.0),
                largest * 100.0,
                count as f32,
                p.plates.plates.len() as f32,
                speed * 637.1,
                p.climate.mean_c,
                p.climate.white * 100.0,
                share(&|i| p.climate.trees[i] > 0.4) / land * 100.0,
                share(&|i| dry(i) && p.climate.rain[i] < 0.25) / land * 100.0,
                rain / globe / land * 100.0,
                p.water_km(),
                p.climate.carbon_ppm,
                p.plates.terranes.len() as f32,
                p.height.iter().copied().fold(0.0, f32::max),
            ];
            for (all, v) in life.iter_mut().zip(values) {
                all.push(v);
            }
            if step % 100 == 0 {
                told.push(char::from(b'0' + (largest * 9.99) as u8));
            }
        }
        if step % every == 0 {
            draw(&p, &p.moment(), &format!("{out}/{step:05}.png"));
        }
        p.step();
    }
    println!("planet {seed}: lowest, middle and highest over {until} million years");
    for (name, v) in names.iter().zip(life) {
        println!("  {name:20} {}", range(v));
    }
    // Rises when continents gather, falls when they break up.
    println!("  largest continent, tenths, every 100 million years: {told}");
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
