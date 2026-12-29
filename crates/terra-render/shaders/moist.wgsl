// Moisture on the wind. Warm sea feeds it, cold and rising air wrings it out; the wind draws it into fronts.
//!include aloft

struct Job { face: u32, row: u32, dt: f32, time: f32, day: i32, part: f32, spare: vec2f };
@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var winds: texture_2d_array<f32>;
@group(0) @binding(2) var land_height: texture_2d_array<f32>;
@group(0) @binding(3) var land_climate: texture_2d_array<f32>;
@group(0) @binding(4) var linear: sampler;
// x: water in the air, against what it holds at 15 °C; y: ice cloud aloft; z: how fast air has been rising,
// 1e-5/s; w: storm towers.
@group(0) @binding(5) var before: texture_2d_array<f32>;
@group(0) @binding(6) var after: texture_storage_2d_array<rgba16float, write>;

// Through sixteen cells in nine looks: straight lines between four would wash the fronts out.
fn sharp(d: vec3f) -> vec4f {
    let size = f32(textureDimensions(before).x);
    let at = gutter_uv(d, size);
    let layer = u32(at.z);
    let q = at.xy * size - 0.5;
    let base = floor(q);
    let f = q - base;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let a = (base - 0.5) / size;
    let b = (base + 0.5 + w2 / w12) / size;
    let c = (base + 2.5) / size;
    let mid = textureSampleLevel(before, linear, b, layer, 0.0);
    let left = textureSampleLevel(before, linear, vec2f(a.x, b.y), layer, 0.0);
    let right = textureSampleLevel(before, linear, vec2f(c.x, b.y), layer, 0.0);
    let down = textureSampleLevel(before, linear, vec2f(b.x, a.y), layer, 0.0);
    let up = textureSampleLevel(before, linear, vec2f(b.x, c.y), layer, 0.0);
    // The corners weigh next to nothing.
    let sum = mid * w12.x * w12.y + left * w0.x * w12.y + right * w3.x * w12.y + down * w12.x * w0.y + up * w12.x * w3.y;
    let share = w12.x * w12.y + (w0.x + w3.x) * w12.y + w12.x * (w0.y + w3.y);
    return clamp(sum / share, min(mid, min(min(left, right), min(down, up))), max(mid, max(max(left, right), max(down, up))));
}

@compute @workgroup_size(8, 8)
fn carry(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(after).x;
    if (max(id.x, id.y) >= size) { return; }
    let inner = f32(size) - 2.0 * f32(GUTTER);
    let d = face_direction(job.face, (vec2f(id.xy) + 0.5 - f32(GUTTER)) / inner * 2.0 - 1.0);
    let low = wind_at(d, false);
    let high = wind_at(d, true);
    let reach = job.dt / RADIUS;
    let drives = mix(low.xyz, high.xyz, 0.30);
    var now = vec4f(0.0);
    if (job.day >= 0) {
        now = sharp(normalize(d - drives * reach));
        now.y = sharp(normalize(d - high.xyz * reach)).y;
    }
    let map = gutter_uv(d, f32(textureDimensions(land_height).x));
    let climate = climate_of(textureSampleLevel(land_climate, linear, map.xy, u32(map.z), 0.0));
    let land = smoothstep(-20.0, 60.0, textureSampleLevel(land_height, linear, map.xy, u32(map.z), 0.0).x);
    let most = holds(high.w);
    let wet = wetness(climate.rain);

    // Patches a few hundred kilometres wide give more or less, and change from day to day.
    let day = max(job.day, 0);
    let patches = mix(noise(d * 7.0, day) + noise(d * 19.0, day) + 0.7 * noise(d * 53.0, day),
        noise(d * 7.0, day + 1) + noise(d * 19.0, day + 1) + 0.7 * noise(d * 53.0, day + 1), job.part);
    let aim = most * clamp(mix(0.36, 0.84, wet) + 0.42 * patches, 0.08, 1.25);
    let gains = mix(1.0e5, 1.7e5, land);
    if (job.day < 0) { now = vec4f(aim, 0.0, 0.0, 0.0); }
    now.x += (aim - now.x) * job.dt / select(2.6e5, gains, now.x < aim);
    now.z += (low.w - now.z) * job.dt / 9000.0;
    let share = now.x / most * (1.0 + 0.25 * clamp(now.z, -2.0, 3.0));
    // Rising air rains, sinking air dries.
    let rain = max(share - 0.92, 0.0);
    now.x -= min(rain, 1.0) * most * job.dt / 2.4e4;
    now.x *= 1.0 - max(-now.z, 0.0) * 0.7e-5 * job.dt;
    let warm = smoothstep(4.0, 24.0, high.w);
    let builds = clamp(rain * 4.0 + max(now.z, 0.0) * 0.30 * smoothstep(0.7, 0.95, share), 0.0, 1.5);
    now.w += (min(builds * mix(0.35, 1.0, warm), 1.0) - now.w) * job.dt / 1.1e4;
    now.y += (min(builds, 1.0) * 1.6 * (1.0 - now.y)) * job.dt / 1.4e4 - now.y * job.dt / 5.0e4;
    textureStore(after, id.xy, job.face, max(now, vec4f(0.0, 0.0, -9.0, 0.0)));
}
