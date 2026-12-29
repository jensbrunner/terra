// What makes a tree: one rule for those planted (plant.wgsl) and those painted on ground too far
// away to plant (crowns.wgsl), so that every tree keeps its place, size and colour as one nears it.
// `k` is the random draw of its cell.
//!include cover

// The chance that a cell bears a tree.
fn tree_odds(c: Cover) -> f32 {
    let grassy = c.growth * (1.0 - c.rock) * (1.0 - c.shore) * (1.0 - c.bank);
    let lone = 0.012 * grassy * smoothstep(3.0, 9.0, c.temperature);
    return max(c.wooded * 0.93, lone);
}

// Conifer 0, broadleaf 1, dry country 2 and a second broadleaf 3.
fn tree_kind(c: Cover, patches: f32, k: vec3f) -> u32 {
    let warm = c.temperature + patches * 7.0 + (k.y - 0.5) * 11.0;
    var kind = select(1u, 3u, k.z > 0.72);
    if (warm < 9.0) { kind = 0u; }
    if (c.arid + c.dry * 0.6 + (k.y - 0.5) * 0.3 > 0.55 && warm > 13.0) { kind = 2u; }
    return kind;
}

// Share of the full height of its kind. Trees dwindle toward the cold and at the edge of the wood.
fn tree_size(c: Cover, k: vec3f) -> f32 {
    let vigour = smoothstep(1.0, 9.0, c.temperature) * mix(0.55, 1.0, c.wooded);
    return mix(0.45, 1.0, vigour) * mix(0.62, 1.28, k.y * k.y * 0.6 + k.x * 0.4);
}

fn tree_color(c: Cover, kind: u32, k: vec3f) -> vec3f {
    var color = c.leaves * vec3f(1.12, 1.08, 1.0) * mix(0.75, 1.3, k.x);
    // Broadleaves are lighter than conifers, and some already yellow.
    if (kind == 0u) { color *= vec3f(0.62, 0.74, 0.88); } else { color = mix(color, color * vec3f(1.55, 1.22, 0.70), smoothstep(0.45, 1.0, k.z)); }
    if (kind == 2u) { color = mix(color, vec3f(0.085, 0.088, 0.035), 0.6); }
    return color;
}
