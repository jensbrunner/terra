// How deep a place lies in a cloud, as it is stored: in units of SKIN, below the smooth outer hull.

const SKIN: f32 = 190.0;             // metres over which noise eats into a cloud

// Share of a stretch that is cloud after the noise has eaten, about.
fn filled(deep: f32) -> f32 { return smoothstep(0.1, 0.6, deep); }
