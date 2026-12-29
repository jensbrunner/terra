// Draws plants: near ones as meshes, far ones as cards showing a captured view.
//!include flora
//!include season
@group(1) @binding(0) var<storage, read> groves: array<Grove>;
@group(1) @binding(1) var<storage, read> pool: array<Plant>;
@group(1) @binding(2) var<storage, read> kinds: array<Kind>;
@group(1) @binding(3) var<storage, read> visible: array<u32>;
@group(1) @binding(4) var<storage, read> vertices: array<Corner>;
@group(1) @binding(5) var leaf: texture_2d_array<f32>;
@group(1) @binding(6) var card_color: texture_2d_array<f32>;
@group(1) @binding(7) var card_normal: texture_2d_array<f32>;
struct Draw { list: u32, kind: u32, cascade: u32, spare: u32 };
@group(2) @binding(0) var<uniform> draw: Draw;

struct Corner { at: vec3f, u: f32, normal: vec3f, v: f32, skin: f32, open: f32, sway: f32, spare: f32 };
struct Gbuffer { @location(0) albedo: vec4f, @location(1) normal: vec4f };
struct Bit {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) uv: vec2f,
    @location(2) color: vec3f,
    @location(3) @interpolate(flat) skin: u32,
    @location(4) open: f32,
};

const LEAF_SKINS: u32 = 2u;          // skins below this are cut-out leaves
const BARK: u32 = 2u;
const STONE: u32 = 3u;
const BLADE: u32 = 4u;

// A plant at this time of year: its colour, and how much of its size is left to see.
struct Now { color: vec3f, size: f32 };
fn now_of(look: u32, foot: vec3f, up: vec3f) -> Now {
    let kind = kind_of(look);
    let size = size_of(look);
    let color = color_of(look);
    if (kind == 5u || kind == 6u || all(frame.year == vec4f(0.0))) { return Now(color, size); }
    let along = dot(foot, frame.up);
    let aside = foot - frame.up * along;
    let height = frame.altitude + along + dot(aside, aside) / (2.0 * RADIUS);
    let at = face_uv(up);
    let base = textureSampleLevel(land_height, linear, at.uv, at.face, 0.0).x;
    let t = climate_of(textureSampleLevel(land_climate, linear, at.uv, at.face, 0.0)).warmth - chill_at(up) - LAPSE * (height - max(base, 0.0));
    let s = season_at(up, t);
    // Woods give way to an ice age.
    let stands = size * mix(1.0, smoothstep(-0.5, 3.0, t), smoothstep(0.0, 1.5, frame.year.z));
    if (kind == GRASS) { return Now(straw_now(color, s, t), stands * (1.0 - 0.92 * snow_in(s.air))); }
    let luck = fract(turn_of(look) * 7.31);
    return Now(leaves_now(color, s, select(needles_at(t), 1.0, kind == 0u), luck), stands);
}

fn paint(skin: u32, uv: vec2f, color: vec3f) -> vec4f {
    if (skin == BLADE) { return vec4f(color * mix(0.5, 1.2, uv.y), 1.0); }
    if (skin == STONE) { return vec4f(color, 1.0); }
    let t = textureSample(leaf, repeat, uv, min(skin, 2u));
    if (skin == BARK) { return vec4f(mix(vec3f(0.026, 0.021, 0.017), vec3f(0.115, 0.096, 0.078), t.r), 1.0); }
    return vec4f(color * (0.25 + 1.25 * t.r), t.g);
}

@vertex
fn mesh(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Bit {
    let name = visible[draw.list * LIST + n];
    let plant = pool[groves[name >> 12u].slot * PER_GROVE + (name & 4095u)];
    let v = vertices[i];
    let foot = groves[name >> 12u].center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    let axes = stand(up, turn_of(plant.look));
    let now = now_of(plant.look, foot, up);
    let gust = sin(frame.time * 1.7 + dot(frame.origin + foot, vec3f(0.11, 0.07, 0.13)) + v.at.x * 0.7)
        + 0.5 * sin(frame.time * 4.3 + v.at.y * 1.9 + v.at.z * 2.3);
    var at = foot + axes * (v.at * now.size) + frame.wind * gust * v.sway;
    // Far blades stand for several and never get thinner than a pixel or two.
    if (u32(v.skin) == BLADE) { at += normalize(cross(foot, up)) * (v.u - 0.5) * (1.0 - v.v) * length(foot) * 0.0011; }
    var out: Bit;
    out.position = frame.clip_from_view * vec4f(at, 1.0);
    out.normal = axes * v.normal;
    out.uv = vec2f(v.u, v.v);
    out.color = now.color;
    out.skin = u32(v.skin);
    out.open = v.open;
    return out;
}

@fragment
fn mesh_color(in: Bit) -> Gbuffer {
    var c = paint(in.skin, in.uv, in.color);
    if (c.a < 0.42) { discard; }
    var n = normalize(in.normal);
    let green = in.skin < LEAF_SKINS || in.skin == BLADE;
    if (in.skin == STONE) {
        // World-space rock texture, one axis per pixel.
        let s = textureSample(materials, repeat, in.uv, 0u);
        c = vec4f(c.rgb * (0.55 + 0.9 * s.a), 1.0);
        n = normalize(n + (s.g - 0.5) * vec3f(0.8, 0.0, 0.4) + (s.b - 0.5) * vec3f(0.0, 0.8, 0.4));
    }
    return Gbuffer(vec4f(c.rgb, max(in.open, 0.02)), vec4f(n, select(0.9, 2.0, green)));
}

struct Card {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec3f,
    @location(2) @interpolate(flat) x: vec3f,
    @location(3) @interpolate(flat) up: vec3f,
    @location(4) @interpolate(flat) lod: f32,
};

fn card_at(i: u32, n: u32, toward_sun: bool) -> Card {
    let name = visible[draw.list * LIST + n];
    let plant = pool[groves[name >> 12u].slot * PER_GROVE + (name & 4095u)];
    let k = kinds[draw.kind];
    let foot = groves[name >> 12u].center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    let now = now_of(plant.look, foot, up);
    let size = now.size;
    let axes = stand(up, turn_of(plant.look));
    let center = foot + up * k.height * size * 0.5;
    let eye = select(-normalize(center), frame.sun, toward_sun);
    let cell = clamp(round(hemi(eye * axes) * (VIEWS - 1.0)), vec2f(0.0), vec2f(VIEWS - 1.0));
    let l = lens(cell);
    let q = vec2f(f32((0x32u >> i) & 1u), f32((0x2cu >> i) & 1u));
    let o = q * 2.0 - 1.0;
    let r = k.reach * size;
    let at = center + axes * (l.right * o.x + l.up * o.y) * r;
    var out: Card;
    out.position = frame.clip_from_view * vec4f(at, 1.0);
    if (toward_sun) { out.position = frame.shadow_clip[draw.cascade] * vec4f(at, 1.0); }
    out.uv = (cell + vec2f(q.x, 1.0 - q.y)) / VIEWS;
    out.color = now.color;
    out.x = axes[0];
    out.up = up;
    let pixels = select(2.0 * r * frame.focal / length(center), 2.0 * r / frame.shadow_texel[draw.cascade], toward_sun);
    out.lod = clamp(log2(f32(textureDimensions(card_color).x) / VIEWS / pixels), 0.0, 5.0);
    return out;
}

@vertex fn card(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Card { return card_at(i, n, false); }
@vertex fn card_shadow(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Card { return card_at(i, n, true); }

@fragment
fn card_paint(in: Card) -> Gbuffer {
    let c = textureSampleLevel(card_color, linear, in.uv, draw.kind, in.lod);
    if (c.a < 0.38) { discard; }
    let s = textureSampleLevel(card_normal, linear, in.uv, draw.kind, in.lod);
    let n = s.xyz * 2.0 - 1.0;
    let world = normalize(in.x * n.x + in.up * n.y + cross(in.x, in.up) * n.z);
    let bark = mix(vec3f(0.026, 0.021, 0.017), vec3f(0.115, 0.096, 0.078), c.r);
    let color = mix(bark, in.color * (0.25 + 1.25 * c.r), c.g);
    return Gbuffer(vec4f(color, max(c.b, 0.02)), vec4f(world, select(0.9, 2.0, c.g > 0.5)));
}

@fragment
fn card_cut(in: Card) {
    if (textureSampleLevel(card_color, linear, in.uv, draw.kind, in.lod).a < 0.38) { discard; }
}

@vertex
fn mesh_shadow(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> @builtin(position) vec4f {
    let name = visible[draw.list * LIST + n];
    let plant = pool[groves[name >> 12u].slot * PER_GROVE + (name & 4095u)];
    let foot = groves[name >> 12u].center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    // Only an ice age changes what throws a shadow.
    var size = size_of(plant.look);
    if (frame.year.z > 0.0) { size = now_of(plant.look, foot, up).size; }
    let at = foot + stand(up, turn_of(plant.look)) * (vertices[i].at * size);
    return frame.shadow_clip[draw.cascade] * vec4f(at, 1.0);
}
