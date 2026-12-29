// Fills the volumes of `volume.wgsl`, a tile of columns at a time.
//!include cloud
//!include volume
//!include noise

struct Job { at: vec2f, texel: vec2<u32>, box_: u32, a: u32, b: u32, c: u32 };
@group(1) @binding(0) var<uniform> volumes: Volumes;
@group(1) @binding(1) var<storage, read> jobs: array<Job>;
@group(1) @binding(2) var grown: texture_3d<f32>;
@group(1) @binding(3) var voxels_out: texture_storage_3d<rg8unorm, write>;
@group(1) @binding(4) var thin_out: texture_storage_3d<r32float, write>;
@group(1) @binding(5) var full_out: texture_storage_3d<r32float, write>;

var<workgroup> thin_sum: array<atomic<u32>, 512>;
var<workgroup> full: array<atomic<u32>, 128>;

// From the eye to the point over place `d` of the map at height `h`.
fn over_map(d: vec2f, h: f32) -> vec3f {
    let along = dot(d, 2.0 * volumes.map + d);
    let square = (h - volumes.altitude) * (2.0 * RADIUS + h + volumes.altitude) - along;
    let w = square / (sqrt(volumes.axis * volumes.axis + square) + volumes.axis);
    return volumes.east * d.x + volumes.north * d.y + volumes.up * w;
}

// Closed sheets and storms, which are noise. x: depth below the skin in units of SKIN, y: 1 where it heaps up, 0 where it frays.
fn painted(at: vec3f, h: f32, c: Column, cell: f32) -> vec2f {
    let k = column_core(at, h, c, log2(max(cell / 73.0, 1.0)));
    if (k.cover <= 0.0) { return vec2f(-1.0, 0.0); }
    let kind = smoothstep(0.1, 0.4, k.rise);
    if (cell < 100.0) { return vec2f(0.42 + 0.75 * k.over / max(k.cover, 0.15), kind); }
    let d = column_density(at, h, c, cell, false);
    return vec2f(select(-1.0, 0.1 + 0.5 * d, d > 0.004), kind);
}

// ---- Grown clouds. Each lives at a point strewn through space, and only where that comes near the height of
// the bases. It swells, holds and dissolves; then another one gets a new place in the same cell.

struct Cloud { at: vec2f, size: f32, tall: f32, tile: vec2f, faint: f32, frayed: f32 };
var<private> clouds: array<Cloud, 14>;
var<private> count: u32;
const MAX_SIZE: array<f32, 3> = array(2.6, 1.55, 0.75);       // times the size they were grown at

const LIFE: array<f32, 3> = array(2400.0, 1500.0, 800.0);    // seconds, dividing CLOCK of `volumes.rs`

fn gather(foot: vec3f, up: vec3f, cell: f32) {
    count = 0u;
    let p = frame.drift.xyz + foot;
    // Few large ones, many small ones.
    for (var kind = 0; kind < 3; kind++) {
        let apart = 4096.0 / f32(1 << u32(kind));
        let around = i32(round(CLOUD_PERIOD / apart));
        let base = vec3<i32>(floor(p / apart));
        for (var k = 0; k < 27 && count < 14u; k++) {
            let c = base + vec3(k % 3, (k / 3) % 3, k / 9) - 1;
            let id = ((c % around) + around) % around + kind * 7919;
            let life = volumes.clock / LIFE[kind] + hash3(id).x;
            let grown_ = fract(life);
            let born = vec3(i32(floor(life)) * 613, 0, 0);
            let rel = (vec3f(c) + hash3(id + born + 101)) * apart - p;
            let off = dot(rel, up);
            let side = rel - up * off;
            let shell = 1.0 - abs(off) / (apart * 0.5);
            if (shell <= 0.0) { continue; }
            let r = hash3(id + born + 1013);
            let largest = MAX_SIZE[kind] * mix(0.6, 1.0, r.x);
            let grows = smoothstep(0.0, 0.14, shell) * smoothstep(0.0, 0.22, grown_) * smoothstep(1.0, 0.80, grown_);
            // Most are too far away, whatever the weather is there.
            if (grows <= 0.01 || length(side) > min(2000.0 * largest * mix(0.40, 1.0, grows), 4096.0)) { continue; }
            // What the sky wants where the cloud stands, not here, or it would be cut.
            let there = foot + side;
            let w = weather_at(normalize(frame.up * (RADIUS + frame.altitude) + there));
            let want = column_at(there, w, 900.0);
            let chance = want.cover * array<f32, 3>(0.75 + want.cover * 1.5, 2.8, 2.5)[kind];
            // One that is hardly wanted is small, so that none pops up when the sky changes its mind.
            let vigour = smoothstep(0.0, 0.14, chance - r.y) * grows;
            if (vigour <= 0.01) { continue; }
            let size = largest * mix(0.40, 1.0, vigour);
            if (length(side) > min(2000.0 * size, 4096.0)) { continue; }
            let a = r.z * 6.2831853;
            let e = -vec2f(dot(side, volumes.east), dot(side, volumes.north));
            let turned = vec2f(e.x * cos(a) - e.y * sin(a), e.x * sin(a) + e.y * cos(a));
            let old = clamp(grown_ * 1.7, 0.0, 1.0) * mix(0.75, 1.0, want.cover) * f32(AGES - 1);
            let which = floor(fract(r.x * 17.3 + r.z * 5.1) * f32(SORTS));
            let tall = size * clamp(want.tall / 3600.0, 0.26, 0.55) * mix(0.8, 1.2, r.y / max(chance, 0.01));
            clouds[count] = Cloud(turned / size, size, tall, vec2f(old, which), 1.0 - smoothstep(0.0, 0.35, vigour), smoothstep(0.65, 0.95, grown_));
            count++;
        }
    }
}

// One cloud between two of its ages. x: depth below the skin, y: heaped or frayed.
fn grown_at(q: vec3f, tile: vec2f, lod: f32) -> vec2f {
    let first = min(floor(tile.x), f32(AGES - 2));
    let shelf = vec3f(f32(AGES), f32(SORTS), 1.0);
    let young = textureSampleLevel(grown, linear, vec3f(q.x + first, q.y + tile.y, q.z) / shelf, lod).xy;
    let old = textureSampleLevel(grown, linear, vec3f(q.x + first + 1.0, q.y + tile.y, q.z) / shelf, lod).xy;
    // Lump by lump. The mean of two depths is a shape of neither: smooth, with creases like a cut stone.
    let lump = textureSampleLevel(cloud_shape, repeat, q * 0.5 + tile.y * 0.37, 0.0).g;
    return mix(young, old, smoothstep(-0.12, 0.12, (tile.x - first) * 1.4 - 0.2 - lump));
}

fn bodies(h: f32, cell: f32, before: vec2f) -> vec2f {
    var best = before;
    for (var i = 0u; i < count; i++) {
        let c = clouds[i];
        // Metres in the box the cloud was grown in; its bases stand at BODY_BASE.
        let p = vec3f(c.at + 0.5 * LIBRARY_EDGE, BODY_BASE + (h - CLOUD_BASE) / c.tall) / LIBRARY_EDGE;
        if (any(p < vec3f(0.0)) || any(p > vec3f(1.0))) { continue; }
        let lod = max(log2(cell / (LIBRARY_EDGE / LIBRARY_CELLS * c.size)), 0.0);
        let half_ = 0.5 * exp2(ceil(lod)) / LIBRARY_CELLS;
        let q = clamp(p, vec3f(half_), vec3f(1.0 - half_));
        let s = grown_at(q, c.tile, lod);
        var deep = s.x * 3.0 - 1.0;
        deep = select(deep, deep * c.tall, deep < 0.0) - c.faint * 1.5;
        if (deep > best.x) { best = vec2f(deep, s.y * (1.0 - c.frayed)); }
    }
    return best;
}

// How much of the sky is a closed sheet or a storm, which clouds standing side by side cannot make.
fn overcast(w: vec4f) -> f32 {
    return max(smoothstep(0.62, 0.88, w.r), smoothstep(3800.0, 5200.0, (CLOUD_TOP - CLOUD_BASE) * w.g * w.g * w.r));
}

@compute @workgroup_size(8, 8, 1)
fn fill(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let job = jobs[group.z];
    let b = job.box_;
    let v = volumes.boxes[b];
    let step = group.xy * 8u + local.xy;
    let d = job.at + vec2f(step) * v.cell;
    let texel = job.texel + step;
    let first = u32(v.first);
    let tall = u32(v.tall);
    let foot = over_map(d, CLOUD_BASE);
    let up = normalize(volumes.up * volumes.axis + volumes.east * (volumes.map.x + d.x) + volumes.north * (volumes.map.y + d.y) + volumes.up * dot(foot, volumes.up));
    let weather = weather_at(up);
    let column = column_at(foot, weather, v.cell);
    gather(foot, up, v.cell);
    let closed = overcast(weather);
    // Layers of the light's grid.
    let share = tall / 32u;
    // Less cover toward its edge, not a cut: the noise gives that a shape, a cut would leave smooth walls.
    let sheet = lessened(column, closed);
    let brick = (local.y / 4u * 2u + local.x / 4u) * 32u;
    let corner = (local.y / 2u * 4u + local.x / 2u) * 32u;
    for (var k = 0u; k < tall; k++) {
        let h = FLOOR + (f32(k) + 0.5) * v.rise;
        var now = vec2f(-1.0, 0.0);
        if (closed > 0.0) { now = painted(foot + up * (h - CLOUD_BASE), h, sheet, v.cell); }
        now = bodies(h, v.cell, now);
        textureStore(voxels_out, vec3(texel, first + k), vec4f((now.x + 1.0) / 3.0, now.y, 0.0, 0.0));
        if (now.x > 0.0) { atomicMax(&full[brick + k / 4u], 1u); }
        atomicAdd(&thin_sum[corner + k / share], u32(filled(now.x) * 1000.0));
    }
    workgroupBarrier();
    if (all((local.xy & vec2(3u)) == vec2(0u))) {
        for (var k = 0u; k < tall / 4u; k++) {
            textureStore(full_out, vec3(texel / 4u, first / 4u + k), vec4f(f32(atomicLoad(&full[brick + k]))));
        }
    }
    if (all((local.xy & vec2(1u)) == vec2(0u))) {
        for (var k = 0u; k < 32u; k++) {
            let mean = f32(atomicLoad(&thin_sum[corner + k])) / (1000.0 * 4.0 * f32(share));
            textureStore(thin_out, vec3(texel / 2u, b * 32u + k), vec4f(mean * THICK));
        }
    }
}
