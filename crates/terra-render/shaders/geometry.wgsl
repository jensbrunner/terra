// Tile vertices, shared by the G-buffer and shadow passes.
//!include scene
//!include noise
//!include cover

fn height_at(t: Tile, g: vec2<i32>) -> vec2f {
    return textureLoad(heights, g * 2 + 1, t.layer, 0).xy;
}

fn place(t: Tile, g: vec2<i32>, h: f32) -> vec3f {
    let q = sphere_offset(t, (vec2f(g) / 64.0 - 1.0) * t.half);
    let c = normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av));
    return t.center + q + normalize(c + q / RADIUS) * h;
}

// Beyond the planted trees the ground itself rises to the treetops, so the trees sink into a
// wood that stands as high as they do instead of ending at a circle.
const WOOD_NEAR: f32 = 1500.0;
const WOOD_FAR: f32 = 45000.0;

fn wood_mask(p: vec3f, n: vec3f, layer: u32, span: f32, texel: f32) -> vec4f {
    let a = abs(n);
    var uv = p.xy;
    if (a.x > a.y && a.x > a.z) { uv = p.yz; } else if (a.y > a.z) { uv = p.zx; }
    return textureSampleLevel(materials, repeat, uv / span, layer, log2(max(texel * 1024.0 / span, 1.0)));
}

fn wood_lift(t: Tile, g: vec2<i32>, height: f32, distance: f32) -> f32 {
    if (distance < WOOD_NEAR || distance > WOOD_FAR || height < 1.0) { return 0.0; }
    let data = textureLoad(normals, g * 2 + 1, t.layer, 0);
    // Too steep for trees, or ice.
    let flat_ = sqrt(max(0.0, 1.0 - dot(data.xy, data.xy)));
    if (flat_ < 0.60 || data.z > 2.5) { return 0.0; }
    let angle = (vec2f(g) / 64.0 - 1.0) * t.half;
    let q = sphere_offset(t, angle);
    let up = normalize(normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av)) + q / RADIUS);
    let local = vec3f(data.xy, sqrt(max(0.0, 1.0 - dot(data.xy, data.xy))));
    let n = normalize(tangent_frame(up, t.u) * local);
    let map = t.uv + angle * t.uv_scale;
    let p = t.origin + q + up * height;
    let step = t.texel * 2.0;
    let wander = stray(up);
    let broad = broad_of(wood_mask(p, n, 2u, 1024.0, step).a - 0.5, wander);
    let patches = patches_of(wood_mask(p, n, 5u, 512.0, step).r - 0.5, broad, wander);
    // Every vertex far off asks this: the plain map will do, and most ground is soon ruled out.
    let soil = soil_of(textureSampleLevel(land_ground, linear, map, t.face, 0.0));
    if (soil.trees * 1.05 + patches * 1.1 < 0.0) { return 0.0; }
    let small = wood_mask(p, n, 2u, 64.0, step).a - 0.5;
    var climate = climate_of(textureSampleLevel(land_climate, linear, map, t.face, 0.0));
    climate.warmth -= chill_at(up);
    let base = textureSampleLevel(land_height, linear, map, t.face, 0.0).x;
    let c = cover_at(Place(height, 1.0 - local.z, data.z, data.w, climate, soil, base, broad, patches, small));
    let crowns = wood_mask(p, n, 6u, 128.0, step).r;
    let tall = 15.0 * smoothstep(1.0, 9.0, c.temperature) * mix(0.55, 1.0, c.wooded);
    return c.wooded * tall * (0.45 + 0.75 * crowns)
        * smoothstep(WOOD_NEAR, 2900.0, distance) * (1.0 - smoothstep(WOOD_FAR * 0.4, WOOD_FAR, distance));
}

// Tiles this deep or less are drawn with every second vertex. Matches `tree.rs`.
const PLAIN_LEVEL: f32 = 15.0;

struct Placed { at: vec3f, height: f32, morph: f32, grid: vec2<i32> };

fn vertex_position(i: u32, tile: u32, wooded: bool) -> Placed {
    let t = tiles[tile];
    let raw = vec2<i32>(i32(i % 131u), i32(i / 131u)) - 1;
    let g = clamp(raw, vec2(0), vec2(128));
    let h = height_at(t, g);
    let own = place(t, g, h.x);
    let m = smoothstep(t.morph.x, t.morph.y, length(own));
    var at = own;
    var height = h.x;
    // Shadows of woods this far off are lost in the shade between their crowns.
    let far = select(0.0, length(own), wooded);
    var lift = wood_lift(t, g, h.x, far);
    if (m > 0.0) {
        // Between two vertices of the next coarser tile, whose grid has twice the step of this one.
        let step = select(1, 2, t.level <= PLAIN_LEVEL);
        let odd = g & vec2(step);
        let a = g + vec2(odd.x, -odd.y);
        let b = g + vec2(-odd.x, odd.y);
        let ha = height_at(t, a).y;
        let hb = height_at(t, b).y;
        at = mix(own, (place(t, a, ha) + place(t, b, hb)) * 0.5, m);
        height = mix(h.x, (ha + hb) * 0.5, m);
        if (lift > 0.0 || far > WOOD_NEAR) {
            lift = mix(lift, (wood_lift(t, a, ha, far) + wood_lift(t, b, hb, far)) * 0.5, m);
        }
    }
    at += normalize(frame.up * (RADIUS + frame.altitude) + at) * lift;
    if (any(raw != g)) {
        at -= normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av)) * t.size * 0.02;
    }
    return Placed(at, height, m, g);
}

