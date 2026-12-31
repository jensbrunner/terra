// What grows or lies where. The ground colours itself with this and the planter plants by it.
//!include noise
//!include season

struct Place {
    height: f32, steep: f32, crease: f32, water: f32,
    climate: Climate, soil: Soil, base: f32,
    broad: f32, patches: f32, small: f32,   // slow, medium and quick variation around zero
};

// The painted masks repeat every 512 m, which lines trees up in rows. This never repeats: x varies
// over a kilometre or so, y over several. `up` is the direction from the planet's centre.
// Bent sine waves, because this runs for every pixel of ground.
fn stray(up: vec3f) -> vec2f {
    let b = up * (RADIUS / 900.0);
    let slow = sin(b + 1.9 * sin(b.yzx * 0.73 + vec3f(0.0, 2.0, 4.0)));
    let a = up.zxy * (RADIUS / 210.0) + slow * 1.5;
    let quick = sin(a + 1.7 * sin(a.yzx * 1.37));
    let s = dot(slow, vec3f(0.22));
    return vec2f(dot(quick, vec3f(0.14)) + s * 0.4, s);
}
fn broad_of(mask: f32, s: vec2f) -> f32 { return mask * 0.55 + s.y * 0.28; }
fn patches_of(mask: f32, broad: f32, s: vec2f) -> f32 { return mask * 0.55 + s.x * 0.45 + broad * 0.5; }

struct Cover {
    temperature: f32, cold: f32, dry: f32, arid: f32,
    rock: f32, scree: f32, growth: f32, wooded: f32, shore: f32, bank: f32, snow: f32, iced: f32, sand: f32, hay: f32,
    stone: vec3f, earth: vec3f, turf: vec3f, leaves: vec3f,
};

// Creases run from -1 to 1; `terrain.wgsl` marks ice with 3.
// It marks sand with -2 at the foot of a dune to -3 on its crest.
fn sand_at(crease: f32) -> f32 { return smoothstep(-1.3, -1.9, crease); }
fn heap_at(crease: f32) -> f32 { return clamp(-crease - 2.0, 0.0, 1.0); }
fn iced_at(crease: f32) -> f32 { return smoothstep(1.5, 2.5, crease); }

// Whether snow stays: it slides off faces, gathers in gullies and lies on ledges.
fn clings(s: Place) -> f32 {
    return 1.0 - smoothstep(0.13, 0.27, s.steep + s.small * 0.22 + s.patches * 0.06 + clamp(s.crease, -1.0, 1.0) * 0.035);
}

fn cover_at(place: Place) -> Cover {
    var c: Cover;
    var s = place;
    c.iced = iced_at(s.crease);
    c.sand = sand_at(s.crease);
    let free = (1.0 - c.iced) * (1.0 - c.sand);
    s.crease = select(s.crease, 0.0, c.iced > 0.0 || s.crease < -1.2);
    let wet = s.climate.rain;
    c.temperature = s.climate.warmth - LAPSE * (s.height - max(s.base, 0.0));
    let bare = s.steep + s.small * 0.10 + s.broad * 0.06 + s.crease * 0.02;
    c.arid = 1.0 - smoothstep(0.2, 0.9, wet);
    c.cold = smoothstep(4.0, -4.0, c.temperature + s.patches * 4.0);
    c.rock = smoothstep(mix(mix(0.25, 0.16, c.arid), 0.13, c.cold), mix(mix(0.36, 0.28, c.arid), 0.24, c.cold), bare);
    c.scree = smoothstep(0.12, 0.24, bare) * (1.0 - c.rock) * max(max(c.cold, c.arid * 0.6), 0.18);
    c.growth = clamp((s.soil.trees + s.soil.grass) * 1.3 + s.patches * 0.5 - s.crease * 0.10, 0.0, 1.0)
        * smoothstep(-6.0, 1.0, c.temperature) * (1.0 - c.scree);
    c.shore = (1.0 - smoothstep(2.0, 6.0, s.height + s.small * 5.0)) * (1.0 - c.rock);
    c.bank = smoothstep(-0.9, -0.1, s.water) * (1.0 - c.rock);
    c.wooded = smoothstep(0.30, 0.55, s.soil.trees * 1.05 + s.patches * 1.1 - s.crease * 0.30 + s.small * 0.25)
        * smoothstep(1.5, 5.5, c.temperature + s.small * 6.0) * (1.0 - smoothstep(0.24, 0.36, s.steep + s.small * 0.10))
        * (1.0 - c.shore) * (1.0 - c.bank);
    c.rock *= free;
    c.scree *= free;
    c.growth *= free;
    c.wooded *= free;
    c.shore *= free;
    c.bank *= free;
    c.snow = clamp(smoothstep(-2.0, -6.0, c.temperature + s.patches * 5.0 + s.crease * 1.5)
        * clings(s), 0.0, 1.0);

    // Colours, linear.
    let warm = smoothstep(0.35, 0.75, s.soil.hardness + s.broad * 0.6);
    c.stone = mix(vec3f(0.185, 0.183, 0.182), mix(vec3f(0.228, 0.210, 0.188), vec3f(0.300, 0.205, 0.140), c.arid), warm);
    // Where it rains and is not too cold, lichen and moss darken the rock and green it in patches.
    let overgrown = (1.0 - c.arid) * smoothstep(-2.0, 6.0, c.temperature);
    c.stone = mix(c.stone, vec3f(0.108, 0.118, 0.060), overgrown * smoothstep(0.02, 0.28, s.small * 1.1 + s.patches * 0.35 + 0.10 - s.steep * 0.25) * 0.75);
    c.dry = 1.0 - smoothstep(0.12, 0.95, wet + s.patches * 0.3);
    // Provinces: dark lava plains, red sandstone, ochre, pale sand and salt.
    let province = s.soil.hardness + s.broad * 0.25;
    var dust = mix(vec3f(0.120, 0.088, 0.070), vec3f(0.300, 0.140, 0.072), smoothstep(0.16, 0.34, province));
    dust = mix(dust, vec3f(0.330, 0.215, 0.120), smoothstep(0.36, 0.52, province));
    dust = mix(dust, vec3f(0.440, 0.360, 0.235), smoothstep(0.58, 0.82, province));
    c.earth = mix(vec3f(0.115, 0.080, 0.050), dust, c.dry);
    // Dunes are of one sand, cleaner and warmer than the ground they lie on.
    let grain = mix(mix(vec3f(0.460, 0.205, 0.082), vec3f(0.500, 0.290, 0.140), smoothstep(0.25, 0.50, province)), vec3f(0.560, 0.430, 0.280), smoothstep(0.55, 0.85, province));
    c.earth = mix(c.earth, grain, max(c.sand, 0.55 * c.arid * c.dry * smoothstep(7.0, 13.0, c.temperature)));
    let lush = mix(vec3f(0.060, 0.096, 0.021), vec3f(0.088, 0.100, 0.034), smoothstep(9.0, 1.0, c.temperature));
    // Green, then olive, then straw as it gets drier.
    let straw = clamp(c.dry * 1.5 - 0.5 + s.patches * 0.5, 0.0, 1.0);
    c.turf = mix(mix(lush, vec3f(0.122, 0.130, 0.035), min(straw * 2.0, 1.0)), vec3f(0.190, 0.158, 0.070), max(straw * 2.0 - 1.0, 0.0));
    // Here and there the grass has been left to stand and has gone to seed.
    c.hay = smoothstep(0.00, 0.12, s.patches * 0.75 - s.broad * 0.9 + s.small * 0.25 - 0.07 + 0.12 * c.dry) * smoothstep(0.35, 0.7, c.growth)
        * (1.0 - c.wooded) * (1.0 - c.rock) * (1.0 - c.shore) * smoothstep(2.0, 6.0, c.temperature) * (1.0 - smoothstep(0.10, 0.18, s.steep));
    c.turf = mix(c.turf, vec3f(0.235, 0.178, 0.070), c.hay * 0.62);
    c.leaves = mix(vec3f(0.024, 0.040, 0.018), vec3f(0.048, 0.072, 0.020), smoothstep(6.0, 17.0, c.temperature + s.patches * 8.0));
    return c;
}

// The same place at this time of year.
fn cover_now(annual: Cover, s: Place, up: vec3f) -> Cover {
    var c = annual;
    let y = season_at(up, c.temperature);
    let crease = select(s.crease, 0.0, c.iced > 0.0 || c.sand > 0.0);
    c.snow = clamp(snow_in(y.air + s.patches * 5.0 + crease * 1.5)
        * clings(s), 0.0, 1.0);
    let mixed = clamp(0.5 + s.patches * 0.9 + s.small * 0.5, 0.0, 1.0);
    c.leaves = leaves_now(c.leaves, y, needles_at(c.temperature + s.patches * 7.0), mixed);
    c.turf = straw_now(c.turf, y, c.temperature);
    return c;
}
