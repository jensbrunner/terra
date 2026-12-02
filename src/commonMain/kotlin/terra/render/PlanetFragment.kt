package terra.render

import korlibs.image.color.RGBA

private fun RGBA.glsl() = "vec3($rf, $gf, $bf)"

internal fun planetFragment(): String {
    val bands = terrainBands.joinToString("\n") { band ->
        """
        if (distance < ${band.fadesBy}) {
            detail += ravines(basis * ${band.frequency} + offset + warp * 1.7) * ${band.amplitude} *
                (1.0 - smoothstep(${band.fadesFrom}, ${band.fadesBy}, distance));
        }
        """.trimIndent()
    }
    return """
        #ifdef GL_ES
        #extension GL_OES_standard_derivatives : enable
        precision highp float;
        #endif
        varying vec2 v_Tex;
        uniform sampler2D u_PlanetTerrain, u_PlanetAppearance, u_PlanetDetail;
        uniform vec4 right, up, look, zenith, sun, edgeA, edgeB, edgeC, textureInfo, detailInfo;

        const float R = $PLANET_RADIUS_KM;
        const vec3 air = vec3(0.43, 0.61, 0.83);
        const vec3 skyLight = vec3(0.42, 0.62, 0.89);
        #define altitude (zenith.w)
        #define eyeRadius (R + altitude)
        #define eye (zenith.xyz * eyeRadius)
        #define phase (textureInfo.z)

        vec2 atlasCoordinates(vec3 p) {
            // Guard columns duplicate the opposite longitude.
            float longitude = atan(p.y, p.x) * 0.159154943 + 0.5;
            return vec2((1.5 + longitude * (textureInfo.x - 2.0)) / textureInfo.x,
                0.5 - atan(p.z, max(length(p.xy), 1e-9)) * 0.318309886);
        }

        vec4 appearance(vec2 uv, float band) {
            float rows = textureInfo.y;
            return texture2D(u_PlanetAppearance, vec2(uv.x, (band * rows + 0.5 + uv.y * (rows - 1.0)) / (3.0 * rows)));
        }

        float decodeHeight(vec4 packedHeight) {
            return (dot(packedHeight.rg, vec2(65280.0, 255.0)) - 32768.0) * 0.0005;
        }

        vec2 sliceCoordinates(vec2 xy, float slice) {
            vec2 offset = vec2(mod(slice, ${PlanetNoise.ACROSS}.0), floor(slice / ${PlanetNoise.ACROSS}.0));
            return (offset * ${PlanetNoise.SLICE}.0 + xy + 1.5 + vec2(0.0, detailInfo.z)) / detailInfo.xy;
        }

        vec3 noiseVolume(vec3 p) {
            vec3 cell = mod(floor(p), ${PlanetNoise.SIZE}.0);
            vec3 t = smoothstep(vec3(0.0), vec3(1.0), fract(p));
            vec2 xy = cell.xy + t.xy;
            return mix(texture2D(u_PlanetDetail, sliceCoordinates(xy, cell.z)).rgb,
                texture2D(u_PlanetDetail, sliceCoordinates(xy, mod(cell.z + 1.0, ${PlanetNoise.SIZE}.0))).rgb, t.z) * 2.0 - 1.0;
        }

        float ravines(vec3 p) {
            vec3 noise = noiseVolume(p);
            float trough = 1.0 - smoothstep(0.0, 0.57, abs(noise.y + 0.27));
            float ravine = trough * trough * smoothstep(-0.12, 0.62, noise.z - noise.x * 0.5);
            return 0.91 * noise.x + 0.23 * noise.y - 0.58 * ravine + 0.08;
        }

        float shoreDisplacement(float elevation, float ruggedness, float distance, vec3 metric, vec3 seed) {
            float fade = (1.0 - smoothstep(0.06, 0.48, abs(elevation))) * (1.0 - smoothstep(450.0, 2300.0, distance));
            if (fade == 0.0) return 0.0;
            float irregularity = noiseVolume(metric * 0.105 + seed).x * 0.068 +
                noiseVolume(metric * 0.71 + seed).y * 0.023 * (1.0 - smoothstep(35.0, 260.0, distance));
            return irregularity * (0.37 + 0.63 * ruggedness) * fade;
        }

        vec4 channelTexel(float x, float y) {
            return texture2D(u_PlanetDetail, (vec2(x, y) + 0.5) / detailInfo.xy);
        }

        vec4 channelRecord(float reach, float field) {
            float sampleIndex = reach * ${CHANNEL_RECORD_SIZE}.0 + field;
            return channelTexel(mod(sampleIndex, detailInfo.x),
                floor(sampleIndex / detailInfo.x) + textureInfo.y * ${CHANNEL_LOOKUPS}.0);
        }

        float unpackCoordinate(vec4 packedCoordinate) {
            return dot(packedCoordinate.rgb, vec3(16711680.0, 65280.0, 255.0)) / 16777215.0 - 0.5;
        }

        vec3 channelEnd(float reach, float field) {
            float longitude = unpackCoordinate(channelRecord(reach, field)) * 6.283185307;
            float latitude = unpackCoordinate(channelRecord(reach, field + 1.0)) * 3.141592654;
            return vec3(cos(latitude) * vec2(cos(longitude), sin(longitude)), sin(latitude));
        }

        // Carve the banks and fill the inner channel up to its downstream profile.
        vec2 channelSurface(vec3 p, vec2 uv, float bed, float distance) {
            if (distance >= $CHANNEL_RANGE_KM) return vec2(bed, 0.0);
            vec2 texel = floor(vec2(uv.x * textureInfo.x, 0.5 + uv.y * (textureInfo.y - 1.0)));
            float bottom = bed;
            float strongest = 0.0;
            float visible = 0.0;
            float fade = 1.0 - smoothstep(175.0, $CHANNEL_RANGE_KM, distance);
            for (int i = 0; i < $CHANNEL_LOOKUPS; ++i) {
                vec4 code = channelTexel(texel.x, texel.y + float(i) * textureInfo.y);
                float reach = floor(dot(code.rg, vec2(65280.0, 255.0)) + 0.5) - 1.0;
                if (reach < 0.0) break;
                vec3 start = channelEnd(reach, 0.0);
                vec3 end = channelEnd(reach, 2.0);
                vec3 tangent = end - start;
                float t = clamp(dot(p - start, tangent) / dot(tangent, tangent), 0.0, 1.0);
                vec4 head = channelRecord(reach, 4.0);
                float source = decodeHeight(head);
                float outlet = decodeHeight(channelRecord(reach, 5.0));
                float bend = (0.25 + 0.75 * (1.0 - smoothstep(0.07, 1.4, source - outlet))) *
                    cos(dot(start, vec3(19.0, 23.0, 31.0))) * 3.1;
                vec3 curve = normalize(start + tangent * t +
                    normalize(cross(start, end)) * (bend * sin(3.141592654 * t) * sin(7.5 * t) / R));
                float lateral = length(p - curve) * R;
                float width = head.b * $CHANNEL_WIDTH_KM;
                float influence = (1.0 - smoothstep(width * 0.58, $CHANNEL_VALLEY_KM, lateral)) * fade;
                float level = mix(source, outlet, t);
                if (influence > strongest) {
                    strongest = influence;
                    float depth = $CHANNEL_BED_DEPTH_KM * smoothstep(width * 0.36, width * 0.84, lateral);
                    bottom = mix(bed, max(level - depth, 0.0), influence);
                }
                float footprint = distance * textureInfo.w;
                visible = max(visible, (1.0 - smoothstep(width * 0.34, width * 0.65 + footprint * 0.58, lateral)) *
                    min(1.0, width / max(0.001, 0.72 * footprint)) * fade);
            }
            return vec2(bottom, visible);
        }

        // Visible surface height, signed bed elevation, lake depth in km, river coverage.
        vec4 terrainAt(vec3 p, float distance, bool channels) {
            vec2 uv = atlasCoordinates(p);
            float rows = textureInfo.y;
            vec4 base = texture2D(u_PlanetTerrain, vec2(uv.x, (0.5 + uv.y * (rows - 1.0)) / rows));
            float elevation = decodeHeight(base);
            vec3 metric = p * R;
            vec3 offset = phase * vec3(1.0, 0.63, -0.47);
            elevation += shoreDisplacement(elevation, base.b, distance, metric, offset);
            if (elevation <= 0.0) return vec4(0.0, elevation, 0.0, 0.0);
            float detail = 0.0;
            if (distance < ${terrainBands.first().fadesBy}) {
                vec3 basis = vec3(metric.x + 0.38 * metric.y, metric.y * 0.72 - 0.25 * metric.z, metric.z * 1.29);
                vec3 warp = noiseVolume(metric * 0.026 + offset);
                $bands
            }
            float amount = smoothstep(0.04, 0.73, elevation) *
                (0.018 + 0.73 * base.b + 0.54 * smoothstep(0.33, 1.85, elevation));
            float bed = max(elevation + detail * amount, elevation * 0.15);
            vec2 channel = channels ? channelSurface(p, uv, bed, distance) : vec2(bed, 0.0);
            vec4 lake = appearance(uv, 1.0);
            float lakeDepth = max(decodeHeight(lake) / max(lake.b, 0.001) - channel.x, 0.0) * smoothstep(0.23, 0.52, lake.b);
            return vec4(channel.x + lakeDepth, bed, lakeDepth, channel.y);
        }

        float heightAlong(float t, float b, float radial) {
            return (altitude * (R + eyeRadius) + t * (2.0 * b + t)) / (radial + R);
        }

        float gapAt(vec3 ray, float b, float t) {
            vec3 position = eye + ray * t;
            float radial = length(position);
            return heightAlong(t, b, radial) - terrainAt(position / radial, t, true).x;
        }

        // Entry, exit and discriminant. The near root avoids subtracting similar distances.
        vec3 shell(float b, float level) {
            float c = (altitude - level) * (eyeRadius + R + level);
            float discriminant = b * b - c;
            float exit = -b + sqrt(max(discriminant, 0.0));
            return vec3(c / max(abs(exit), 0.001), exit, discriminant);
        }

        float surfaceHit(vec3 ray, float b) {
            vec3 bounds = shell(b, $TERRAIN_CEILING_KM);
            if (bounds.z < 0.0 || b >= 0.0) return -1.0;
            vec3 sea = shell(b, 0.0);
            float limit = sea.z >= 0.0 ? sea.x : -b;
            float t = max(0.0, bounds.x);
            float previous = t;
            float previousGap = 0.0;
            for (int i = 0; i < $TRACE_STEPS; ++i) {
                float gap = gapAt(ray, b, t);
                if (gap <= $TRACE_EPSILON_KM) {
                    if (i == 0 || t - previous < 0.008) return t;
                    // The marcher already leaves a narrow bracket. Interpolate the
                    // crossing and refine at grazing angles, where relief is most visible.
                    float hit = clamp((previous * gap - t * previousGap) / min(gap - previousGap, -1e-6), previous, t);
                    if (-(b + t) / R < 0.42) {
                        float middleGap = gapAt(ray, b, hit);
                        if (middleGap > 0.0) {
                            previous = hit;
                            previousGap = middleGap;
                        } else {
                            t = hit;
                            gap = middleGap;
                        }
                        hit = clamp((previous * gap - t * previousGap) / min(gap - previousGap, -1e-6), previous, t);
                    }
                    return hit;
                }
                if (t >= limit) break;
                previous = t;
                previousGap = gap;
                float descent = max(0.0, -(b + t) / R);
                t = min(limit, t + max(0.013, gap / (0.27 + descent)));
            }
            return sea.z >= 0.0 ? sea.x : -1.0;
        }

        float cloudAt(vec3 p, float distance) {
            float coverage = appearance(atlasCoordinates(p), 2.0).r;
            vec3 q = p * 370.0 + phase;
            vec3 cell = noiseVolume(q);
            float broad = cell.x + 0.37 * noiseVolume(q * 3.19 + cell.yzx * 1.3).y;
            float broken = noiseVolume(q * 11.7).z * (1.0 - smoothstep(450.0, 2200.0, distance));
            return smoothstep(0.38, 0.72, coverage + broad * 0.36 + broken * 0.13) * smoothstep(0.12, 0.41, coverage);
        }

        float daylight(vec3 point) {
            return smoothstep(-0.12, 0.33, dot(point, sun.xyz));
        }

        vec3 shadeSurface(vec3 ray, vec3 p, float distance) {
            vec4 surface = terrainAt(p, distance, true);
            vec2 uv = atlasCoordinates(p);
            vec4 weather = appearance(uv, 2.0);
            vec3 albedo = appearance(uv, 0.0).rgb;
            vec3 normal = p;
            vec3 color;
            if (surface.y <= 0.0 || surface.z > 0.006) {
                vec3 scatter = mix(${LandscapeColors.deep.glsl()}, ${LandscapeColors.shelf.glsl()},
                    exp(min(surface.y, 0.0) / 0.20) * 0.82);
                if (surface.z > 0.006) {
                    scatter = mix(albedo, ${LandscapeColors.lake.glsl()}, smoothstep(0.002, 0.040, surface.z));
                }
                if (distance < 58.0) {
                    vec3 wave = noiseVolume(p * 38400.0 + phase);
                    normal = normalize(p + wave * (0.055 * (1.0 - smoothstep(13.0, 58.0, distance))));
                }
                float facing = clamp(dot(normal, -ray), 0.0, 1.0);
                float fresnel = 0.02 + 0.64 * pow(1.0 - facing, 5.0);
                float glint = pow(max(dot(normal, normalize(sun.xyz - ray)), 0.0), 132.0) * 0.31;
                color = mix(scatter * scatter, skyLight * skyLight * 0.32, fresnel) + glint * (1.0 - weather.b);
                vec3 ice = ${LandscapeColors.ice.glsl()};
                color = mix(color, ice * ice, weather.b * smoothstep(0.0, 0.43, weather.b));
                if (surface.y <= 0.0) {
                    float beach = 1.0 - smoothstep(0.001, clamp(distance * 0.000020, 0.006, 0.11), -surface.y);
                    color = mix(color, albedo * albedo, beach * 0.75 * (1.0 - weather.b));
                }
            } else {
                // Differences of the same displaced surface in metric tangent directions.
                vec3 axis = abs(p.z) > 0.95 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0);
                vec3 east = normalize(cross(axis, p));
                vec3 north = cross(p, east);
                float stride = clamp(distance * textureInfo.w * 2.2, 0.135, 11.0);
                float x = terrainAt(normalize(p + east * (stride / R)), distance, true).x;
                float y = terrainAt(normalize(p + north * (stride / R)), distance, true).x;
                normal = normalize(p - (east * (x - surface.x) + north * (y - surface.x)) / stride);
                float cliff = clamp((1.0 - dot(normal, p)) * 2.8, 0.0, 0.68);
                albedo = mix(albedo, ${LandscapeColors.stone.glsl()}, cliff * (1.0 - smoothstep(0.58, 0.90, albedo.g)));
                vec3 material = noiseVolume(p * 210.0 + phase);
                if (distance < 2500.0) {
                    vec3 groundPatch = noiseVolume(p * 1780.0 + phase + material * 1.5);
                    material += groundPatch * (1.0 - smoothstep(520.0, 2500.0, distance)) * 0.88;
                }
                if (distance < 220.0) {
                    vec3 groundTexture = noiseVolume(p * 13300.0 + phase + material * 1.4);
                    material += groundTexture * (1.0 - smoothstep(60.0, 220.0, distance)) * 0.59;
                }
                float fine = 0.0;
                float footprint = distance * textureInfo.w / max(0.30, abs(dot(p, ray)));
                float highFrequency = 1.0 - smoothstep(0.25, 0.75, footprint * 95200.0 / R);
                if (highFrequency > 0.0)
                    fine = noiseVolume(p * 95200.0 + phase).x * highFrequency * 0.07;
                albedo *= 1.0 + vec3(0.125, 0.14, 0.15) * material.x + material.y * vec3(0.025, -0.019, -0.04) + fine;
                float river = smoothstep(0.51, 0.98, weather.g) * smoothstep(115.0, 670.0, distance) * (1.0 - smoothstep(1800.0, 5200.0, distance));
                albedo = mix(albedo, ${LandscapeColors.river.glsl()}, river * 0.28);
                vec3 stream = ${LandscapeColors.river.glsl()} * vec3(0.64, 0.69, 0.66);
                albedo = mix(albedo, stream, surface.w * 0.88);
                float beach = 1.0 - smoothstep(0.0, 0.026, surface.y);
                albedo = mix(albedo, ${LandscapeColors.sand.glsl()}, beach * 0.20);
                normal = normalize(mix(normal, p, surface.w * 0.75));
                color = albedo * albedo;
            }
            float shadow = 1.0;
            float solarElevation = dot(p, sun.xyz);
            if (look.w > 0.5 && solarElevation > 0.12 && surface.x < 6.3) {
                vec3 cloudPoint = normalize(p + sun.xyz * ((6.3 - surface.x) / (R * solarElevation)));
                shadow -= cloudAt(cloudPoint, distance) * smoothstep(0.12, 0.32, solarElevation) * 0.57;
            }
            if (distance < 160.0 && solarElevation > 0.015 && solarElevation < 0.72 && surface.y > 0.0) {
                vec3 position = p * (R + surface.x);
                float obstruction = 0.0;
                for (int i = 0; i < 3; ++i) {
                    float offset = 0.42 * pow(2.65, float(i));
                    vec3 samplePosition = position + sun.xyz * offset;
                    float radialOffset = (offset * (2.0 * (R + surface.x) * solarElevation + offset)) /
                        (length(samplePosition) + R + surface.x);
                    float h = terrainAt(normalize(samplePosition), max(distance, 48.0), false).x;
                    obstruction = max(obstruction, smoothstep(0.009, 0.09, h - surface.x - radialOffset));
                }
                shadow *= 1.0 - obstruction * 0.74 * (1.0 - smoothstep(75.0, 160.0, distance));
            }
            float sunlight = max(dot(normal, sun.xyz), 0.0) * shadow;
            color *= vec3(0.34, 0.37, 0.44) * (0.16 + 0.84 * daylight(p)) + vec3(1.08, 1.02, 0.88) * sunlight;
            if (edgeA.w > 0.5) {
                float edge = min(dot(edgeA.xyz, p), min(dot(edgeB.xyz, p), dot(edgeC.xyz, p)));
                float stroke = max(1e-6, fwidth(edge) * 0.85);
                color = mix(color, vec3(1.0, 0.74, 0.31), 1.0 - smoothstep(stroke * 0.28, stroke * 1.45, abs(edge)));
            }
            return color;
        }

        vec2 airDensity(vec3 ray, float b, float t) {
            float h = max(0.0, heightAlong(t, b, length(eye + ray * t)));
            return exp(-h / vec2(8.0, 1.8));
        }

        vec2 airColumn(vec3 ray, float b, float low, float run) {
            // Concentrate samples near the low end of the interval, where density is highest.
            return (airDensity(ray, b, low + run * 0.04) * 0.08 +
                airDensity(ray, b, low + run * 0.17) * 0.18 +
                airDensity(ray, b, low + run * 0.415) * 0.31 +
                airDensity(ray, b, low + run * 0.785) * 0.43) * abs(run);
        }

        void compositeCloud(inout vec4 color, inout float haze, vec3 ray, vec3 scatter, float t, float stop) {
            if (t <= 0.0 || t >= stop) return;
            vec3 p = normalize(eye + ray * t);
            float local = 1.0 - smoothstep(30.0, 160.0, altitude);
            float opacity = cloudAt(p, t) * 0.85 * smoothstep(0.0, 0.035, abs(dot(p, ray))) *
                (1.0 - local * smoothstep(60.0, 290.0, t));
            float shade = 0.09 + 0.91 * daylight(p);
            float foreground = 1.0 - exp(-t * 0.0059);
            vec3 texture = noiseVolume(p * 2800.0 + phase);
            vec3 litCloud = vec3(0.83, 0.87, 0.94) * shade * (0.86 + 0.14 * texture.x + 0.10 * texture.y);
            vec3 cloudLight = mix(litCloud, scatter, foreground * (0.52 + 0.48 * local));
            color = vec4(mix(color.rgb, cloudLight, opacity), color.a + (1.0 - color.a) * opacity);
            haze *= 1.0 - opacity * (1.0 - foreground);
        }

        void main() {
            vec2 xy = (v_Tex - 0.5) * vec2(right.w, up.w);
            vec3 ray = normalize(look.xyz + xy.x * right.xyz - xy.y * up.xyz);
            float b = dot(zenith.xyz, ray) * eyeRadius;
            vec3 atmosphere = shell(b, 80.0);
            if (atmosphere.z < 0.0 || atmosphere.y <= 0.0) discard;

            float distance = surfaceHit(ray, b);
            float stop = atmosphere.y;
            vec4 color = vec4(0.0);
            if (distance >= 0.0) {
                stop = distance;
                color = vec4(shadeSurface(ray, normalize(eye + ray * distance), distance), 1.0);
            }

            float start = max(0.0, atmosphere.x);
            float low = clamp(-b, start, max(start, stop));
            vec2 column = airColumn(ray, b, low, start - low);
            if (stop > low) column += airColumn(ray, b, low, stop - low);
            float lit = daylight(normalize(eye + ray * low));
            float towardsSun = dot(sun.xyz, ray);
            vec3 scatter = air * air * (0.08 + 0.92 * lit) * (0.68 + 0.32 * towardsSun * towardsSun);
            float haze = 1.0 - exp(-dot(column, vec2(0.014, 0.027)));
            float warm = pow(max(towardsSun, 0.0), 6.0) * (1.0 - exp(-column.y * 0.024)) * lit;
            scatter += vec3(0.26, 0.16, 0.07) * warm;

            if (look.w > 0.5) {
                vec3 cloud = shell(b, 6.3);
                if (cloud.z >= 0.0) {
                    compositeCloud(color, haze, ray, scatter, cloud.y, stop);
                    compositeCloud(color, haze, ray, scatter, cloud.x, stop);
                }
            }
            float airView = 1.0 - smoothstep(17.0, 115.0, altitude);
            if (distance < 0.0) {
                // Approximate the multiple-scattered daylight that fills the sky beneath the orbital limb.
                vec3 zenithFill = vec3(0.10, 0.26, 0.57) * (0.035 + 0.965 * lit);
                float skyFill = (1.0 - haze) * airView * 0.83;
                scatter = mix(scatter, zenithFill, skyFill);
                haze += skyFill;
            }
            color.rgb = mix(color.rgb, scatter, haze);
            color.a += (1.0 - color.a) * haze;
            gl_FragColor = vec4(sqrt(clamp(color.rgb / max(color.a, 0.001), 0.0, 1.0)) * color.a, color.a);
        }
    """.trimIndent()
}
