// Temporal anti-aliasing and upscaling. History lives at output resolution.
//!include scene
@group(1) @binding(0) var current: texture_2d<f32>;   // rgb, distance in km in a, below zero for clouds
@group(1) @binding(1) var history: texture_2d<f32>;
@group(1) @binding(2) var<storage, read> exposure: array<f32>;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Screen { return screen_triangle(i); }

fn squash(c: vec3f) -> vec3f { return c / (1.0 + max(c.r, max(c.g, c.b))); }
fn stretch(c: vec3f) -> vec3f { return c / max(1e-3, 1.0 - max(c.r, max(c.g, c.b))); }
fn to_ycocg(c: vec3f) -> vec3f {
    return vec3f(dot(c, vec3f(0.25, 0.5, 0.25)), dot(c, vec3f(0.5, 0.0, -0.5)), dot(c, vec3f(-0.25, 0.5, -0.25)));
}
fn from_ycocg(c: vec3f) -> vec3f { return vec3f(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z); }

fn sharp_history(uv: vec2f) -> vec4f {
    // Five-tap Catmull-Rom.
    let size = vec2f(textureDimensions(history));
    let p = uv * size;
    let c = floor(p - 0.5) + 0.5;
    let f = p - c;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (c - 1.0) / size;
    let t3 = (c + 2.0) / size;
    let t12 = (c + w2 / w12) / size;
    var r = textureSampleLevel(history, linear, vec2f(t12.x, t0.y), 0.0) * w12.x * w0.y;
    r += textureSampleLevel(history, linear, vec2f(t0.x, t12.y), 0.0) * w0.x * w12.y;
    r += textureSampleLevel(history, linear, t12, 0.0) * w12.x * w12.y;
    r += textureSampleLevel(history, linear, vec2f(t3.x, t12.y), 0.0) * w3.x * w12.y;
    r += textureSampleLevel(history, linear, vec2f(t12.x, t3.y), 0.0) * w12.x * w3.y;
    let w = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return max(r / w, vec4f(0.0));
}

@fragment
fn fragment(in: Screen) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(current));
    let expose = exposure[0];
    // Sub-pixel position of this output pixel in the jittered render.
    let p = in.uv * size + frame.jitter;
    let center = floor(p);
    var sum = vec3f(0.0);
    var weight = 0.0;
    var best = 0.0;
    var m1 = vec3f(0.0);
    var m2 = vec3f(0.0);
    var near = 1e12;
    var clouded = false;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(vec2<i32>(center) + vec2(x, y), vec2(0), vec2<i32>(size) - 1);
            let s = textureLoad(current, q, 0);
            let c = to_ycocg(squash(s.rgb * expose));
            let d = vec2f(q) + 0.5 - p;
            let w = exp(-dot(d, d) * 2.3);
            sum += c * w;
            weight += w;
            best = max(best, w);
            m1 += c;
            m2 += c * c;
            if (abs(s.a) < near) {
                near = abs(s.a);
                clouded = s.a < 0.0;
            }
        }
    }
    let fresh = sum / weight;
    let mean = m1 / 9.0;
    let spread = sqrt(max(m2 / 9.0 - mean * mean, vec3f(0.0)));
    let at = view_ray(in.uv) * near * 1000.0 - select(vec3f(0.0), frame.moved.xyz, clouded);
    let clip = frame.previous_clip * vec4f(at, 1.0);
    let uv = clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
    var out = fresh;
    var age = 0.0;
    if (clip.w > 0.0 && all(uv > vec2f(0.0)) && all(uv < vec2f(1.0)) && frame.frame > 0u && (frame.flags & 2u) == 0u) {
        let old = sharp_history(uv);
        let motion = length((uv - in.uv) * vec2f(textureDimensions(history)));
        let slack = mix(1.6, 1.0, saturate(motion * 0.2));
        let past = to_ycocg(squash(old.rgb * expose));
        let kept = clamp(past, mean - spread * slack, mean + spread * slack);
        age = min(old.a, 24.0) * (1.0 - saturate(length(past - kept) * 3.0) * 0.5);
        let blend = max(best / (age + best), 0.045 * best);
        out = mix(kept, fresh, blend);
        age += best;
    } else {
        age = best;
    }
    return vec4f(max(stretch(from_ycocg(out)), vec3f(0.0)) / expose, age);
}
