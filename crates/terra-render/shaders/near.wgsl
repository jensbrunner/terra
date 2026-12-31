// What a walker could bump into: trunks and boulders around the camera, read back by the CPU.
//!include flora
struct Found { count: atomic<u32>, spare: vec3<u32>, items: array<Plant, 96> };
@group(1) @binding(0) var<storage, read> groves: array<Grove>;
@group(1) @binding(1) var<storage, read> pool: array<Plant>;
@group(1) @binding(2) var<storage, read_write> found: Found;

@compute @workgroup_size(64)
fn near(@builtin(global_invocation_id) id: vec3<u32>) {
    let grove = groves[id.y];
    let plant = pool[grove.slot * PER_GROVE + id.x];
    let kind = kind_of(plant.look);
    if (plant.look == 0u || kind == BUSH || kind == FERN || kind >= HAY) { return; }
    if (kind > BUSH && size_of(plant.look) < select(0.45, 0.2, kind == SLAB)) { return; }
    let foot = grove.center + plant.at;
    if (dot(foot, foot) > 24.0 * 24.0) { return; }
    let i = atomicAdd(&found.count, 1u);
    if (i < 96u) { found.items[i] = Plant(foot, plant.look); }
}
