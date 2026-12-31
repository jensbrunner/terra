// What the time of year and the ice ages do to a place. The maps hold the mean of mild years, and
// planting goes by them alone; this is laid over the picture, so nothing has to be planted anew.
//!include scene

// Degrees an ice age takes away, most of them near the poles.
fn chill_at(up: vec3f) -> f32 { return frame.year.z * (0.5 + 0.8 * abs(up.z)); }

struct Season {
    air: f32,                       // degrees now, as far as snow is concerned
    turning: f32, bare: f32,        // leaves in autumn colours, leaves gone; 0..1
};

// `temperature` is the mean of the year, any ice age included.
fn season_at(up: vec3f, temperature: f32) -> Season {
    let side = select(-1.0, 1.0, up.z > 0.0) * smoothstep(0.15, 0.75, abs(up.z));
    let summer = frame.year.x * side;
    // Peaks keep some of their snow through the summer.
    return Season(temperature + summer * select(17.0, 4.0, summer > 0.0),
        smoothstep(0.30, 0.85, frame.year.y * side), smoothstep(0.35, 0.80, -summer));
}

// Snow lying on open, level ground, before `patches` of -0.5..0.5 break its edge.
fn snow_in(air: f32) -> f32 { return smoothstep(-2.0, -6.0, air); }

// The colour of leaves now. `luck` is a random number of the tree, `needles` 1 for an evergreen.
fn leaves_now(color: vec3f, s: Season, needles: f32, luck: f32) -> vec3f {
    let gold = mix(vec3f(0.200, 0.115, 0.016), vec3f(0.150, 0.036, 0.012), smoothstep(0.35, 0.95, luck));
    let change = clamp(s.turning * 1.6 - luck * 0.6, 0.0, 1.0) * (1.0 - needles);
    let c = mix(color, gold, change * 0.85);
    let twigs = mix(c, vec3f(0.062, 0.050, 0.040), s.bare * (1.0 - needles) * 0.85);
    return mix(twigs, vec3f(0.55, 0.60, 0.66), snow_in(s.air) * 0.30);
}
// Heat keeps its leaves all year; so does the taiga.
fn needles_at(temperature: f32) -> f32 { return max(1.0 - smoothstep(5.0, 10.0, temperature), smoothstep(15.0, 19.0, temperature)); }
const SPRUCE: u32 = 0u;
const PINE: u32 = 4u;
const BIRCH: u32 = 5u;
fn evergreen(kind: u32) -> bool { return kind == SPRUCE || kind == PINE; }
fn straw_now(color: vec3f, s: Season, temperature: f32) -> vec3f {
    return mix(color, vec3f(0.150, 0.120, 0.058), max(s.bare, s.turning * 0.5) * 0.65 * (1.0 - smoothstep(15.0, 19.0, temperature)));
}
