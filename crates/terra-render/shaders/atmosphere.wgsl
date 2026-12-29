// Hillaire-style atmosphere. Distances in kilometres from the planet's centre.

const GROUND_KM: f32 = 6371.0;
const TOP_KM: f32 = 6471.0;
const PI: f32 = 3.14159265;
const RAYLEIGH: vec3f = vec3f(5.802e-3, 13.558e-3, 33.1e-3);
const MIE_SCATTER: f32 = 3.2e-3;
const MIE_EXTINCT: f32 = 3.6e-3;
const OZONE: vec3f = vec3f(0.650e-3, 1.881e-3, 0.085e-3);

struct Medium { rayleigh: vec3f, mie: f32, extinction: vec3f };

fn medium(altitude: f32) -> Medium {
    let r = RAYLEIGH * exp(-max(altitude, 0.0) / 8.0);
    let m = exp(-max(altitude, 0.0) / 1.2);
    let o = OZONE * max(0.0, 1.0 - abs(altitude - 25.0) / 15.0);
    return Medium(r, m * MIE_SCATTER, r + m * MIE_EXTINCT + o);
}

// Distances along the ray to a sphere, or -1 when it misses. Stable near the surface.
fn hit_sphere(r: f32, mu: f32, radius: f32) -> vec2f {
    let c = (r - radius) * (r + radius);
    let b = r * mu;
    let disc = b * b - c;
    if (disc < 0.0) { return vec2f(-1.0); }
    let s = sqrt(disc);
    let k = -(b + select(-s, s, b >= 0.0));
    if (k == 0.0) { return vec2f(0.0); }
    let t = vec2f(k, c / k);
    return vec2f(min(t.x, t.y), max(t.x, t.y));
}

fn rayleigh_phase(mu: f32) -> f32 { return 3.0 / (16.0 * PI) * (1.0 + mu * mu); }

fn mie_phase(mu: f32) -> f32 {
    let g = 0.8;
    return 3.0 / (8.0 * PI) * (1.0 - g * g) * (1.0 + mu * mu)
        / ((2.0 + g * g) * pow(1.0 + g * g - 2.0 * g * mu, 1.5));
}

// Transmittance LUT parameterisation (Bruneton).
fn transmittance_uv(r: f32, mu: f32) -> vec2f {
    let h = sqrt(TOP_KM * TOP_KM - GROUND_KM * GROUND_KM);
    let rho = sqrt(max(0.0, (r - GROUND_KM) * (r + GROUND_KM)));
    let d = max(0.0, -r * mu + sqrt(max(0.0, r * r * (mu * mu - 1.0) + TOP_KM * TOP_KM)));
    let lo = TOP_KM - r;
    return vec2f((d - lo) / (rho + h - lo), rho / h);
}
