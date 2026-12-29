// The planted trees again, painted on ground too far away to plant.
// Runs the rule of plant.wgsl for the cells a ray passes over, so every tree keeps its place, size
// and colour when the painted one gives way to the planted one. Change both files together.

const PLANTED: f32 = 3300.0;         // where the last planted tree ends, metres
const CELLS: i32 = 64;               // cells along one side of a planted tile
const PLANTED_TILES: f32 = 16384.0;  // planted tiles along one side of a cube face

struct Crown { found: bool, normal: vec3f, color: vec3f, deep: f32 };

// Height, middle of the crown, half width and half height of the crown, as shares of the height.
const SHAPES: array<vec4f, 4> = array<vec4f, 4>(
    vec4f(17.0, 0.46, 0.15, 0.46), vec4f(13.5, 0.64, 0.36, 0.33),
    vec4f(8.5, 0.72, 0.42, 0.26), vec4f(17.0, 0.64, 0.33, 0.35));

// `toward` points from the ground to the eye. `sunk` is how much of the trees the raised ground hides.
fn crown_at(t: Tile, angle: vec2f, q: vec3f, up: vec3f, n: vec3f, toward: vec3f, distance: f32, c: Cover, patches: f32, sunk: f32) -> Crown {
    var best = Crown(false, n, vec3f(0.0), 0.0);
    let tiles_across = round(QUARTER_PI / t.half);
    let grassy = c.growth * (1.0 - c.rock) * (1.0 - c.shore) * (1.0 - c.bank);
    let odds = max(c.wooded * 0.93, 0.012 * grassy * smoothstep(3.0, 9.0, c.temperature));
    if (tiles_across > PLANTED_TILES || odds < 0.001) { return best; }
    // Whole numbers for the cell, a small fraction for the place in it: exact anywhere on the planet.
    let across = CELLS * i32(PLANTED_TILES / tiles_across);
    let corner = vec2<i32>(round((vec2f(t.au, t.av) / QUARTER_PI * 0.5 + 0.5) * tiles_across - 0.5)) * across;
    let here = (angle / t.half * 0.5 + 0.5) * f32(across);
    let reach = t.half * 0.125;
    let cells = f32(across) / 16.0;
    let eu = (sphere_offset(t, angle + vec2f(reach, 0.0)) - q) / cells;
    let ev = (sphere_offset(t, angle + vec2f(0.0, reach)) - q) / cells;
    // The ground below the ray while it climbs to the treetops, in cells.
    let climb = toward * (15.0 * (1.0 - sunk) + 1.0) / max(dot(toward, n), 0.14);
    let uu = dot(eu, eu);
    let vv = dot(ev, ev);
    let uv = dot(eu, ev);
    let along = vec2f(dot(climb, eu) * vv - dot(climb, ev) * uv, dot(climb, ev) * uu - dot(climb, eu) * uv) / (uu * vv - uv * uv);
    let steps = i32(clamp(ceil(length(along) * 0.7 - 0.2), 0.0, 5.0));
    let vigour = smoothstep(1.0, 9.0, c.temperature) * mix(0.55, 1.0, c.wooded);
    var nearest = 0.0;
    // From the treetops down, so the first crown found hides the rest.
    for (var k = steps; k >= 0 && !best.found; k--) {
        let first = vec2<i32>(floor(here + along * (f32(k) + 0.25) / (f32(steps) + 0.5) - 0.5));
        for (var i = 0; i < 4; i++) {
            let cell = first + vec2(i & 1, i >> 1u);
            let whole = corner + cell;
            let key = vec3<i32>((whole >> vec2(6u)) * 128 + (whole & vec2(63)), i32(t.face * 8u));
            let h = hash3(key);
            if (h.z > odds || distance < PLANTED * mix(0.55, 1.0, h.x)) { continue; }
            let r = hash3(key + 7919);
            let warm = c.temperature + patches * 7.0 + (r.y - 0.5) * 4.0;
            var kind = select(1u, 3u, r.z > 0.72);
            if (warm < 9.0) { kind = 0u; }
            if (c.arid + c.dry * 0.6 + (r.y - 0.5) * 0.3 > 0.55 && warm > 13.0) { kind = 2u; }
            let shape = SHAPES[kind];
            let size = mix(0.45, 1.0, vigour) * mix(0.62, 1.28, r.y * r.y * 0.6 + r.x * 0.4) * shape.x;
            let off = vec2f(cell) + 0.05 + 0.9 * h.xy - here;
            var foot = eu * off.x + ev * off.y;
            foot -= up * dot(foot, n) / max(dot(up, n), 0.3);
            // Squeeze the crown into a ball and look for the ray's way through it.
            let wide = size * shape.z;
            let squeeze = shape.z / shape.w - 1.0;
            var middle = foot + up * size * shape.y * (1.0 - sunk);
            middle += up * dot(middle, up) * squeeze;
            let ray = normalize(toward + up * dot(toward, up) * squeeze);
            let s = dot(middle, ray);
            let miss = dot(middle, middle) - s * s;
            if (miss > wide * wide) { continue; }
            let at = s + sqrt(wide * wide - miss);
            if (at <= max(nearest, 0.0)) { continue; }
            nearest = at;
            let ball = (ray * at - middle) / wide;
            var color = c.leaves * vec3f(1.12, 1.08, 1.0) * mix(0.75, 1.3, r.x);
            if (kind == 0u) { color *= vec3f(0.72, 0.80, 0.95); }
            if (kind == 2u) { color = mix(color, vec3f(0.085, 0.088, 0.035), 0.6); }
            color = leaves_now(color, season_at(up, c.temperature), select(needles_at(c.temperature), 1.0, kind == 0u), h.x);
            best = Crown(true, normalize(ball + up * dot(ball, up) * squeeze), color, 0.5 - 0.5 * dot(ball, up));
        }
    }
    return best;
}
