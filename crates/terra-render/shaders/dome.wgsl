// Upper half of the sky on a rectangle: x goes round, y climbs, finest near the horizon.
fn dome_ray(uv: vec2f) -> vec3f {
    let turn = (uv.x - 0.5) * 6.2831853;
    let climb = uv.y * uv.y * QUARTER_PI * 2.0;
    let north = cross(frame.up, frame.wind);
    return (frame.wind * cos(turn) + north * sin(turn)) * cos(climb) + frame.up * sin(climb);
}
fn dome_uv(ray: vec3f) -> vec2f {
    let north = cross(frame.up, frame.wind);
    let turn = atan2(dot(ray, north), dot(ray, frame.wind)) / 6.2831853 + 0.5;
    let climb = asin(clamp(dot(ray, frame.up), 0.0, 1.0));
    return vec2f(turn, sqrt(climb / (QUARTER_PI * 2.0)));
}
