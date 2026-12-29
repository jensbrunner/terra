// One cloud as a solid: its shape is stored, fine noise only eats into its skin.
//!include scene
//!include constants

struct Sheet { @location(0) light: vec4f, @location(1) place: vec4f };
struct Stand {
    eye: vec3f, edge: f32,           // the camera in the box of the cloud, and the size of that, metres
    east: vec3f, floor: f32,         // height of the box's floor above the sea
    north: vec3f, spare: f32,
    up: vec3f, spare2: f32,
};
@group(1) @binding(0) var depth: texture_depth_2d;
@group(2) @binding(0) var body: texture_3d<f32>;
@group(2) @binding(1) var glow: texture_3d<f32>;
@group(2) @binding(2) var detail: texture_3d<f32>;
@group(2) @binding(3) var<uniform> stand: Stand;

const SKIN: f32 = 190.0;             // metres over which noise eats into the body

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

fn forward(c: f32, g: f32) -> f32 {
    return (1.0 - g * g) / (4.0 * PI * pow(1.0 + g * g - 2.0 * g * c, 1.5));
}

fn body_at(p: vec3f) -> vec4f { return textureSampleLevel(body, linear, p / stand.edge, 0.0); }

// Extinction per metre. `v` is the body there, `blur` the metres a pixel spans.
fn thick_at(p: vec3f, v: vec4f, blur: f32) -> f32 {
    if (v.x >= 0.0) { return 0.0; }
    let deep = -v.x / SKIN;
    if (deep > 1.6) { return THICK * v.y; }
    let large = textureSampleLevel(detail, repeat, p / 870.0, log2(max(blur / 6.8, 1.0)));
    var bite = mix(large.r * 0.75, large.g, v.z) * 0.80;
    if (blur < 20.0) {
        let small = textureSampleLevel(detail, repeat, p.yzx / 211.0, log2(max(blur / 1.65, 1.0)));
        bite += (mix(small.r, small.g, v.z) - 0.42) * 0.55 * (1.0 - smoothstep(8.0, 20.0, blur));
    }
    bite = clamp(bite, 0.0, 0.95);
    let left = clamp((deep - bite) / (1.0 - bite), 0.0, 1.0);
    // Heaps have a hard rim, frayed parts a soft one.
    return THICK * v.y * clamp(left * mix(2.5, 9.0, v.z), 0.0, 1.0);
}

fn meet(o: vec3f, d: vec3f) -> vec2f {
    let a = (vec3f(1.0) - o) / d;
    let b = (vec3f(stand.edge - 1.0) - o) / d;
    let lo = min(a, b);
    let hi = max(a, b);
    return vec2f(max(max(lo.x, lo.y), max(lo.z, 0.0)), min(hi.x, min(hi.y, hi.z)));
}

@fragment
fn fragment(in: Screen) -> Sheet {
    let full = vec2<i32>(textureDimensions(depth));
    let pixel = min(vec2<i32>(in.position.xy) * 2, full - 1);
    let steady = (vec2f(pixel) + 0.5 - frame.jitter) / frame.size;
    let ray = view_ray(steady);
    let z = textureLoad(depth, pixel, 0);
    var scene = 6.0e7;
    if (z > 0.0) {
        let clip = frame.view_from_clip * vec4f(steady.x * 2.0 - 1.0, 1.0 - steady.y * 2.0, z, 1.0);
        scene = length(clip.xyz / clip.w);
    }
    let none = Sheet(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(6.0e4, min(scene * 0.001, 6.0e4), 1.0, 1.0));
    let turn = mat3x3f(stand.east, stand.north, stand.up);
    let d = ray * turn;
    let span = meet(stand.eye, d);
    let end = min(span.y, scene);
    if (span.x >= end) { return none; }
    let dither = interleaved(in.position.xy, frame.frame);
    let sun = frame.sun * turn;
    let c = dot(ray, frame.sun);
    let sharp = mix(forward(c, 0.85), forward(c, -0.2), 0.12);
    let round = forward(c, 0.55);
    let wide = forward(c, 0.2);
    let grid = stand.edge;
    // What the ground below throws back up.
    let land = nature_at(face_uv(stand.up).uv, face_uv(stand.up).face);
    let green = clamp(land.soil.trees + land.climate.rain * 0.4, 0.0, 1.0);
    let paint = select(mix(vec3f(0.30, 0.23, 0.15), vec3f(0.07, 0.10, 0.04), green), vec3f(0.03, 0.05, 0.07), land.base < 0.0);
    let bounce = paint * SUN_LIGHT * (sun_through(0.0, sun.z) * max(sun.z, 0.0) + sky_irradiance(0.0, sun.z)) / PI;
    var light = vec3f(0.0);
    var through = 1.0;
    var place = 0.0;
    var t = span.x;
    for (var i = 0; i < 400 && t < end && through > 0.01; i++) {
        var pace = clamp(t * 0.0022, 3.0, 26.0);
        let blur = t * 2.0 / frame.focal;
        let v = body_at(stand.eye + d * t);
        if (v.x > pace) { t += v.x * 0.92; continue; }
        // Deep in, coarser steps do.
        pace *= mix(2.2, 1.0, through);
        let here = t + pace * dither;
        t += pace;
        let p = stand.eye + d * here;
        let w = body_at(p);
        let k = thick_at(p, w, blur);
        if (k <= 1e-5) { t += pace; continue; }
        // Toward the sun: three steps through the real cloud, the rest from the grid.
        let first = max(9.0, blur);
        let q1 = p + sun * first;
        let q2 = p + sun * first * 3.4;
        let q3 = p + sun * first * 9.0;
        let near = thick_at(q1, body_at(q1), blur) * first * 2.0 + thick_at(q2, body_at(q2), 20.0) * first * 3.2
            + thick_at(q3, body_at(q3), 40.0) * first * 7.6;
        let away = textureSampleLevel(glow, linear, (p + sun * first * 12.8) / grid, 0.0);
        let g = textureSampleLevel(glow, linear, p / grid, 0.0);
        let tau = near + away.x;
        let h = (stand.floor + p.z) * 0.001;
        let sunlight = SUN_LIGHT * sun_through(h, sun.z);
        // A few turns keep the direction of the light and the creases; the many that follow only wander.
        let crease = exp(-near * 0.26);
        let once = sharp * exp(-tau) + round * 0.55 * exp(-tau * 0.36) + wide * 0.50 * exp(-tau * 0.12);
        let many = g.z * mix(0.42, 1.0, crease) * 0.38;
        // The open sky lights ridges more than clefts.
        let cleft = mix(0.55, 1.0, exp(-k * 12.0)) * mix(0.62, 1.0, crease);
        let sky = SUN_LIGHT * sky_irradiance(h, sun.z) / PI * (g.y * 0.55 + g.w * 0.10) * cleft;
        let under = bounce * exp(-max(p.z - 650.0, 0.0) / 420.0) * 0.5;
        let source = sunlight * (once * 1.2 + many) + sky + under;
        let step = exp(-k * pace);
        light += through * (1.0 - step) * source;
        place += through * (1.0 - step) * here;
        through *= step;
    }
    let mass = 1.0 - through;
    if (mass <= 0.0) { return none; }
    // What little is left behind the last step counts as cloud.
    if (through < 0.012) { through = 0.0; }
    place = place / mass * 0.001;
    let a = air(ray, 0.0, place, 10, dither);
    return Sheet(vec4f(light * a.through + a.light * mass, through), vec4f(place, min(scene * 0.001, 6.0e4), 1.0, 1.0));
}
