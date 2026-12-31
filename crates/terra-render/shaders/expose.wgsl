//!include scene
@group(1) @binding(0) var hdr: texture_2d<f32>;
@group(1) @binding(1) var<storage, read_write> exposure: array<f32>;

const WHITE: f32 = 1.8;              // where the brightest tenth of a picture should lie at least
const LIFT: f32 = 1.7;               // but no further up than this, so dusk stays dusk
const BINS: i32 = 48;                // a third of a stop each, from 2^-9 up

// Log-average luminance over a sparse grid, weighted toward the centre. By that alone snow and
// sunlit clouds come out grey, so the brightest parts are then lifted toward white.
@compute @workgroup_size(1)
fn measure() {
    let size = vec2f(textureDimensions(hdr));
    var sum = 0.0;
    var weight = 0.0;
    var bins: array<f32, 48>;
    for (var y = 0; y < 36; y++) {
        for (var x = 0; x < 64; x++) {
            let uv = (vec2f(f32(x), f32(y)) + 0.5) / vec2f(64.0, 36.0);
            let c = textureLoad(hdr, vec2<i32>(uv * size), 0).rgb;
            let l = dot(c, vec3f(0.2126, 0.7152, 0.0722));
            // Space is not part of the exposure.
            let w = (1.0 - 0.6 * length(uv - 0.5)) * step(1e-4, l) * mix(0.45, 1.4, smoothstep(0.3, 0.7, uv.y));
            sum += log2(clamp(l, 0.002, 200.0)) * w;
            weight += w;
            bins[clamp(i32((log2(max(l, 1e-4)) + 9.0) * 3.0), 0, BINS - 1)] += w;
        }
    }
    let mean = exp2(sum / max(weight, 1.0));
    var goal = clamp(0.18 / mean * pow(mean, 0.12), 0.02, 12.0);
    var above = 0.0;
    var bin = BINS - 1;
    for (; bin > 0; bin--) {
        above += bins[bin];
        if (above > weight * 0.1) { break; }
    }
    let bright = exp2((f32(bin) + 0.5) / 3.0 - 9.0);
    // Sunlit leaves and sand are the brightest things in their pictures too, but nobody expects them white.
    goal *= mix(1.0, clamp(WHITE / (goal * bright), 1.0, LIFT), smoothstep(0.7, 2.0, bright));
    // From space, expose for sunlit land like a photographer would. Metering a dark sea turns its haze
    // to milk.
    goal = mix(goal, min(goal * 0.62, 0.42), smoothstep(80e3, 500e3, frame.altitude));
    let old = exposure[0];
    let rate = select(1.0 - exp(-frame.delta * 2.5), 1.0, old == 0.0 || (frame.flags & 1u) != 0u);
    exposure[0] = exp2(mix(log2(max(old, 1e-3)), log2(goal), rate));
}
