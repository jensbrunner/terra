// The weather as a flat map of the planet, to judge it by: clouds above, winds and warmth below.
//!include aloft

@group(0) @binding(0) var winds: texture_2d_array<f32>;
@group(0) @binding(1) var land_height: texture_2d_array<f32>;
@group(0) @binding(2) var land_climate: texture_2d_array<f32>;
@group(0) @binding(3) var linear: sampler;
@group(0) @binding(4) var painted: texture_2d_array<f32>;
// Per point: the map as two packed colours, then low cloud, tall, ice, speed near the ground, speed aloft, warmth.
@group(0) @binding(5) var<storage, read_write> chart: array<vec4f>;

const WIDE: u32 = 1440u;

@compute @workgroup_size(8, 8)
fn draw(@builtin(global_invocation_id) id: vec3<u32>) {
    let lon = (f32(id.x) + 0.5) / f32(WIDE) * 6.2831853 - 3.1415927;
    let lat = 1.5707963 - (f32(id.y) + 0.5) / f32(WIDE) * 6.2831853;
    let d = vec3f(cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat));
    let map = gutter_uv(d, f32(textureDimensions(land_height).x));
    let height = textureSampleLevel(land_height, linear, map.xy, u32(map.z), 0.0).x;
    let climate = climate_of(textureSampleLevel(land_climate, linear, map.xy, u32(map.z), 0.0));
    let at = locate(d);
    let w = textureSampleLevel(painted, linear, at.uv * 0.5 + 0.5, at.face, 0.0);
    let low = wind_at(d, false);
    let high = wind_at(d, true);
    let ground = mix(vec3f(0.02, 0.06, 0.14), mix(vec3f(0.30, 0.24, 0.14), vec3f(0.07, 0.14, 0.05), wetness(climate.rain)), smoothstep(-20.0, 20.0, height));
    var sky = mix(ground, vec3f(0.80, 0.82, 0.85) * mix(0.75, 1.15, w.g), w.r * 0.95);
    sky = mix(sky, vec3f(0.95, 0.95, 1.0), w.b * 0.45);
    let heat = clamp((high.w + 30.0) / 65.0, 0.0, 1.0);
    var under = mix(mix(vec3f(0.05, 0.10, 0.45), vec3f(0.15, 0.50, 0.45), smoothstep(0.0, 0.5, heat)), vec3f(0.75, 0.25, 0.05), smoothstep(0.5, 1.0, heat));
    under *= 0.35 + length(high.xyz) / 60.0 + 0.25 * smoothstep(-20.0, 20.0, height);
    let east = normalize(vec3f(-d.y, d.x, 0.0));
    let i = (id.y * WIDE + id.x) * 3u;
    chart[i] = vec4f(sqrt(sky), dot(low.xyz, east));
    chart[i + 1u] = vec4f(sqrt(under), length(high.xyz));
    chart[i + 2u] = vec4f(w.r, w.b, length(low.xyz), high.w);
}
