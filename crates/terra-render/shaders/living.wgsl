// The land as rivers shape it, for the whole planet at once: one step from a moment to the next.
//
// Land cells are gathered into a list, and everything below runs over that list. Whatever has to
// follow a river from source to sea does so by doubling: each cell learns what the cell it points at
// knows, then points where that one pointed.
//!include sphere
//!include maps

struct Living {
    n: u32, room: u32,              // cells along a face edge; places in the list of land
    hold: f32,                      // how firmly the land keeps its shape against being pulled to its aim: 0 not at all
    unit: f32,                      // counts a metre, for sums of sediment
};
struct Round { now: u32, next: u32, spare: vec2<u32> };

@group(0) @binding(0) var<uniform> living: Living;
@group(0) @binding(1) var aim: texture_2d_array<f32>;           // the land the crust would make, without rivers
@group(0) @binding(2) var climate: texture_2d_array<f32>;
@group(0) @binding(3) var ground: texture_2d_array<f32>;
@group(0) @binding(4) var<storage, read> beyond: array<u32>;    // neighbours of the cells along face edges
@group(0) @binding(5) var<storage, read_write> height: array<f32>;      // of every cell; what was worn, at first
@group(0) @binding(6) var<storage, read_write> place: array<u32>;       // of every cell: where in the list
@group(0) @binding(7) var<storage, read_write> cells: array<u32>;       // the list
@group(0) @binding(8) var<storage, read_write> tally: array<atomic<u32>, 4>;
@group(0) @binding(9) var<storage, read_write> down: array<u32>;        // where water goes next
@group(0) @binding(10) var<storage, read_write> basin: array<atomic<u32>>;
@group(0) @binding(11) var<storage, read_write> way_out: array<atomic<u32>>;   // three lists: level, cell and edge of the lowest pass
@group(0) @binding(12) var<storage, read_write> links: array<vec4<u32>>;  // two lists: two numbers, and where to go on (0: the end)
@group(0) @binding(13) var<storage, read_write> sums: array<atomic<i32>>;      // four lists: water, sediment, and again
@group(0) @binding(14) var<storage, read_write> loose: array<f32>;      // of every cell: worn off in the last pass, metres
@group(0) @binding(15) var<storage, read_write> silt: array<atomic<u32>>;      // of every cell: what rivers bring to the sea
@group(0) @binding(16) var worn_out: texture_storage_2d_array<rg32float, write>;
@group(1) @binding(0) var<uniform> round: Round;

const NONE = 0xffffffffu;
const SEA = 0x80000000u;            // marks a cell of the sea, by its number among all
const DRAINED = 0xfffffffeu;
const FALL = 0.05;                  // metres a cell that water falls at least
const WATER = 0.25;                 // counts a km² of rain
const SETTLES = 0.35;

fn texel(i: u32) -> vec3<u32> {
    let n = living.n;
    return vec3(i % n + 2u, i / n % n + 2u, i / (n * n));
}
fn aim_at(i: u32) -> f32 { let t = texel(i); return textureLoad(aim, t.xy, t.z, 0).x; }

const STEPS = array(vec2(1, 0), vec2(0, 1), vec2(-1, 0), vec2(0, -1), vec2(1, 1), vec2(-1, 1), vec2(-1, -1), vec2(1, -1));
fn neighbor(i: u32, k: u32) -> u32 {
    let n = living.n;
    let x = i % n;
    let y = i / n % n;
    let face = i / (n * n);
    if (x > 0u && y > 0u && x < n - 1u && y < n - 1u) {
        let s = STEPS[k];
        return u32(i32(i) + s.y * i32(n) + s.x);
    }
    var along = 3u * n + x;
    if (x == 0u) { along = y; } else if (x == n - 1u) { along = n + y; } else if (y == 0u) { along = 2u * n + x; }
    return beyond[(face * 4u * n + along) * 8u + k];
}

// Every cell -------------------------------------------------------------------------------------

@compute @workgroup_size(8, 8)
fn begin(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = (id.z * living.n + id.y) * living.n + id.x;
    let a = aim_at(i);
    let e = height[i];
    // Valleys that the sea has taken fill slowly; a delta stays until it sinks.
    height[i] = select(a + max(e, e * 0.6), max(a + e, 1.0), a > 0.0);
    loose[i] = 0.0;
    atomicStore(&silt[i], 0u);
}

@compute @workgroup_size(1)
fn empty() { atomicStore(&tally[0], 0u); }

@compute @workgroup_size(8, 8)
fn list(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = (id.z * living.n + id.y) * living.n + id.x;
    place[i] = NONE;
    if (height[i] <= 0.0) { return; }
    let c = atomicAdd(&tally[0], 1u);
    if (c >= living.room) { return; }
    cells[c] = i;
    place[i] = c;
}

@compute @workgroup_size(1)
fn count() {
    let c = min(atomicLoad(&tally[0]), living.room);
    atomicStore(&tally[0], c);
    atomicStore(&tally[1], (c + 255u) / 256u);
    atomicStore(&tally[2], 1u);
    atomicStore(&tally[3], 1u);
}

fn land(id: vec3<u32>) -> bool { return id.x < atomicLoad(&tally[0]); }

// Where water runs -------------------------------------------------------------------------------

@compute @workgroup_size(256)
fn route(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let i = cells[c];
    let h = height[i];
    var steepest = 0.0;
    var to = NONE;
    for (var k = 0u; k < 8u; k++) {
        let j = neighbor(i, k);
        let slope = (h - max(height[j], 0.0)) * select(1.0, 0.70711, k > 3u);
        if (slope > steepest) {
            steepest = slope;
            to = select(place[j], SEA | j, place[j] == NONE);
        }
    }
    down[c] = to;
    atomicStore(&basin[c], select(select(to, DRAINED, (to & SEA) != 0u), c, to == NONE));
}

@compute @workgroup_size(256)
fn follow(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    var b = atomicLoad(&basin[id.x]);
    for (var k = 0u; k < 4u && b != DRAINED; k++) {
        let next = atomicLoad(&basin[b]);
        if (next == b) { break; }
        b = next;
    }
    atomicStore(&basin[id.x], b);
}

@compute @workgroup_size(256)
fn forget(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    for (var k = 0u; k < 3u; k++) { atomicStore(&way_out[k * living.room + id.x], NONE); }
}

fn basin_of(j: u32) -> u32 {
    let p = place[j];
    return select(atomicLoad(&basin[min(p, living.room - 1u)]), DRAINED, p == NONE);
}

// The lowest pass out of each hollow: first how high, then which cell stands there, then which way.
// Settled in that order all hollows agree which of two passes is lower, so they never chase in a ring.
fn search(c: u32, what: u32) {
    let own = atomicLoad(&basin[c]);
    if (own == DRAINED) { return; }
    let i = cells[c];
    let h = height[i];
    for (var k = 0u; k < 8u; k++) {
        let j = neighbor(i, k);
        if (basin_of(j) == own) { continue; }
        let there = max(height[j], 0.0);
        let level = bitcast<u32>(max(h, there));
        if (what == 0u) { atomicMin(&way_out[own], level); continue; }
        if (level != atomicLoad(&way_out[own])) { continue; }
        let top = select(j, i, h > there || (h == there && i > j));
        if (what == 1u) { atomicMin(&way_out[living.room + own], top); continue; }
        if (top != atomicLoad(&way_out[living.room + own])) { continue; }
        // By the number of the cell on the globe: places in the list change from run to run, a planet must not.
        atomicMin(&way_out[2u * living.room + own], i * 8u + k);
    }
}
@compute @workgroup_size(256)
fn search_level(@builtin(global_invocation_id) id: vec3<u32>) { if (land(id)) { search(id.x, 0u); } }
@compute @workgroup_size(256)
fn search_cell(@builtin(global_invocation_id) id: vec3<u32>) { if (land(id)) { search(id.x, 1u); } }
@compute @workgroup_size(256)
fn search_edge(@builtin(global_invocation_id) id: vec3<u32>) { if (land(id)) { search(id.x, 2u); } }

@compute @workgroup_size(256)
fn join(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    atomicStore(&way_out[c], c);
    if (atomicLoad(&basin[c]) != c) { return; }
    let edge = atomicLoad(&way_out[2u * living.room + c]);
    if (edge == NONE) { return; }
    let source = place[edge / 8u];
    let j = neighbor(edge / 8u, edge % 8u);
    let there = basin_of(j);
    if (there != DRAINED) {
        // Two hollows that spill into each other: one of them stays the bottom.
        let back = atomicLoad(&way_out[2u * living.room + there]);
        if (back != NONE && basin_of(neighbor(back / 8u, back % 8u)) == c && cells[c] < cells[there]) { return; }
    }
    if (source != c) { down[c] = source; }
    down[source] = select(place[j], SEA | j, place[j] == NONE);
    atomicStore(&way_out[c], there);
}

@compute @workgroup_size(256)
fn joined(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    if (atomicLoad(&basin[id.x]) == id.x) { atomicStore(&basin[id.x], atomicLoad(&way_out[id.x])); }
}

// What gathers on the way ------------------------------------------------------------------------

fn link(a: f32, b: f32, to: u32) -> vec4<u32> { return vec4(bitcast<u32>(a), bitcast<u32>(b), to, 0u); }
fn pointer(to: u32) -> u32 { return select(to + 1u, 0u, (to & SEA) != 0u); }    // 0 at the end of a river

@compute @workgroup_size(256)
fn rain(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let t = texel(cells[c]);
    let km2 = 510064472.0 / (6.0 * f32(living.n * living.n));
    atomicStore(&sums[c], i32(textureLoad(climate, t.xy, t.z, 0).y * km2 * WATER));
    atomicStore(&sums[living.room + c], i32(round_off(loose[cells[c]] * living.unit)));
    links[c] = link(0.0, 0.0, pointer(down[c]));
}
fn round_off(v: f32) -> f32 { return floor(v + 0.5); }

@compute @workgroup_size(256)
fn keep(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let room = living.room;
    atomicStore(&sums[round.next * 2u * room + c], atomicLoad(&sums[round.now * 2u * room + c]));
    atomicStore(&sums[(round.next * 2u + 1u) * room + c], atomicLoad(&sums[(round.now * 2u + 1u) * room + c]));
    let to = links[round.now * room + c].z;
    links[round.next * room + c].z = select(links[round.now * room + max(to, 1u) - 1u].z, 0u, to == 0u);
}

@compute @workgroup_size(256)
fn pass_on(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let room = living.room;
    let to = links[round.now * room + c].z;
    if (to == 0u) { return; }
    atomicAdd(&sums[round.next * 2u * room + to - 1u], atomicLoad(&sums[round.now * 2u * room + c]));
    atomicAdd(&sums[(round.next * 2u + 1u) * room + to - 1u], atomicLoad(&sums[(round.now * 2u + 1u) * room + c]));
}

// The new shape ----------------------------------------------------------------------------------

fn drained(c: u32) -> f32 { return max(f32(atomicLoad(&sums[c])) / WATER, 1.0); }
// Where the crust pulls a cell to: land that belongs to it stays land.
fn pull(i: u32) -> f32 { let a = aim_at(i); return select(a, max(a, 2.0), a > 0.0); }

@compute @workgroup_size(256)
fn cut(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let i = cells[c];
    let t = texel(i);
    let water = drained(c);
    let hard = textureLoad(ground, t.xy, t.z, 0).w;
    let km = RADIUS * 0.00157079633 / f32(living.n);
    let bite = 0.030 * (1.6 - 1.2 * hard) * sqrt(water) / km * 6.0;
    // Sediment on its way, as metres over all the land it came from.
    let upstream = max(water / (510064472.0 / (6.0 * f32(living.n * living.n))), 1.0);
    let load = max(f32(atomicLoad(&sums[living.room + c])) / living.unit, 0.0) / upstream;
    let all = 1.0 + living.hold + bite;
    let to = pointer(down[c]);
    let a = (pull(i) + living.hold * height[i] + (1.0 + living.hold) * SETTLES * load) / all;
    links[c] = link(a, select(bite / all, 0.0, to == 0u), to);
}

@compute @workgroup_size(256)
fn cut_on(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    var l = links[round.now * living.room + id.x];
    let to = l.z;
    let l_ = bitcast<vec2f>(l.xy);
    if (to != 0u) {
        let next = links[round.now * living.room + to - 1u];
        let n_ = bitcast<vec2f>(next.xy);
        l = link(l_.x + l_.y * n_.x, l_.y * n_.y, next.z);
    }
    links[round.next * living.room + id.x] = l;
}

// No cell lies below the one its water goes to.
@compute @workgroup_size(256)
fn lift(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let to = pointer(down[id.x]);
    links[id.x] = link(bitcast<f32>(links[id.x].x), FALL, to);
}

@compute @workgroup_size(256)
fn lift_on(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    var l = links[round.now * living.room + id.x];
    let to = l.z;
    let l_ = bitcast<vec2f>(l.xy);
    if (to != 0u) {
        let next = links[round.now * living.room + to - 1u];
        let n_ = bitcast<vec2f>(next.xy);
        l = link(max(l_.x, n_.x + l_.y), l_.y + n_.y, next.z);
    }
    links[round.next * living.room + id.x] = l;
}

@compute @workgroup_size(256)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    if (!land(id)) { return; }
    let c = id.x;
    let i = cells[c];
    let was = (pull(i) + living.hold * height[i]) / (1.0 + living.hold);
    var h = bitcast<f32>(links[c].x);
    if (aim_at(i) > 0.0) { h = max(h, FALL); }
    height[i] = h;
    loose[i] = was - h;
    if (down[c] != NONE && (down[c] & SEA) != 0u) {
        atomicAdd(&silt[down[c] & ~SEA], u32(max(atomicLoad(&sums[living.room + c]), 0)));
    }
}

// Most of what a river brings goes to the deep; the rest builds its delta.
@compute @workgroup_size(8, 8)
fn shore(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = (id.z * living.n + id.y) * living.n + id.x;
    let brought = f32(atomicExchange(&silt[i], 0u)) / living.unit;
    if (brought > 0.0 && height[i] <= 0.0) {
        height[i] += min(min(brought * 0.02, 60.0), 1.5 - height[i]);
    }
}

@compute @workgroup_size(8, 8)
fn show(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = i32(living.n);
    let at = vec2<i32>(id.xy) - 2;
    if (any(at >= vec2(n + 2))) { return; }
    var i = (id.z * living.n + u32(at.y)) * living.n + u32(at.x);
    if (any(at < vec2(0)) || any(at >= vec2(n))) {
        let s = locate(face_direction(id.z, (vec2f(at) + 0.5) / f32(n) * 2.0 - 1.0));
        let p = clamp(vec2<i32>((s.uv * 0.5 + 0.5) * f32(n)), vec2(0), vec2(n - 1));
        i = (s.face * living.n + u32(p.y)) * living.n + u32(p.x);
    }
    let c = place[i];
    var water = 0.0;
    if (c != NONE) { water = log2(1.0 + drained(c)); }
    textureStore(worn_out, id.xy, id.z, vec4f(height[i] - aim_at(i), water, 0.0, 0.0));
}
