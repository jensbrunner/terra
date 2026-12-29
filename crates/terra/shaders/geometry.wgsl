// Tile vertices, shared by the G-buffer and shadow passes.
//!include scene

fn height_at(t: Tile, g: vec2<i32>) -> vec2f {
    return textureLoad(heights, g * 2 + 1, t.layer, 0).xy;
}

fn place(t: Tile, g: vec2<i32>, h: f32) -> vec3f {
    let q = sphere_offset(t, (vec2f(g) / 64.0 - 1.0) * t.half);
    let c = normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av));
    return t.center + q + normalize(c + q / RADIUS) * h;
}

struct Placed { at: vec3f, height: f32, morph: f32, grid: vec2<i32> };

fn vertex_position(i: u32, tile: u32) -> Placed {
    let t = tiles[tile];
    let raw = vec2<i32>(i32(i % 131u), i32(i / 131u)) - 1;
    let g = clamp(raw, vec2(0), vec2(128));
    let h = height_at(t, g);
    let own = place(t, g, h.x);
    let m = smoothstep(t.morph.x, t.morph.y, length(own));
    var at = own;
    var height = h.x;
    if (m > 0.0) {
        let odd = g & vec2(1);
        let a = g + vec2(odd.x, -odd.y);
        let b = g + vec2(-odd.x, odd.y);
        let ha = height_at(t, a).y;
        let hb = height_at(t, b).y;
        at = mix(own, (place(t, a, ha) + place(t, b, hb)) * 0.5, m);
        height = mix(h.x, (ha + hb) * 0.5, m);
    }
    if (any(raw != g)) {
        at -= normalize(t.normal + t.u * tan(t.au) + t.v * tan(t.av)) * t.size * 0.02;
    }
    return Placed(at, height, m, g);
}

