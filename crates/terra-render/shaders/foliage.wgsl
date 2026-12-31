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

struct Corner { at: vec3f, u: f32, normal: vec3f, v: f32, skin: f32, open: f32, sway: f32, luck: f32 };
struct Gbuffer { @location(0) albedo: vec4f, @location(1) normal: vec4f };
struct Bit {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) uv: vec2f,
    @location(2) color: vec3f,
    @location(3) @interpolate(flat) skin: u32,
    @location(4) open: f32,
    @location(5) at: vec3f,
    @location(6) @interpolate(flat) share: f32,
    @location(7) @interpolate(flat) luck: f32,
    @location(8) rise: f32,          // metres above the foot
};

const LEAF_SKINS: u32 = 3u;          // skins below this are cut-out leaves
const BARK: u32 = 3u;
const STONE: u32 = 4u;
const BLADE: u32 = 5u;
const PETAL: u32 = 6u;               // flower heads of a tuft: u is which half, v runs outward

// A plant at this time of year: its colour, and how much of its size is left to see.
struct Now { color: vec3f, size: f32 };
fn now_of(look: u32, foot: vec3f, up: vec3f) -> Now {
    let kind = kind_of(look);
    let size = size_of(look);
    let color = color_of(look);
    if (kind == BOULDER || kind == SLAB || kind == LOG || all(frame.year == vec4f(0.0))) { return Now(color, size); }
    let along = dot(foot, frame.up);
    let aside = foot - frame.up * along;
    let height = frame.altitude + along + dot(aside, aside) / (2.0 * RADIUS);
    let at = face_uv(up);
    let base = textureSampleLevel(land_height, linear, at.uv, at.face, 0.0).x;
    let t = climate_of(textureSampleLevel(land_climate, linear, at.uv, at.face, 0.0)).warmth - chill_at(up) - LAPSE * (height - max(base, 0.0));
    let s = season_at(up, t);
    // Woods give way to an ice age.
    let stands = size * mix(1.0, smoothstep(-0.5, 3.0, t), smoothstep(0.0, 1.5, frame.year.z));
    if (kind >= HAY) { return Now(straw_now(color, s, t), stands * (1.0 - 0.92 * snow_in(s.air))); }
    let luck = fract(turn_of(look) * 7.31);
    return Now(leaves_now(color, s, select(needles_at(t), 1.0, evergreen(kind)), luck), stands);
}

// No two sprays of a crown have quite the same green; blades of grass go to straw.
fn varied(color: vec3f, skin: u32, luck: f32) -> vec3f {
    if (skin == BLADE) { return mix(color * mix(0.8, 1.2, luck), dot(color, vec3f(0.5, 0.9, 0.3)) * vec3f(1.25, 1.0, 0.52), smoothstep(0.8, 1.0, luck) * 0.7); }
    if (skin >= LEAF_SKINS) { return color; }
    return color * mix(vec3f(0.62, 0.74, 0.80), vec3f(1.02, 1.12, 0.72), luck);
}
fn petal_of(sort: u32) -> vec3f {
    let colors = array<vec3f, 8>(vec3f(0.0), vec3f(0.75, 0.42, 0.02), vec3f(0.72, 0.70, 0.62), vec3f(0.80, 0.52, 0.03), vec3f(0.78, 0.20, 0.02), vec3f(0.30, 0.14, 0.52), vec3f(0.70, 0.66, 0.55), vec3f(0.62, 0.16, 0.32));
    return colors[sort];
}
fn bark_of(tone: f32) -> vec3f {
    // Pines are red, beeches greyer, birches white, the others a warm brown; what has fallen is grey.
    let tops = array<vec3f, 9>(vec3f(0.080, 0.056, 0.042), vec3f(0.132, 0.096, 0.064), vec3f(0.120, 0.090, 0.062), vec3f(0.132, 0.108, 0.082), vec3f(0.215, 0.105, 0.055), vec3f(0.420, 0.390, 0.340), vec3f(0.085, 0.060, 0.040), vec3f(0.0), vec3f(0.125, 0.105, 0.082));
    let pale = draw.kind == BIRCH;
    return mix(select(vec3f(0.017, 0.010, 0.006), vec3f(0.030, 0.026, 0.024), pale), tops[min(draw.kind, LOG)], clamp(tone / select(0.65, 0.42, pale), 0.0, select(1.5, 1.15, pale)));
}

struct Bark { color: vec3f, normal: vec3f, open: f32 };
// `right` and `down` are the directions the texture runs in, `n` points away from the trunk.
fn bark_at(in: Bit, right: vec3f, down: vec3f, n: vec3f, ux: vec2f, uy: vec2f) -> Bark {
    let ray = normalize(in.at);
    let distance = length(in.at);
    var uv = in.uv;
    var shut = 0.0;
    let deep = 0.055 * (1.0 - smoothstep(8.0, 20.0, distance)) * select(select(1.0, 0.45, draw.kind == BEECH), 0.12, draw.kind == BIRCH);
    if (deep > 0.0) {
        // Follow the ray down into the furrows.
        let into = max(-dot(ray, n), 0.18);
        let slide = vec2f(dot(ray, right), dot(ray, down)) / into * deep;
        const STEPS: f32 = 14.0;
        var level = 1.0;
        var last = 1.0;
        for (var i = 1.0; i <= STEPS; i += 1.0) {
            let h = textureSampleGrad(materials, repeat, in.uv + slide * i / STEPS, BARK_LAYER, ux, uy).x;
            level = 1.0 - i / STEPS;
            if (h >= level) {
                let under = h - level;
                let over = max(level + 1.0 / STEPS - last, 0.0);
                uv = in.uv + slide * (i - under / max(under + over, 1e-4)) / STEPS;
                break;
            }
            last = h;
        }
        // The sun throws the ridges' shadow into the furrows.
        let sun = vec2f(dot(frame.sun, right), dot(frame.sun, down)) / max(dot(frame.sun, n), 0.2) * deep;
        let here = textureSampleGrad(materials, repeat, uv, BARK_LAYER, ux, uy).x;
        for (var i = 1.0; i <= 4.0; i += 1.0) {
            let h = textureSampleGrad(materials, repeat, uv + sun * i * 0.12, BARK_LAYER, ux, uy).x;
            shut = max(shut, (h - here - i * 0.12) * 5.0);
        }
    }
    let t = textureSampleGrad(materials, repeat, uv, BARK_LAYER, ux, uy);
    let lean = t.yz * 2.0 - 1.0;
    var bark = Bark(bark_of(t.a), normalize(n + (right * lean.x + down * lean.y) * 1.7), mix(0.22, 1.0, smoothstep(0.04, 0.55, t.x)));
    // A breath of moss low on the shaded side of some trees; none in dry country.
    let up = normalize(frame.up * (RADIUS + frame.altitude) + in.at);
    let pole = normalize(vec3f(0.0, 0.0, select(-1.0, 1.0, up.z > 0.0)) - up * abs(up.z) + 1e-4);
    let patches = textureSampleGrad(materials, repeat, uv * 0.31 + in.luck, 2u, ux * 0.31, uy * 0.31).a - 0.5;
    let want = 0.20 * dot(n, pole) + 0.55 * exp(-max(in.rise, 0.0) * 2.2) - 0.30 + patches * 1.2 + (in.luck - 0.5) * 0.6;
    let mossy = select(smoothstep(0.10, 0.45, want) * 0.55, 0.0, draw.kind == THORN || draw.kind == BIRCH || draw.kind == BUSH);
    if (mossy > 0.0) {
        let m = textureSampleGrad(materials, repeat, uv * 3.0, 6u, ux * 3.0, uy * 3.0);
        let fur = textureSampleGrad(materials, repeat, uv * 2.0, 3u, ux * 2.0, uy * 2.0);
        let tilt = (m.yz + fur.yz - 1.0) * 1.0;
        let green = mix(vec3f(0.018, 0.022, 0.007), vec3f(0.085, 0.092, 0.030), smoothstep(0.15, 0.8, m.a * 0.6 + fur.a * 0.6));
        bark.color = mix(bark.color, green * mix(0.45, 1.0, bark.open), mossy);
        bark.normal = normalize(mix(bark.normal, normalize(n + right * tilt.x + down * tilt.y), mossy * 0.75));
    }
    bark.color *= 1.0 - 0.75 * clamp(shut, 0.0, 1.0) * max(dot(n, frame.sun), 0.0);
    return bark;
}

@vertex
fn mesh(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Bit {
    let name = name_of(visible[draw.list * LIST + n]);
    let plant = pool[groves[name.grove].slot * PER_GROVE + name.spot];
    let v = vertices[i];
    let foot = groves[name.grove].center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    let axes = stand(up, turn_of(plant.look));
    let now = now_of(plant.look, foot, up);
    let gust = sin(frame.time * 1.7 + dot(frame.origin + foot, vec3f(0.11, 0.07, 0.13)) + v.at.x * 0.7)
        + 0.5 * sin(frame.time * 4.3 + v.at.y * 1.9 + v.at.z * 2.3);
    var at = foot + axes * (v.at * now.size) + frame.wind * gust * v.sway;
    // Far blades stand for several and never get thinner than a pixel or two.
    if (u32(v.skin) == PETAL) {
        // The middle of the head is in the normal: heads fold away on plain grass, and grow with distance.
        let heart = foot + axes * (v.normal * now.size) + frame.wind * gust * v.sway;
        at = heart + (at - heart) * select(0.0, 1.0 + 0.03 * length(foot), bloom_of(plant.look) > 0u && frame.year.y > -0.5);
    }
    if (u32(v.skin) == BLADE) { at += normalize(cross(foot, up)) * (v.u - 0.5) * (1.0 - v.v) * length(foot) * 0.0011; }
    var out: Bit;
    out.position = frame.clip_from_view * vec4f(at, 1.0);
    out.normal = select(axes * v.normal, up, u32(v.skin) == PETAL);
    out.uv = vec2f(v.u, v.v);
    out.color = varied(now.color, u32(v.skin), v.luck);
    if (u32(v.skin) == PETAL) { out.color = petal_of(bloom_of(plant.look)); }
    out.skin = u32(v.skin);
    out.open = v.open;
    out.at = at;
    out.share = name.share;
    out.luck = fract(turn_of(plant.look) * 3.77);
    out.rise = v.at.y * now.size;
    return out;
}

@fragment
fn mesh_color(in: Bit) -> Gbuffer {
    // Which way the skin runs, from how place and texture change across the pixel.
    let px = dpdx(in.at);
    let py = dpdy(in.at);
    let ux = dpdx(in.uv);
    let uy = dpdy(in.uv);
    let t = textureSample(leaf, repeat, in.uv, min(in.skin, 2u));
    if (!mine(in.share, interleaved(in.position.xy, frame.frame))) { discard; }
    if (in.skin < LEAF_SKINS && t.g < 0.42) { discard; }
    var c = vec4f(in.color, 1.0);
    var n = normalize(in.normal);
    if (in.skin == PETAL) { c = vec4f(mix(vec3f(0.55, 0.32, 0.03), in.color, smoothstep(0.25, 0.40, in.uv.y)), 1.0); }
    if (in.skin == BLADE) { c = vec4f(in.color * mix(0.45, 1.25, in.uv.y), 1.0); }
    if (in.skin <= BARK) {
        let turn = ux.x * uy.y - ux.y * uy.x;
        let along = (px * uy.y - py * ux.y) * sign(turn);
        let down = (py * ux.x - px * uy.x) * sign(turn);
        let lean = t.ba * 2.0 - 1.0;
        let size = 1.0 / max(max(length(along), length(down)), 1e-9);
        if (in.skin == BARK) {
            var b: Bark;
            if (draw.kind == BIRCH) {
                // The marks of a birch run around it.
                var turned = in;
                turned.uv = in.uv.yx * 0.6;
                b = bark_at(turned, normalize(down), normalize(along), n, ux.yx * 0.6, uy.yx * 0.6);
            } else { b = bark_at(in, normalize(along), normalize(down), n, ux, uy); }
            return Gbuffer(vec4f(b.color, max(in.open * b.open, 0.02)), vec4f(b.normal, 0.9));
        }
        n = normalize(n + (along * lean.x - down * lean.y) * size * 0.75);
        c = vec4f(in.color * (0.25 + 1.25 * t.r), 1.0);
    }
    let green = in.skin < LEAF_SKINS || in.skin >= BLADE;
    if (in.skin == STONE) {
        // World-space rock texture, one axis per pixel.
        let p = (in.at + frame.origin) / 2.0;
        let up = normalize(frame.up * (RADIUS + frame.altitude) + in.at);
        let blotch = noise(in.at * 0.0 + p * 1.7, 5) + 0.6 * noise(p * 4.3, 6) + 0.35 * noise(p * 11.0, 7);
        let a = abs(n);
        let side = select(select(p.xy, p.zx, a.y > a.z), p.yz, a.x > a.y && a.x > a.z);
        let gx = (px / 2.0);
        let gy = (py / 2.0);
        let sx = select(select(gx.xy, gx.zx, a.y > a.z), gx.yz, a.x > a.y && a.x > a.z);
        let sy = select(select(gy.xy, gy.zx, a.y > a.z), gy.yz, a.x > a.y && a.x > a.z);
        let s = textureSampleGrad(materials, repeat, side, 0u, sx, sy);
        let ax = select(select(vec3f(1, 0, 0), vec3f(0, 0, 1), a.y > a.z), vec3f(0, 1, 0), a.x > a.y && a.x > a.z);
        let ay = select(select(vec3f(0, 1, 0), vec3f(1, 0, 0), a.y > a.z), vec3f(0, 0, 1), a.x > a.y && a.x > a.z);
        let open_ = mix(0.35, 1.0, smoothstep(0.16, 0.50, s.r));
        var stone_ = c.rgb * (0.45 + 1.1 * s.a);
        // Lichen on what faces the sky, and moss about the foot, where it is not too dry.
        let moist = 1.0 - smoothstep(1.35, 1.75, in.color.r / max(in.color.b, 0.01));
        let sky = dot(n, up);
        let crust = smoothstep(0.10, 0.24, blotch + sky * 0.16 - 0.14) * moist;
        stone_ = mix(stone_, mix(vec3f(0.31, 0.32, 0.27), vec3f(0.29, 0.28, 0.085), smoothstep(-0.05, 0.25, noise(p * 2.9, 9))) * (0.5 + s.a), crust * 0.62);
        let moss = smoothstep(0.15, 0.45, 0.42 * sky - in.rise * 0.55 + blotch * 0.7 + 0.12) * moist;
        stone_ = mix(stone_, vec3f(0.055, 0.068, 0.020) * (0.4 + 1.2 * s.a), moss * 0.85);
        c = vec4f(stone_, 1.0);
        n = normalize(n + (ax * (s.g * 2.0 - 1.0) + ay * (s.b * 2.0 - 1.0)) * 1.2);
        return Gbuffer(vec4f(c.rgb, max(in.open * open_, 0.02)), vec4f(n, 0.9));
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
    @location(5) @interpolate(flat) share: f32,
};

fn card_at(i: u32, n: u32, toward_sun: bool) -> Card {
    let name = name_of(visible[draw.list * LIST + n]);
    let plant = pool[groves[name.grove].slot * PER_GROVE + name.spot];
    let k = kinds[draw.kind];
    let foot = groves[name.grove].center + plant.at;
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
    var at = center + axes * (l.right * o.x + l.up * o.y) * r;
    // Behind the crown, which would otherwise be cut into a light half and a dark one.
    if (toward_sun) { at -= frame.sun * r * 0.5; }
    var out: Card;
    out.position = frame.clip_from_view * vec4f(at, 1.0);
    if (toward_sun) { out.position = frame.shadow_clip[draw.cascade] * vec4f(at, 1.0); }
    out.uv = (cell + vec2f(q.x, 1.0 - q.y)) / VIEWS;
    out.color = now.color;
    out.x = axes[0];
    out.up = up;
    let pixels = select(2.0 * r * frame.focal / length(center), 2.0 * r / frame.shadow_texel[draw.cascade].x, toward_sun);
    out.lod = clamp(log2(f32(textureDimensions(card_color).x) / VIEWS / pixels), 0.0, 5.0);
    out.share = name.share;
    return out;
}

@vertex fn card(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Card { return card_at(i, n, false); }
@vertex fn card_shadow(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Card { return card_at(i, n, true); }

@fragment
fn card_paint(in: Card) -> Gbuffer {
    let c = textureSampleLevel(card_color, linear, in.uv, draw.kind, in.lod);
    if (c.a < 0.38 || !mine(in.share, interleaved(in.position.xy, frame.frame))) { discard; }
    let s = textureSampleLevel(card_normal, linear, in.uv, draw.kind, in.lod);
    let n = s.xyz * 2.0 - 1.0;
    let world = normalize(in.x * n.x + in.up * n.y + cross(in.x, in.up) * n.z);
    let color = mix(bark_of(c.r), in.color * (0.25 + 1.25 * c.r), c.g);
    return Gbuffer(vec4f(color, max(c.b, 0.02)), vec4f(world, select(0.9, 2.0, c.g > 0.5)));
}

@fragment
fn card_cut(in: Card) {
    if (textureSampleLevel(card_color, linear, in.uv, draw.kind, in.lod).a < 0.38) { discard; }
}

struct Shade { @builtin(position) position: vec4f, @location(0) uv: vec2f, @location(1) @interpolate(flat) skin: u32 };

@vertex
fn mesh_shadow(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Shade {
    let name = name_of(visible[draw.list * LIST + n]);
    let plant = pool[groves[name.grove].slot * PER_GROVE + name.spot];
    let foot = groves[name.grove].center + plant.at;
    let up = normalize(frame.up * (RADIUS + frame.altitude) + foot);
    // Only an ice age changes what throws a shadow.
    var size = size_of(plant.look);
    if (frame.year.z > 0.0) { size = now_of(plant.look, foot, up).size; }
    let at = foot + stand(up, turn_of(plant.look)) * (vertices[i].at * size);
    let v = vertices[i];
    return Shade(frame.shadow_clip[draw.cascade] * vec4f(at, 1.0), vec2f(v.u, v.v), u32(v.skin));
}

@fragment
fn mesh_cut(in: Shade) {
    let cover = textureSample(leaf, repeat, in.uv, min(in.skin, 2u)).g;
    if (in.skin < LEAF_SKINS && cover < 0.42) { discard; }
}
