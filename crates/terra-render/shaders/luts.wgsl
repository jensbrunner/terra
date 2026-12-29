//!include atmosphere
@group(0) @binding(0) var transmittance_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(1) var multi_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var irradiance_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(0) var transmittance: texture_2d<f32>;
@group(1) @binding(1) var multi: texture_2d<f32>;
@group(1) @binding(2) var linear: sampler;

@compute @workgroup_size(8, 8)
fn build_transmittance(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2f(textureDimensions(transmittance_out));
    let uv = vec2f(id.xy) / (size - 1.0);
    let h = sqrt(TOP_KM * TOP_KM - GROUND_KM * GROUND_KM);
    let rho = h * uv.y;
    let r = sqrt(rho * rho + GROUND_KM * GROUND_KM);
    let lo = TOP_KM - r;
    let d = lo + uv.x * (rho + h - lo);
    var mu = 1.0;
    if (d > 0.0) { mu = clamp((h * h - rho * rho - d * d) / (2.0 * r * d), -1.0, 1.0); }
    var depth = vec3f(0.0);
    for (var i = 0; i < 64; i++) {
        let t = (f32(i) + 0.5) / 64.0 * d;
        depth += medium(sqrt(r * r + t * t + 2.0 * r * mu * t) - GROUND_KM).extinction;
    }
    textureStore(transmittance_out, id.xy, vec4f(exp(-depth * d / 64.0), 1.0));
}

fn sun_through(r: f32, mu: f32) -> vec3f {
    if (hit_sphere(r, mu, GROUND_KM - 0.01).x > 0.0) { return vec3f(0.0); }
    let size = vec2f(textureDimensions(transmittance));
    let uv = transmittance_uv(r, mu) * (1.0 - 1.0 / size) + 0.5 / size;
    return textureSampleLevel(transmittance, linear, uv, 0.0).rgb;
}

fn sphere_direction(i: i32, count: i32) -> vec3f {
    let z = 1.0 - (2.0 * f32(i) + 1.0) / f32(count);
    let a = f32(i) * 2.39996323;
    let s = sqrt(1.0 - z * z);
    return vec3f(cos(a) * s, sin(a) * s, z);
}

@compute @workgroup_size(8, 8)
fn build_multi(@builtin(global_invocation_id) id: vec3<u32>) {
    let uv = vec2f(id.xy) / (vec2f(textureDimensions(multi_out)) - 1.0);
    let sun_mu = uv.x * 2.0 - 1.0;
    let r = GROUND_KM + 0.01 + uv.y * uv.y * (TOP_KM - GROUND_KM - 0.02);
    let sun = vec3f(sqrt(max(0.0, 1.0 - sun_mu * sun_mu)), 0.0, sun_mu);
    var light = vec3f(0.0);
    var transfer = vec3f(0.0);
    for (var i = 0; i < 64; i++) {
        let d = sphere_direction(i, 64);
        let ground = hit_sphere(r, d.z, GROUND_KM);
        let far = select(hit_sphere(r, d.z, TOP_KM).y, ground.x, ground.x > 0.0);
        let dt = far / 24.0;
        var through = vec3f(1.0);
        for (var k = 0; k < 24; k++) {
            let p = vec3f(0.0, 0.0, r) + d * (f32(k) + 0.5) * dt;
            let pr = length(p);
            let m = medium(pr - GROUND_KM);
            let step = exp(-m.extinction * dt);
            let scatter = m.rayleigh + m.mie;
            let integral = (1.0 - step) / max(m.extinction, vec3f(1e-7));
            light += through * integral * scatter * sun_through(pr, dot(p, sun) / pr) / (4.0 * PI);
            transfer += through * integral * scatter;
            through *= step;
        }
        if (ground.x > 0.0) {
            let n = normalize(vec3f(0.0, 0.0, r) + d * far);
            light += through * sun_through(GROUND_KM, dot(n, sun)) * max(0.0, dot(n, sun)) * 0.2 / PI;
        }
    }
    let psi = light / 64.0 / (1.0 - min(transfer / 64.0, vec3f(0.95)));
    textureStore(multi_out, id.xy, vec4f(psi, 1.0));
}

// Diffuse sky irradiance on level ground, by sun elevation and altitude.
@compute @workgroup_size(8, 8)
fn build_irradiance(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2f(textureDimensions(irradiance_out));
    let uv = vec2f(id.xy) / (size - 1.0);
    let sun_mu = uv.x * 1.4 - 0.4;
    let r = GROUND_KM + 0.01 + uv.y * uv.y * 60.0;
    let sun = vec3f(sqrt(max(0.0, 1.0 - sun_mu * sun_mu)), 0.0, sun_mu);
    var sum = vec3f(0.0);
    for (var i = 0; i < 128; i++) {
        var d = sphere_direction(i, 128);
        d.z = abs(d.z);
        let dt = hit_sphere(r, d.z, TOP_KM).y / 20.0;
        let mu = dot(d, sun);
        var through = vec3f(1.0);
        var light = vec3f(0.0);
        for (var k = 0; k < 20; k++) {
            let p = vec3f(0.0, 0.0, r) + d * (f32(k) + 0.5) * dt;
            let pr = length(p);
            let ps = dot(p, sun) / pr;
            let m = medium(pr - GROUND_KM);
            let step = exp(-m.extinction * dt);
            let ms = textureSampleLevel(multi, linear, vec2f(ps * 0.5 + 0.5, sqrt((pr - GROUND_KM) / (TOP_KM - GROUND_KM))), 0.0).rgb;
            let source = sun_through(pr, ps) * (m.rayleigh * rayleigh_phase(mu) + m.mie * mie_phase(mu))
                + ms * (m.rayleigh + m.mie);
            light += through * source * (1.0 - step) / max(m.extinction, vec3f(1e-7));
            through *= step;
        }
        sum += light * d.z;
    }
    textureStore(irradiance_out, id.xy, vec4f(sum * 2.0 * PI / 128.0, 1.0));
}
