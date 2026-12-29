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

// Today's sky. x: depth below the skin in units of SKIN, y: 1 where it heaps up, 0 where it frays.
fn painted(at: vec3f, h: f32, c: Column, cell: f32) -> vec2f {
    let k = column_core(at, h, c, log2(max(cell / 73.0, 1.0)));
    if (k.cover <= 0.0) { return vec2f(-1.0, 0.0); }
    let kind = smoothstep(0.1, 0.4, k.rise);
    if (cell < 100.0) { return vec2f(0.42 + 0.75 * k.over / max(k.cover, 0.15), kind); }
    let d = column_density(at, h, c, cell, false);
    return vec2f(select(-1.0, 0.1 + 0.5 * d, d > 0.004), kind);
}

// ---- Grown clouds. They stand where points strewn through space come near the height of the bases. The
// wind carries the points along, so clouds swell and dissolve as theirs passes through that height.

struct Cloud { at: vec2f, size: f32, tall: f32, tile: vec2f, faint: f32 };
var<private> clouds: array<Cloud, 8>;
var<private> count: u32;

fn gather(foot: vec3f, up: vec3f, cell: f32) {
    count = 0u;
    let p = frame.drift.xyz + foot;
    // Few large ones, many small ones.
    for (var kind = 0; kind < 3; kind++) {
        let apart = 4096.0 / f32(1 << u32(kind));
        let around = i32(round(CLOUD_PERIOD / apart));
        let base = vec3<i32>(floor(p / apart));
        for (var k = 0; k < 27 && count < 8u; k++) {
            let c = base + vec3(k % 3, (k / 3) % 3, k / 9) - 1;
            let id = ((c % around) + around) % around;
            let h = hash3(id + kind * 7919);
            let rel = (vec3f(c) + h) * apart - p;
            let off = dot(rel, up);
            let age = 1.0 - abs(off) / (apart * 0.5);
            if (age <= 0.0) { continue; }
            let r = hash3(id + kind * 7919 + 1013);
            let size = array<f32, 3>(1.7, 1.0, 0.5)[kind] * mix(0.75, 1.25, r.x) * mix(0.6, 1.0, smoothstep(0.0, 0.5, age));
            let side = rel - up * off;
            if (length(side) > 2000.0 * size) { continue; }
            // What the sky wants where the cloud stands, not here, or it would be cut.
            let there = foot + side;
            let w = weather_at(normalize(frame.up * (RADIUS + frame.altitude) + there));
            let want = column_at(there, w, 1500.0).cover;
            let chance = array<f32, 3>(want * want * 1.6, want * 1.3, want * 1.3)[kind];
            if (r.y > chance) { continue; }
            let a = r.z * 6.2831853;
            let e = -vec2f(dot(side, volumes.east), dot(side, volumes.north));
            let turned = vec2f(e.x * cos(a) - e.y * sin(a), e.x * sin(a) + e.y * cos(a));
            let old = floor(clamp(age * 1.6 + want - 0.5, 0.0, 0.999) * f32(AGES));
            let which = floor(fract(r.x * 17.3 + r.z * 5.1) * f32(SORTS));
            clouds[count] = Cloud(turned / size, size, size * mix(0.38, 0.75, h.y), vec2f(old, which), 1.0 - smoothstep(0.0, 0.25, age));
            count++;
        }
    }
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
        let s = textureSampleLevel(grown, linear, vec3f(q.xy + c.tile, q.z) / vec3f(f32(AGES), f32(SORTS), 1.0), lod);
        var deep = s.x * 3.0 - 1.0;
        deep = select(deep, deep * c.tall, deep < 0.0) - c.faint * 1.5;
        if (deep > best.x) { best = vec2f(deep, s.y); }
    }
    return best;
}

// How much of the sky is a closed sheet or a storm, which clouds standing side by side cannot make.
fn overcast(c: Column, w: vec3f) -> f32 {
    return max(smoothstep(0.62, 0.88, w.r), smoothstep(3800.0, 5000.0, c.tall));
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
    if (volumes.bodies > 0u) { gather(foot, up, v.cell); }
    // Layers of the light's grid.
    let share = tall / 32u;
    let brick = (local.y / 4u * 2u + local.x / 4u) * 32u;
    let corner = (local.y / 2u * 4u + local.x / 2u) * 32u;
    for (var k = 0u; k < tall; k++) {
        let h = FLOOR + (f32(k) + 0.5) * v.rise;
        var now = painted(foot + up * (h - CLOUD_BASE), h, column, v.cell);
        if (volumes.bodies > 0u) {
            now.x -= (1.0 - overcast(column, weather)) * 2.0;
            now = bodies(h, v.cell, now);
        }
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
