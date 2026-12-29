// What the channels of the planet's maps hold; `carve.rs` has the same names.

// Weights of the four cells around a point in a uniform cubic B-spline.
fn cubic(t: f32) -> vec4f {
    let s = 1.0 - t;
    return vec4f(s * s * s, 3.0 * t * t * t - 6.0 * t * t + 4.0,
        3.0 * s * s * s - 6.0 * s * s + 4.0, t * t * t) / 6.0;
}

struct Climate {
    warmth: f32,                     // yearly mean, °C
    rain: f32,                       // metres a year
    shaped: f32,                     // how far ice has shaped the land, 0..1
    relief: f32,                     // mountainousness, 0..1
};

struct Soil {
    trees: f32,                      // cover, 0..1
    grass: f32,
    ice: f32,                        // thickness, metres
    hardness: f32,                   // of the rock, 0..1
};

fn climate_of(v: vec4f) -> Climate { return Climate(v.x, v.y, v.z, v.w); }
fn soil_of(v: vec4f) -> Soil { return Soil(v.x, v.y, v.z, v.w); }
fn climate_texel(c: Climate) -> vec4f { return vec4f(c.warmth, c.rain, c.shaped, c.relief); }
fn soil_texel(s: Soil) -> vec4f { return vec4f(s.trees, s.grass, s.ice, s.hardness); }
