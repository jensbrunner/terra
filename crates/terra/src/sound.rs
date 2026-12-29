//! Everything one hears, made from noise and a few tones as it plays; there are no recordings.
//!
//! The app says every frame what is around the listener (`Scene`), and `Synth` glides toward it.

use std::{
    f32::consts::TAU,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// How loud each thing is, 0..1, and from which side it comes, -1 left to 1 right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scene {
    pub volume: f32,
    /// Moving air: a breeze below 0.3, a gale at 1.
    pub wind: f32,
    pub leaves: f32,
    pub surf: f32,
    pub surf_side: f32,
    pub river: f32,
    pub river_side: f32,
    pub birds: f32,
    pub crickets: f32,
    /// Lava and boiling seas.
    pub rumble: f32,
    /// Steps taken since the start; every new one is heard.
    pub steps: u32,
    pub ground: Tread,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tread {
    #[default]
    Grass,
    Sand,
    Snow,
    Stone,
}

struct Random(u32);

impl Random {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.0
    }

    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }

    fn noise(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

/// State-variable filter; stable while its frequency moves.
#[derive(Clone, Copy, Default)]
struct Filter {
    a: f32,
    b: f32,
}

impl Filter {
    /// Low and band parts of `x` around `hz`; higher `ring` is narrower.
    fn run(&mut self, x: f32, hz: f32, ring: f32, rate: f32) -> [f32; 2] {
        let g = (std::f32::consts::PI * (hz / rate).min(0.45)).tan();
        let k = 1.0 / ring;
        let v1 = (self.a + g * (x - self.b)) / (1.0 + g * (g + k));
        let v2 = self.b + g * v1;
        self.a = 2.0 * v1 - self.a;
        self.b = 2.0 * v2 - self.b;
        [v2, v1 * k]
    }
}

/// A value that wanders smoothly between 0 and 1.
#[derive(Clone, Copy, Default)]
struct Drift {
    from: f32,
    to: f32,
    t: f32,
}

impl Drift {
    fn next(&mut self, hz: f32, rate: f32, random: &mut Random) -> f32 {
        self.t += hz / rate;
        if self.t >= 1.0 {
            self.t -= 1.0;
            self.from = self.to;
            self.to = random.unit();
        }
        let s = self.t * self.t * (3.0 - 2.0 * self.t);
        self.from + (self.to - self.from) * s
    }
}

/// One breaker, from the first hiss to the last foam running back.
#[derive(Clone, Copy, Default)]
struct Breaker {
    age: f32,
    life: f32,
    size: f32,
    side: f32,
    filter: Filter,
}

/// A phrase of a few whistled notes.
#[derive(Clone, Copy, Default)]
struct Bird {
    wait: f32,
    note: f32,
    length: f32,
    gap: f32,
    left: u32,
    pitch: f32,
    sweep: f32,
    trill: f32,
    loud: f32,
    side: f32,
    phase: f32,
}

#[derive(Clone, Copy, Default)]
struct Drop {
    age: f32,
    hz: f32,
    loud: f32,
    phase: f32,
}

pub struct Synth {
    rate: f32,
    random: Random,
    now: Scene,
    gust: Drift,
    flutter: [Drift; 2],
    wind: [Filter; 2],
    howl: [Filter; 2],
    leaves: [Filter; 2],
    roar: [Filter; 2],
    breakers: [Breaker; 3],
    stream: [Filter; 4],
    swirl: Drift,
    drops: [Drop; 5],
    birds: [Bird; 4],
    cricket: [f32; 2],
    rumble: [Filter; 2],
    heave: Drift,
    step: f32,
    foot: bool,
    tread: [Filter; 2],
}

impl Synth {
    pub fn new(rate: f32) -> Self {
        let mut random = Random(0x9e37_79b9);
        let mut birds = [Bird::default(); 4];
        for bird in &mut birds {
            bird.wait = random.between(0.5, 7.0);
        }
        let mut breakers = [Breaker::default(); 3];
        for (k, wave) in breakers.iter_mut().enumerate() {
            wave.life = 9.0;
            wave.size = 0.8;
            wave.age = 3.0 * k as f32;
        }
        Self {
            rate,
            random,
            now: Scene::default(),
            gust: Drift::default(),
            flutter: Default::default(),
            wind: Default::default(),
            howl: Default::default(),
            leaves: Default::default(),
            roar: Default::default(),
            breakers,
            stream: Default::default(),
            swirl: Drift::default(),
            drops: Default::default(),
            birds,
            cricket: [0.0; 2],
            rumble: Default::default(),
            heave: Drift::default(),
            step: 9.0,
            foot: false,
            tread: Default::default(),
        }
    }

    /// The next left and right sample.
    pub fn next(&mut self, goal: &Scene) -> [f32; 2] {
        let rate = self.rate;
        let dt = 1.0 / rate;
        // Everything fades over about a third of a second, so nothing clicks.
        let ease = 3.0 * dt;
        let now = &mut self.now;
        for (value, goal) in [
            (&mut now.volume, goal.volume),
            (&mut now.wind, goal.wind),
            (&mut now.leaves, goal.leaves),
            (&mut now.surf, goal.surf),
            (&mut now.surf_side, goal.surf_side),
            (&mut now.river, goal.river),
            (&mut now.river_side, goal.river_side),
            (&mut now.birds, goal.birds),
            (&mut now.crickets, goal.crickets),
            (&mut now.rumble, goal.rumble),
        ] {
            *value += (goal - *value) * ease;
        }
        if goal.steps != now.steps {
            now.steps = goal.steps;
            now.ground = goal.ground;
            self.step = 0.0;
            self.foot = !self.foot;
        }
        let now = self.now;
        let random = &mut self.random;
        let white = [random.noise(), random.noise()];
        let mut out = [0.0_f32; 2];

        // Wind: noise under a lid that opens with every gust, and a faint howl when it is strong.
        let gust = self.gust.next(0.23, rate, random);
        let blow = now.wind * (0.45 + 0.75 * gust);
        if now.wind > 0.001 {
            for k in 0..2 {
                let low = self.wind[k].run(white[k], 110.0 + 620.0 * blow, 0.6, rate)[0];
                let howl = self.howl[k].run(
                    white[1 - k],
                    330.0 + 260.0 * gust + 30.0 * k as f32,
                    9.0,
                    rate,
                )[1];
                out[k] += low * blow * 0.95 + howl * (blow - 0.35).max(0.0) * 0.55;
            }
        }
        if now.leaves > 0.001 {
            for k in 0..2 {
                let shiver = self.flutter[k].next(3.1, rate, random);
                let hiss = self.leaves[k].run(white[k], 3100.0 + 1500.0 * gust, 0.7, rate)[1];
                out[k] +=
                    hiss * now.leaves * (0.25 + 0.75 * gust * gust) * (0.6 + 0.4 * shiver) * 0.30;
            }
        }

        if now.surf > 0.001 {
            let side = pan(now.surf_side * 0.7);
            for k in 0..2 {
                let far = self.roar[k].run(white[k], 260.0, 0.6, rate)[0];
                out[k] += far * now.surf * 0.42 * side[k];
            }
            for wave in &mut self.breakers {
                wave.age += dt;
                if wave.age >= wave.life {
                    *wave = Breaker {
                        life: random.between(7.5, 11.5),
                        size: random.between(0.45, 1.0),
                        side: random.between(-0.6, 0.6),
                        filter: wave.filter,
                        ..Default::default()
                    };
                }
                let t = wave.age / wave.life;
                // It gathers, topples, and hisses away up the sand.
                let swell = (t / 0.26).min(1.0).powi(3);
                let fade = (1.0 - ((t - 0.26) / 0.74).max(0.0)).powi(2);
                let lid = 260.0 + 3600.0 * swell * fade * wave.size;
                let water = wave.filter.run(random.noise(), lid, 0.55, rate)[0];
                let at = pan((now.surf_side + wave.side).clamp(-0.9, 0.9));
                for k in 0..2 {
                    out[k] += water * swell * fade * wave.size * now.surf * 0.62 * at[k];
                }
            }
        }

        if now.river > 0.001 {
            let swirl = self.swirl.next(2.3, rate, random);
            let at = pan(now.river_side * 0.7);
            for k in 0..2 {
                let low = self.stream[k].run(white[k], 420.0 + 160.0 * swirl, 0.9, rate)[1];
                let high =
                    self.stream[k + 2].run(white[1 - k], 1500.0 - 350.0 * swirl, 0.8, rate)[1];
                out[k] += (low * 0.55 + high * 0.20 * (0.6 + 0.4 * swirl)) * now.river * at[k];
            }
            for (k, drop) in self.drops.iter_mut().enumerate() {
                drop.age += dt;
                if drop.age > 0.09 && random.unit() < 9.0 * dt {
                    *drop = Drop {
                        hz: random.between(420.0, 1500.0),
                        loud: random.unit().powi(2),
                        ..Default::default()
                    };
                }
                let fade = (-drop.age * 55.0).exp() * (drop.age * 900.0).min(1.0);
                drop.phase = (drop.phase + drop.hz * (1.0 + 4.0 * drop.age) * dt).fract();
                let tone = (drop.phase * TAU).sin() * fade * drop.loud * now.river * 0.10;
                out[k % 2] += tone * at[k % 2];
                out[1 - k % 2] += tone * 0.4 * at[1 - k % 2];
            }
        }

        if now.birds > 0.001 {
            for bird in &mut self.birds {
                if bird.wait > 0.0 {
                    bird.wait -= dt;
                    if bird.wait <= 0.0 {
                        bird.left = 2 + (random.unit() * 6.0) as u32;
                        bird.pitch = random.between(2300.0, 4700.0);
                        bird.sweep = random.between(-0.28, 0.30);
                        bird.trill = if random.unit() < 0.4 {
                            random.between(18.0, 34.0)
                        } else {
                            0.0
                        };
                        bird.length = random.between(0.06, 0.19);
                        bird.gap = random.between(0.04, 0.16);
                        bird.loud = random.between(0.12, 1.0).powi(2);
                        bird.side = random.between(-0.9, 0.9);
                        bird.note = 0.0;
                    }
                    continue;
                }
                bird.note += dt;
                let t = bird.note / bird.length;
                if t < 1.0 {
                    let wobble = 1.0 + 0.05 * (bird.note * bird.trill * TAU).sin();
                    let hz = bird.pitch * (1.0 + bird.sweep * t) * wobble;
                    bird.phase = (bird.phase + hz * dt).fract();
                    let shape = (t * std::f32::consts::PI).sin().powi(2);
                    let a = bird.phase * TAU;
                    let tone = (a.sin() + 0.12 * (2.0 * a).sin()) * shape * bird.loud;
                    let at = pan(bird.side);
                    for k in 0..2 {
                        out[k] += tone * now.birds * 0.115 * at[k];
                    }
                } else if bird.note > bird.length + bird.gap {
                    bird.note = 0.0;
                    bird.left -= 1;
                    bird.pitch *= random.between(0.92, 1.09);
                    if bird.left == 0 {
                        bird.wait = random.between(1.5, 11.0);
                    }
                }
            }
        }

        if now.crickets > 0.001 {
            for (k, clock) in self.cricket.iter_mut().enumerate() {
                *clock = (*clock + dt / [1.03, 1.27][k]).fract();
                // Three short rasps, then a rest.
                let rasp = (*clock * 11.0).fract();
                let on = if *clock < 3.0 / 11.0 {
                    (rasp * std::f32::consts::PI).sin().powi(2)
                } else {
                    0.0
                };
                let hz = [4150.0, 4480.0][k];
                let phase = (*clock * [1.03, 1.27][k] * hz).fract();
                let tone = (phase * TAU).sin() * on * now.crickets * 0.048;
                out[k] += tone;
                out[1 - k] += tone * 0.45;
            }
        }

        if now.rumble > 0.001 {
            let heave = self.heave.next(0.6, rate, random);
            for k in 0..2 {
                let deep = self.rumble[k].run(white[k], 55.0 + 60.0 * heave, 1.1, rate)[0];
                out[k] += deep * now.rumble * (0.5 + heave) * 1.5;
            }
        }

        if self.step < 0.35 {
            self.step += dt;
            let t = self.step;
            // Heel, then toe; how long and how bright it is depends on what one treads on.
            let (hz, ring, decay, loud) = match now.ground {
                Tread::Grass => (900.0, 0.6, 26.0, 0.10),
                Tread::Sand => (520.0, 0.5, 20.0, 0.13),
                Tread::Snow => (1900.0, 1.1, 17.0, 0.12),
                Tread::Stone => (1300.0, 1.6, 60.0, 0.13),
            };
            let toe = (t - 0.075).max(0.0);
            let shape = (-t * decay).exp() * (t * 500.0).min(1.0)
                + 0.6 * (-toe * decay).exp() * (toe * 300.0).min(1.0);
            // Snow creaks grain by grain.
            let grain = if now.ground == Tread::Snow && random.unit() > 0.35 {
                0.2
            } else {
                1.0
            };
            let sole = self.tread[0].run(white[0] * grain, hz, ring, rate)[1];
            let thud = self.tread[1].run(white[1], 95.0, 0.9, rate)[0];
            let step = (sole + thud * 1.1) * shape * loud;
            let near = if self.foot { [1.0, 0.75] } else { [0.75, 1.0] };
            for k in 0..2 {
                out[k] += step * near[k];
            }
        }

        // A soft ceiling, so that a gale by the sea cannot clip.
        out.map(|x| (x * now.volume * 1.5).tanh() * 0.9)
    }
}

fn pan(side: f32) -> [f32; 2] {
    let a = (side + 1.0) * std::f32::consts::FRAC_PI_4;
    [
        a.cos() * std::f32::consts::SQRT_2,
        a.sin() * std::f32::consts::SQRT_2,
    ]
}

/// The way out to the loudspeakers. Without any, the planet is silent.
pub struct Speaker {
    scene: Arc<Mutex<Scene>>,
    lost: Arc<AtomicBool>,
    stream: Option<cpal::Stream>,
    /// Seconds until another attempt.
    wait: f64,
}

impl Speaker {
    pub fn new() -> Self {
        Self {
            scene: Arc::default(),
            lost: Arc::default(),
            stream: None,
            wait: 0.0,
        }
    }

    /// Say what is around the listener now. Finds the loudspeakers again if they were unplugged.
    pub fn play(&mut self, scene: Scene, dt: f64) {
        if let Ok(mut shared) = self.scene.lock() {
            *shared = scene;
        }
        if self.lost.swap(false, Ordering::Relaxed) {
            self.stream = None;
            self.wait = 2.0;
        }
        if self.stream.is_none() {
            self.wait -= dt;
            if self.wait <= 0.0 {
                self.wait = 10.0;
                self.stream = self.open();
            }
        }
    }

    fn open(&self) -> Option<cpal::Stream> {
        let device = cpal::default_host().default_output_device()?;
        let config = device.default_output_config().ok()?;
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => self.run::<f32>(&device, config.into()),
            cpal::SampleFormat::I16 => self.run::<i16>(&device, config.into()),
            cpal::SampleFormat::I32 => self.run::<i32>(&device, config.into()),
            _ => return None,
        }?;
        stream.play().ok()?;
        println!(
            "sound at {} Hz",
            device.default_output_config().ok()?.sample_rate()
        );
        Some(stream)
    }

    fn run<T: cpal::SizedSample + cpal::FromSample<f32>>(
        &self,
        device: &cpal::Device,
        config: cpal::StreamConfig,
    ) -> Option<cpal::Stream> {
        let channels = usize::from(config.channels).max(1);
        let mut synth = Synth::new(config.sample_rate as f32);
        let (shared, lost) = (Arc::clone(&self.scene), Arc::clone(&self.lost));
        let mut scene = Scene::default();
        device
            .build_output_stream(
                config,
                move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                    // Never wait for the app here; the last scene will do.
                    if let Ok(new) = shared.try_lock() {
                        scene = *new;
                    }
                    for frame in data.chunks_mut(channels) {
                        let [left, right] = synth.next(&scene);
                        if channels == 1 {
                            frame[0] = T::from_sample((left + right) * 0.5);
                            continue;
                        }
                        for (k, out) in frame.iter_mut().enumerate() {
                            *out = T::from_sample([left, right, 0.0][k.min(2)]);
                        }
                    }
                },
                move |error: cpal::Error| {
                    use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
                    if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                        lost.store(true, Ordering::Relaxed);
                    }
                },
                None,
            )
            .ok()
    }
}

/// Places to listen to without the window.
pub fn samples() -> Vec<(&'static str, Scene)> {
    let base = Scene {
        volume: 0.7,
        wind: 0.22,
        ..Default::default()
    };
    vec![
        ("beach", Scene { surf: 1.0, ..base }),
        (
            "wood",
            Scene {
                leaves: 0.8,
                birds: 1.0,
                ..base
            },
        ),
        (
            "river",
            Scene {
                river: 1.0,
                leaves: 0.3,
                ..base
            },
        ),
        (
            "night",
            Scene {
                crickets: 1.0,
                wind: 0.12,
                ..base
            },
        ),
        ("summit", Scene { wind: 0.95, ..base }),
        (
            "lava",
            Scene {
                rumble: 1.0,
                wind: 0.0,
                ..base
            },
        ),
        (
            "all",
            Scene {
                volume: 1.0,
                wind: 1.0,
                leaves: 1.0,
                surf: 1.0,
                river: 1.0,
                birds: 1.0,
                crickets: 1.0,
                rumble: 1.0,
                ..base
            },
        ),
    ]
}

/// Write each sample place as a WAV file and print how loud it is and in which bands.
pub fn record(out: &std::path::Path) -> std::io::Result<()> {
    const RATE: u32 = 48_000;
    const SECONDS: u32 = 20;
    std::fs::create_dir_all(out)?;
    println!("place     level   peak    <200  <800   <3k   >3k  quietest..loudest second");
    for (name, scene) in samples() {
        let mut synth = Synth::new(RATE as f32);
        let mut data: Vec<[f32; 2]> = Vec::with_capacity((RATE * SECONDS) as usize);
        for i in 0..RATE * SECONDS {
            let steps = i / (RATE * 6 / 10);
            data.push(synth.next(&Scene { steps, ..scene }));
        }
        let data = &data[RATE as usize..];
        let level = |x: f32| 20.0 * x.max(1e-9).log10();
        let rms = |x: &[[f32; 2]]| {
            (x.iter().map(|s| s[0] * s[0] + s[1] * s[1]).sum::<f32>() / (2 * x.len()) as f32).sqrt()
        };
        let peak = data.iter().flatten().fold(0.0_f32, |m, x| m.max(x.abs()));
        let mut lids = [Filter::default(); 3];
        let mut bands = [0.0_f32; 4];
        for s in data {
            let mut rest = s[0];
            for (k, hz) in [200.0, 800.0, 3000.0].into_iter().enumerate() {
                let low = lids[k].run(s[0], hz, 0.707, RATE as f32)[0];
                let part = low - (s[0] - rest);
                bands[k] += part * part;
                rest = s[0] - low;
            }
            bands[3] += rest * rest;
        }
        let bands = bands.map(|b| level((b / data.len() as f32).sqrt()));
        let seconds: Vec<f32> = data.chunks(RATE as usize).map(rms).collect();
        let quiet = seconds.iter().copied().fold(1.0, f32::min);
        let loud = seconds.iter().copied().fold(0.0, f32::max);
        println!(
            "{name:8} {:5.1} dB {peak:5.2}  {:6.0}{:6.0}{:6.0}{:6.0}  {:5.1}..{:5.1} dB",
            level(rms(data)),
            bands[0],
            bands[1],
            bands[2],
            bands[3],
            level(quiet),
            level(loud),
        );
        let bytes = (data.len() * 4) as u32;
        let mut wav = Vec::with_capacity(bytes as usize + 44);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 4).to_le_bytes());
        wav.extend_from_slice(b"\x04\0\x10\0data");
        wav.extend_from_slice(&bytes.to_le_bytes());
        for x in data.iter().flatten() {
            wav.extend_from_slice(&((x * 32_767.0) as i16).to_le_bytes());
        }
        std::fs::write(out.join(format!("{name}.wav")), wav)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_clips_or_breaks_and_falls_silent() {
        for (name, scene) in samples() {
            let mut synth = Synth::new(48_000.0);
            for i in 0..48_000 * 4 {
                let [a, b] = synth.next(&Scene {
                    steps: i / 20_000,
                    ..scene
                });
                assert!(a.is_finite() && b.is_finite(), "{name}");
                assert!(a.abs() < 0.95 && b.abs() < 0.95, "{name}");
            }
            for _ in 0..48_000 * 4 {
                synth.next(&Scene::default());
            }
            let [a, b] = synth.next(&Scene::default());
            assert!(a.abs() + b.abs() < 1e-3, "{name} rings on");
        }
    }
}
