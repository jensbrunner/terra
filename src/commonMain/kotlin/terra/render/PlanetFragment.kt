package terra.render

import korlibs.image.color.RGBA

private fun RGBA.glsl() = "vec3($rf, $gf, $bf)"

internal fun planetFragment(regionalDetail: Boolean): String {
    val bands = terrainBands.joinToString("\n") { band ->
        """
        if (distance < ${band.fadesBy}) {
            detail += reliefProfile(terrainNoise((basis + warp * 24.0) * ${band.frequency} + offset)) * ${band.amplitude} *
                (1.0 - smoothstep(${band.fadesFrom}, ${band.fadesBy}, distance));
        }
        """.trimIndent()
    }
    val pageUniforms = (0 until REGION_ATLAS_CAPACITY).joinToString(", ") { "regionPage$it" }
    val pageLookup = (0 until REGION_ATLAS_CAPACITY).joinToString("\n            ") { slot ->
        "if (code == regionPage$slot.x) return sampleRegion(cell, regionPage$slot, $slot.0, materials);"
    }
    return """
        #ifdef GL_ES
        #extension GL_OES_standard_derivatives : enable
        precision highp float;
        #endif
        varying vec2 v_Tex;
        uniform sampler2D u_PlanetTerrain, u_PlanetAppearance, u_PlanetDetail;
        uniform vec4 right, up, look, zenith, sun, edgeA, edgeB, edgeC, textureInfo, detailInfo, terrainSize;
        uniform vec4 $pageUniforms;

        const float R = $PLANET_RADIUS_KM;
        const vec3 air = vec3(0.33, 0.53, 0.82);
        const vec3 skyLight = vec3(0.42, 0.62, 0.89);
        #define altitude (zenith.w)
        #define eyeRadius (R + altitude)
        #define eye (zenith.xyz * eyeRadius)
        #define phase (textureInfo.z)
        #define REGIONAL_DETAIL ${if (regionalDetail) 1 else 0}

        vec2 atlasCoordinates(vec3 p) {
            // Guard columns duplicate the opposite longitude.
            float longitude = atan(p.y, p.x) * 0.159154943 + 0.5;
            return vec2((1.5 + longitude * (textureInfo.x - 2.0)) / textureInfo.x,
                0.5 - atan(p.z, max(length(p.xy), 1e-9)) * 0.318309886);
        }

        vec4 appearance(vec2 uv, float band) {
            float rows = textureInfo.y;
            return texture2D(u_PlanetAppearance, vec2(uv.x, (band * rows + 0.5 + uv.y * (rows - 1.0)) / terrainSize.z));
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

        vec3 latticeSlice(vec2 cell, float slice, vec2 t) {
            vec2 uv = sliceCoordinates(cell, slice);
            vec2 dx = vec2(1.0 / detailInfo.x, 0.0);
            vec2 dy = vec2(0.0, 1.0 / detailInfo.y);
            vec3 a = texture2D(u_PlanetDetail, uv).rgb;
            vec3 b = texture2D(u_PlanetDetail, uv + dx).rgb;
            vec3 c = texture2D(u_PlanetDetail, uv + dy).rgb;
            vec3 d = texture2D(u_PlanetDetail, uv + dx + dy).rgb;
            return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
        }

        vec3 terrainNoise(vec3 p) {
            // The driver may round filtered RGBA8 samples back to 8 bits.
            // Blend height samples in the shader to avoid quantized gradients.
            vec3 cell = mod(floor(p), ${PlanetNoise.SIZE}.0);
            vec3 t = smoothstep(vec3(0.0), vec3(1.0), fract(p));
            vec3 a = latticeSlice(cell.xy, cell.z, t.xy);
            vec3 b = latticeSlice(cell.xy, mod(cell.z + 1.0, ${PlanetNoise.SIZE}.0), t.xy);
            return mix(a, b, t.z) * 2.0 - 1.0;
        }

        float reliefProfile(vec3 noise) {
            float highest = max(noise.x, max(noise.y, noise.z));
            float runnerUp = max(min(noise.x, noise.y), min(max(noise.x, noise.y), noise.z));
            float crest = 1.0 - abs(noise.y * 0.86 + noise.z * 0.14);
            float ridge = crest * crest * crest * (0.30 + 0.70 * smoothstep(-0.28, 0.7, noise.x));
            float valley = 1.0 - smoothstep(0.0, 0.46, highest - runnerUp);
            return 0.76 * noise.x + 0.36 * noise.z + 0.86 * (ridge - 0.20) - valley * valley * 0.18;
        }

        vec2 coarseTerrain(vec2 uv) {
            vec2 size = terrainSize.xy;
            vec2 pixel = vec2(uv.x * textureInfo.x - 0.5, uv.y * (textureInfo.y - 1.0));
            vec4 packedHeight = texture2D(u_PlanetTerrain, (pixel + 0.5) / size);
            float approxHeight = decodeHeight(packedHeight);
            // Interpolate decoded heights on land and at the coast. Filtering
            // the two bytes in the driver can quantize slopes and shift shorelines.
            if (approxHeight < -0.68) return vec2(approxHeight, packedHeight.b);
            vec2 low = clamp(floor(pixel), vec2(0.0), textureInfo.xy - 2.0);
            vec2 blend = clamp(pixel - low, 0.0, 1.0);
            vec2 xy = (low + 0.5) / size;
            vec2 dx = vec2(1.0 / size.x, 0.0);
            vec2 dy = vec2(0.0, 1.0 / size.y);
            float a = decodeHeight(texture2D(u_PlanetTerrain, xy));
            float b = decodeHeight(texture2D(u_PlanetTerrain, xy + dx));
            float c = decodeHeight(texture2D(u_PlanetTerrain, xy + dy));
            float d = decodeHeight(texture2D(u_PlanetTerrain, xy + dx + dy));
            return vec2(mix(mix(a, b, blend.x), mix(c, d, blend.x), blend.y), packedHeight.b);
        }

        float shoreDisplacement(float elevation, float ruggedness, vec3 metric, vec3 seed) {
            float fade = (1.0 - smoothstep(0.06, 0.48, abs(elevation)));
            if (fade == 0.0) return 0.0;
            float irregularity = noiseVolume(metric * 0.105 + seed).x * 0.068 +
                noiseVolume(metric * 0.71 + seed).y * 0.023;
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

        // Carve banks toward the downstream profile.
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
                float width = head.b * $CHANNEL_WIDTH_KM;
                float bend = (0.25 + 0.75 * (1.0 - smoothstep(0.07, 1.4, source - outlet))) *
                    cos(dot(start, vec3(19.0, 23.0, 31.0))) * 3.1;
                float envelope = sin(3.141592654 * t);
                float lateralOffset = bend * envelope * sin(7.5 * t);
                if (width > 0.12) {
                    float lengthKm = R * length(tangent);
                    float meander = width * 0.85 * smoothstep(0.12, 0.32, width) *
                        (1.0 - smoothstep(0.0008, 0.003, (source - outlet) / lengthKm));
                    lateralOffset += meander * envelope * envelope * sin(6.283185307 * lengthKm * t /
                        max(5.0, 25.0 * width) + dot(start, vec3(51.0, -17.0, 36.0)));
                }
                vec3 curve = normalize(start + tangent * t +
                    normalize(cross(start, end)) * (lateralOffset / R));
                float lateral = length(p - curve) * R;
                float influence = (1.0 - smoothstep(width * 0.58, $CHANNEL_VALLEY_KM, lateral)) * fade;
                float level = mix(source, outlet, t);
                if (influence > strongest) {
                    strongest = influence;
                    float depth = $CHANNEL_BED_DEPTH_KM * (1.0 - smoothstep(width * 0.36, width * 0.84, lateral));
                    bottom = mix(bed, min(bed, max(level - depth, 0.0)), influence);
                }
                float footprint = distance * textureInfo.w;
                visible = max(visible, (1.0 - smoothstep(width * 0.34, width * 0.65 + footprint * 0.58, lateral)) *
                    min(1.0, width / max(0.001, 0.72 * footprint)) * fade);
            }
            return vec2(bottom, visible);
        }

        // Signed height residual, publication weight, and water/material attributes.
        struct LocalTerrain {
            float height;
            float weight;
            float sediment;
            float wet;
            float waterFeather;
            float channelDepth;
            vec3 lake;
            float lakeWeight;
        };

        vec2 localMaterials(float blue) {
            float code = floor(blue * 255.0 + 0.5);
            float wet = mod(code, 16.0) / 15.0;
            return vec2(floor(code / 16.0) / 15.0, wet * wet);
        }

        vec4 readRegion(vec2 uvInPage, float slot, float plane, bool materials, out vec3 lake) {
            float side = mix($REGIONAL_SIZE.0, $AERIAL_SIZE.0, plane);
            vec2 pixel = clamp(uvInPage, 0.0, 1.0) * (side - 1.0);
            vec2 cell = min(floor(pixel), vec2(side - 2.0));
            vec2 t = pixel - cell;
            vec2 size = terrainSize.xy;
            vec2 origin = vec2(mod(slot, $REGION_ATLAS_COLUMNS.0), floor(slot / $REGION_ATLAS_COLUMNS.0)) * side;
            origin.y += plane * ${(REGION_ATLAS_CAPACITY / REGION_ATLAS_COLUMNS) * REGIONAL_SIZE}.0;
            vec2 uv = (cell + origin + vec2(0.5, textureInfo.y + 0.5)) / size;
            vec2 dx = vec2(1.0 / size.x, 0.0);
            vec2 dy = vec2(0.0, 1.0 / size.y);
            vec4 a = texture2D(u_PlanetTerrain, uv);
            vec4 b = texture2D(u_PlanetTerrain, uv + dx);
            vec4 c = texture2D(u_PlanetTerrain, uv + dy);
            vec4 d = texture2D(u_PlanetTerrain, uv + dx + dy);
            float h = mix(mix(decodeHeight(a), decodeHeight(b), t.x), mix(decodeHeight(c), decodeHeight(d), t.x), t.y);
            lake = vec3(-1.0, 0.0, 0.0);
            if (!materials && min(min(a.a, b.a), min(c.a, d.a)) > 0.999) return vec4(h, 0.0, 0.0, 0.0);
            vec4 code = floor((1.0 - vec4(a.a, b.a, c.a, d.a)) * 255.0 + 0.5);
            vec4 weights = vec4((1.0 - t.x) * (1.0 - t.y), t.x * (1.0 - t.y), (1.0 - t.x) * t.y, t.x * t.y);
            vec4 lakeNodes = step(vec4($FIRST_LAKE_CODE.0), code);
            float depth = dot(code * (1.0 - lakeNodes), weights) * $CHANNEL_DEPTH_STEP_KM;
            vec4 votes = lakeNodes * weights;
            float vote = max(max(votes.x, votes.y), max(votes.z, votes.w));
            if (vote > 0.0) {
                float key = vote == votes.x ? code.x : vote == votes.y ? code.y : vote == votes.z ? code.z : code.w;
                vec4 membership = (1.0 - step(vec4(0.5), abs(code - key))) * weights;
                vec4 gateRoot = vec4(a.b, b.b, c.b, d.b);
                vec2 table = vec2(slot * $LAKES_PER_PAGE.0 + key - $FIRST_LAKE_CODE.0, size.y - 2.0 + plane);
                vec3 id = floor(texture2D(u_PlanetTerrain, (table + 0.5) / size).rgb * 255.0 + 0.5);
                lake = vec3(dot(id, vec3(65536.0, 256.0, 1.0)),
                    dot(membership, gateRoot * gateRoot) * $LAKE_GATE_RANGE_KM,
                    dot(membership, vec4(1.0)));
            }
            if (!materials && depth < 0.00001) return vec4(h, 0.0, 0.0, depth);
            vec4 dry = weights * (1.0 - lakeNodes);
            vec2 cover = localMaterials(a.b) * dry.x + localMaterials(b.b) * dry.y +
                localMaterials(c.b) * dry.z + localMaterials(d.b) * dry.w;
            return vec4(h, cover, depth);
        }

        vec3 blendLake(vec3 from, vec3 to, float blend) {
            if (from.x == to.x) return vec3(from.x, mix(from.yz, to.yz, blend));
            vec2 a = from.yz * (1.0 - blend);
            vec2 b = to.yz * blend;
            return a.y >= b.y ? vec3(from.x, a) : vec3(to.x, b);
        }

        LocalTerrain sampleRegion(vec2 pixel, vec4 page, float slot, bool materials) {
            if (page.y <= 0.0) return LocalTerrain(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, vec3(-1.0, 0.0, 0.0), 0.0);
            vec4 terrain;
            vec3 lake;
            if (page.z >= 1.0) terrain = readRegion(pixel, slot, 1.0, materials, lake);
            else {
                terrain = readRegion(pixel, slot, 0.0, materials, lake);
                if (page.z > 0.0) {
                    vec3 fineLake;
                    terrain = mix(terrain, readRegion(pixel, slot, 1.0, materials, fineLake), page.z);
                    lake = blendLake(lake, fineLake, page.z);
                }
            }
            vec2 margin = min(pixel, 1.0 - pixel);
            float feather = smoothstep(0.0, $LOCAL_WATER_FEATHER, min(margin.x, margin.y));
            return LocalTerrain(terrain.x, page.y, terrain.y, terrain.z, feather, terrain.w, lake, feather * page.y * page.w);
        }

        LocalTerrain regionalTerrain(vec3 p, bool materials) {
        #if REGIONAL_DETAIL
            vec3 axis = abs(p);
            vec2 chart;
            float face;
            if (axis.x >= max(axis.y, axis.z)) {
                chart = p.yz / axis.x;
                face = p.x >= 0.0 ? 0.0 : 1.0;
            } else if (axis.y >= axis.z) {
                chart = p.xz / axis.y;
                face = p.y >= 0.0 ? 2.0 : 3.0;
            } else {
                chart = p.xy / axis.z;
                face = p.z >= 0.0 ? 4.0 : 5.0;
            }
            vec2 coordinate = (chart + 1.0) * ${LANDSCAPE_FACE_TILES * 0.5};
            vec2 owner = clamp(floor(coordinate), 0.0, ${LANDSCAPE_FACE_TILES - 1}.0);
            float code = (face * $LANDSCAPE_FACE_TILES.0 + owner.y) * $LANDSCAPE_FACE_TILES.0 + owner.x;
            vec2 cell = coordinate - owner;
            $pageLookup
        #endif
            return LocalTerrain(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, vec3(-1.0, 0.0, 0.0), 0.0);
        }

        // Visible surface height, signed bed elevation, lake depth in km, river coverage.
        vec4 terrainAt(vec3 p, float distance) {
            vec2 uv = atlasCoordinates(p);
            vec2 base = coarseTerrain(uv);
            float elevation = base.x;
            vec3 metric = p * R;
            vec3 offset = phase * vec3(1.0, 0.63, -0.47);
            elevation += shoreDisplacement(elevation, base.y, metric, offset);
            LocalTerrain region = regionalTerrain(p, false);
            float residual = region.height * region.weight;
            if (elevation <= 0.0) {
                float shore = elevation + residual;
                return vec4(max(0.0, shore), shore, 0.0, 0.0);
            }
            float detail = 0.0;
            float amount = smoothstep(0.06, 0.59, elevation) *
                (0.038 + 1.38 * smoothstep(0.03, 0.37, base.y) + 0.64 * smoothstep(0.32, 1.29, elevation));
            if (distance < ${terrainBands.first().fadesBy} && amount > 0.001) {
                vec3 basis = vec3(metric.x + 0.41 * metric.y, metric.y * 0.81 - 0.27 * metric.z, metric.z * 1.22);
                vec3 warp = terrainNoise(metric * 0.014 + offset);
                $bands
            }
            detail *= amount;
            float limit = detail >= 0.0 ? 0.54 + 1.85 * smoothstep(0.37, 2.25, elevation) + 0.32 * base.y : elevation * 0.82;
            float span = limit * 0.68;
            float excess = max(0.0, abs(detail) - limit * 0.32);
            float displacement = abs(detail) - excess * excess / (span + excess);
            float fallback = min(elevation + displacement * sign(detail), $TERRAIN_CEILING_KM - 0.5);
            vec2 channel = channelSurface(p, uv, fallback, distance);
            float landFloor = elevation * 0.04;
            float bed = max(landFloor, max(landFloor, channel.x) + residual);
            vec4 lake = appearance(uv, 1.0);
            float lakeDepth = max(decodeHeight(lake) / max(lake.b, 0.001) - bed, 0.0) * smoothstep(0.23, 0.52, lake.b);
            if (region.lakeWeight > 0.0) {
                float localDepth = 0.0;
                if (region.lake.x >= 0.0 && region.lake.z > 0.0) {
                    float width = textureInfo.x;
                    vec2 table = vec2(mod(region.lake.x, width), $APPEARANCE_BANDS.0 * textureInfo.y + floor(region.lake.x / width));
                    float level = decodeHeight(texture2D(u_PlanetAppearance, (table + 0.5) / vec2(width, terrainSize.z)));
                    float water = level - bed;
                    localDepth = max(0.0, water) * smoothstep(0.0, 0.0005, water - region.lake.y / region.lake.z) *
                        smoothstep(0.0, 0.75, region.lake.z);
                }
                lakeDepth = mix(lakeDepth, localDepth, region.lakeWeight);
            }
            float streamDepth = region.channelDepth * region.weight * smoothstep(0.48, 0.82, region.wet);
            return vec4(bed + max(lakeDepth, streamDepth), bed, lakeDepth, channel.y);
        }

        float heightAlong(float t, float b, float radial) {
            return (altitude * (R + eyeRadius) + t * (2.0 * b + t)) / (radial + R);
        }

        float gapAt(vec3 ray, float b, float t) {
            vec3 position = eye + ray * t;
            float radial = length(position);
            return heightAlong(t, b, radial) - terrainAt(position / radial, t).x;
        }

        #if REGIONAL_DETAIL
        float safeOceanStep(vec3 p, float radial) {
            vec2 uv = atlasCoordinates(p);
            vec2 cells = textureInfo.xy - vec2(2.0, 1.0);
            vec2 pixel = vec2(uv.x * textureInfo.x - 0.5, uv.y * cells.y);
            vec2 corner = clamp(floor(pixel), vec2(0.0), textureInfo.xy - 2.0);
            vec2 xy = (corner + 0.5) / terrainSize.xy;
            vec2 dx = vec2(1.0 / terrainSize.x, 0.0);
            vec2 dy = vec2(0.0, 1.0 / terrainSize.y);
            float a = decodeHeight(texture2D(u_PlanetTerrain, xy));
            float b = decodeHeight(texture2D(u_PlanetTerrain, xy + dx));
            float c = decodeHeight(texture2D(u_PlanetTerrain, xy + dy));
            float d = decodeHeight(texture2D(u_PlanetTerrain, xy + dx + dy));
            if (max(max(a, b), max(c, d)) + $OCEAN_BOUND_MARGIN_KM + terrainSize.w >= 0.0) return 0.0;
            vec2 local = pixel - corner;
            vec2 margin = min(local, 1.0 - local) * vec2(6.283185307, 3.141592654) / cells;
            return max(0.0, 0.98 * radial * min(length(p.xy) * sin(margin.x), sin(margin.y)) - 0.005);
        }
        #endif

        // Entry, exit and discriminant. The near root avoids subtracting similar distances.
        vec3 shell(float b, float level) {
            float c = (altitude - level) * (eyeRadius + R + level);
            float discriminant = b * b - c;
            float exit = -b + sqrt(max(discriminant, 0.0));
            return vec3(c / max(abs(exit), 0.001), exit, discriminant);
        }

        // Distance and TerrainTraceKind ordinal. An exhausted trace may only use a confirmed ocean fallback.
        vec2 surfaceHit(vec3 ray, float b) {
            vec3 bounds = shell(b, $TERRAIN_CEILING_KM);
            if (bounds.z < 0.0 || b >= 0.0) return vec2(-1.0, 0.0);
            vec3 sea = shell(b, 0.0);
            float limit = sea.z >= 0.0 ? sea.x : -b;
            float t = max(0.0, bounds.x);
            float previous = t;
            float previousGap = 0.0;
        #if REGIONAL_DETAIL
            bool carefulTrace = detailInfo.w > 0.5 && altitude < $TRACE_NEAR_LIMIT_KM;
            float ridgeEnd = -1.0;
            float ridgeStride = 0.0;
            float slope = carefulTrace ?
                mix($TRACE_NEAR_SLOPE, 0.50, smoothstep(45.0, $TRACE_NEAR_LIMIT_KM, altitude)) : 0.50;
            for (int i = 0; i < $TRACE_NEAR_STEPS; ++i) {
                if (!carefulTrace && i >= $TRACE_STEPS) break;
        #else
            const float slope = 0.50;
            for (int i = 0; i < $TRACE_STEPS; ++i) {
        #endif
                vec3 position = eye + ray * t;
                float radial = length(position);
                float ground = terrainAt(position / radial, t).x;
                float gap = heightAlong(t, b, radial) - ground;
                float descent = max(0.0, -(b + t) / R);
                float hitTolerance = $TRACE_EPSILON_KM;
        #if REGIONAL_DETAIL
                bool checkingRidge = t < ridgeEnd;
                if (t > ridgeEnd && carefulTrace && descent < $TRACE_NEAR_MAX_DESCENT && ground > 0.0 && gap >= 0.0 &&
                    gap <= 0.012 && previousGap > 0.025 && t - previous > 0.035) {
                    ridgeEnd = t;
                    t = max(previous, t - $TRACE_RIDGE_WINDOW_KM);
                    ridgeStride = (ridgeEnd - t) / $TRACE_RIDGE_PROBES.0;
                    continue;
                }
                if (checkingRidge) hitTolerance = 0.0;
        #endif
                if (gap <= hitTolerance) {
                    float kind = ground <= 0.0 ? 2.0 : 1.0;
                    if (i == 0 || t - previous < 0.008) return vec2(t, kind);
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
                    return vec2(hit, kind);
                }
                if (t >= limit) return vec2(-1.0, 0.0);
                previous = t;
                previousGap = gap;
        #if REGIONAL_DETAIL
                if (checkingRidge) {
                    t = min(ridgeEnd, t + ridgeStride);
                    continue;
                }
        #endif
                float slopeAllowance = mix(slope, 0.28, smoothstep(135.0, 1000.0, t));
                float step = max(0.013, gap / (slopeAllowance + descent));
        #if REGIONAL_DETAIL
                if (carefulTrace && descent < $TRACE_NEAR_MAX_DESCENT) {
                    step = min(step, $TRACE_NEAR_MIN_CAP_KM + $TRACE_NEAR_GAP_CAP_FACTOR * gap);
                    if (ground <= 0.0 && t > 12.0) step = max(step, safeOceanStep(position / radial, radial));
                }
        #endif
                t = min(limit, t + step);
            }
            if (sea.z >= 0.0 && terrainAt(normalize(eye + ray * sea.x), sea.x).x <= 0.0) return vec2(sea.x, 3.0);
            return vec2(-1.0, 3.0);
        }

        float cloudAt(vec3 p, float distance) {
            float cover = appearance(atlasCoordinates(p), 2.0).r;
            if (cover < 0.15) return 0.0;
            vec3 q = p * 196.0 + phase;
            vec3 cells = noiseVolume(q);
            float field = cells.x * 0.35 + noiseVolume(q * 3.37 + cells.yzx * 1.7).y * 0.13;
            field += noiseVolume(q * 11.8 + cells.zxy * 0.55).z * 0.047 *
                (1.0 - smoothstep(420.0, 1450.0, distance));
            float threshold = 0.61 - 0.27 * smoothstep(0.49, 0.98, cover);
            return smoothstep(threshold, threshold + 0.17, cover * 0.60 + field) * smoothstep(0.15, 0.48, cover);
        }

        float daylight(vec3 point) {
            return smoothstep(-0.12, 0.33, dot(point, sun.xyz));
        }

        vec3 shadeSurface(vec3 ray, vec3 p, float distance) {
            vec4 surface = terrainAt(p, distance);
            vec2 uv = atlasCoordinates(p);
            vec4 weather = appearance(uv, 2.0);
            vec3 albedo = appearance(uv, 0.0).rgb;
            vec3 normal = p;
            vec3 color;
            if (surface.y <= 0.0 || surface.z > 0.006) {
                float shallows = exp(min(surface.y, 0.0) / 0.096);
                vec3 scatter = mix(${LandscapeColors.deep.glsl()}, ${LandscapeColors.shelf.glsl()}, shallows * 0.80);
                if (surface.z > 0.006) {
                    scatter = mix(albedo, ${LandscapeColors.lake.glsl()}, smoothstep(0.002, 0.040, surface.z));
                }
                if (distance < 58.0) {
                    vec3 wave = noiseVolume(p * 38400.0 + phase);
                    normal = normalize(p + wave * (0.055 * (1.0 - smoothstep(13.0, 58.0, distance))));
                }
                float facing = clamp(dot(normal, -ray), 0.0, 1.0);
                float fresnel = 0.02 + 0.52 * pow(1.0 - facing, 5.0);
                float glint = pow(max(dot(normal, normalize(sun.xyz - ray)), 0.0), 132.0) * 0.31;
                color = mix(scatter * scatter, skyLight * skyLight * 0.21, fresnel) + glint * (1.0 - weather.b);
                vec3 ice = ${LandscapeColors.ice.glsl()};
                color = mix(color, ice * ice, weather.b * smoothstep(0.0, 0.43, weather.b));
                if (surface.y <= 0.0) {
                    float beach = 1.0 - smoothstep(0.001, 0.020, -surface.y);
                    vec3 coastLight = vec3(0.29, 0.56, 0.54);
                    color = mix(color, coastLight * coastLight, beach * 0.64 * (1.0 - weather.b));
                }
            } else {
                // Differences of the same displaced surface in metric tangent directions.
                vec3 axis = abs(p.z) > 0.95 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0);
                vec3 east = normalize(cross(axis, p));
                vec3 north = cross(p, east);
                LocalTerrain region = regionalTerrain(p, true);
                float stride = clamp(distance * (2.2 / 850.0), 0.135, 11.0);
                float x = terrainAt(normalize(p + east * (stride / R)), distance).x;
                float y = terrainAt(normalize(p + north * (stride / R)), distance).x;
                vec3 gradient = (east * (x - surface.x) + north * (y - surface.x)) / stride;
                normal = normalize(p - gradient * 1.23);
                vec3 cover = appearance(uv, 3.0).rgb;
                float slope = 1.0 - max(dot(normal, p), 0.0);
                float rock = smoothstep(0.006, 0.17, slope) * (1.0 - cover.b);
                float moistForest = smoothstep(0.13, 0.65, cover.r);
                vec3 stone = mix(${LandscapeColors.stone.glsl()} * vec3(0.71, 0.76, 0.73),
                    ${LandscapeColors.stone.glsl()} * vec3(0.77, 0.72, 0.62), 1.0 - cover.g);
                albedo = mix(albedo, stone, rock * (0.70 - moistForest * 0.41));
                float footprint = distance * textureInfo.w / max(0.25, abs(dot(p, ray)));
                float textureWeight = 1.0 - smoothstep(0.21, 0.67, footprint / 8.0);
                if (textureWeight > 0.0 && cover.b < 0.93) {
                    vec3 patch = noiseVolume(p * (R / 8.0) + phase);
                    float variation = (0.018 + moistForest * 0.060 + rock * 0.017) * textureWeight * (1.0 - cover.b);
                    albedo *= 1.0 + patch.x * variation;
                }
                float fine = 1.0 - smoothstep(0.20, 0.70, footprint / 0.60);
                if (fine > 0.0) {
                    vec3 surfacePatch = noiseVolume(p * (R / 0.60) + phase);
                    albedo *= 1.0 + surfacePatch.y * fine * (0.016 + moistForest * 0.048 + rock * 0.04) * (1.0 - cover.b);
                }
                float floodplain = smoothstep(0.18, 0.90, weather.g) * (1.0 - smoothstep(0.003, 0.03, slope));
                float alluvium = region.sediment * region.weight * (1.0 - smoothstep(0.005, 0.035, slope));
                vec3 sediment = mix(vec3(0.86, 0.77, 0.62), vec3(0.61, 0.71, 0.51), cover.g);
                albedo = mix(albedo, sediment, alluvium * 0.30);
                albedo *= 1.0 - max(floodplain, alluvium) * cover.g * (0.08 + moistForest * 0.19);
                vec3 stream = ${LandscapeColors.river.glsl()} * vec3(0.64, 0.69, 0.66);
                vec3 winter = appearance(uv, 4.0).rgb;
                float baseHeight = coarseTerrain(uv).x;
                float upperGround = surface.y - baseHeight;
                // The weather supplies snow and cold; reconstructed surface height,
                // aspect and slope determine how much can remain on a given face.
                vec3 pole = vec3(0.0, 0.0, p.z < 0.0 ? -1.0 : 1.0);
                float exposure = dot(normal, pole - p * dot(pole, p));
                float temperatureC = winter.r * 110.0 - 65.0 - 6.2 * upperGround - exposure * abs(p.z) * 3.6;
                float retainsSnow = 1.0 - smoothstep(0.10, 0.40, slope);
                vec3 snowPattern = noiseVolume(p * (R / 2.25) + phase);
                float footprintFilter = 1.0 - smoothstep(0.27, 0.80, footprint / 2.25);
                temperatureC += snowPattern.z * footprintFilter * 2.7;
                float alpine = (1.0 - smoothstep(-6.0, 1.5, temperatureC)) * smoothstep(0.15, 0.78, upperGround) *
                    winter.g;
                float seasonal = cover.b * (1.0 - smoothstep(0.2, 6.0, temperatureC));
                float patches = smoothstep(0.10, 0.76, max(alpine, seasonal));
                float groundedIce = winter.b;
                float mountainSnow = patches * retainsSnow * (1.0 - cover.r * 0.45);
                float glacierSnow = max(seasonal, alpine) * retainsSnow;
                float snow = mix(mountainSnow, glacierSnow, groundedIce);
                float upland = smoothstep(0.07, 1.05, surface.y) * cover.g * (1.0 - snow);
                albedo = mix(albedo, albedo * vec3(0.83, 1.07, 0.90), upland * 0.49);
                vec3 glacierIce = mix(vec3(0.76, 0.85, 0.90), vec3(0.52, 0.68, 0.79), smoothstep(0.015, 0.29, slope));
                albedo = mix(albedo, glacierIce, groundedIce);
                vec3 snowColor = vec3(0.91, 0.92, 0.90);
                albedo = mix(albedo, snowColor, clamp(snow, 0.0, 1.0));
                float localWater = region.weight * region.waterFeather * (1.0 - smoothstep(40.0, 105.0, distance));
                float river = mix(surface.w, region.wet, localWater) * (1.0 - smoothstep(95.0, 235.0, distance)) * (1.0 - groundedIce);
                albedo = mix(albedo, stream, river * 0.82);
                normal = normalize(mix(normal, p, river * 0.75));
                color = albedo * albedo;
            }
            float shadow = 1.0;
            float solarElevation = dot(p, sun.xyz);
            if (look.w > 0.5 && solarElevation > 0.12 && surface.x < 6.3) {
                vec3 cloudPoint = normalize(p + sun.xyz * ((6.3 - surface.x) / (R * solarElevation)));
                shadow -= cloudAt(cloudPoint, distance) * smoothstep(0.12, 0.32, solarElevation) * 0.57;
            }
            if (distance < 1950.0 && solarElevation > 0.015 && solarElevation < 0.66 && surface.y > 0.0) {
                vec3 position = p * (R + surface.x);
                float obstruction = 0.0;
                float startShadow = clamp(distance * textureInfo.w * 0.75, 0.35, 2.8);
                for (int i = 0; i < 4; ++i) {
                    float offset = startShadow * pow(2.40, float(i));
                    vec3 samplePosition = position + sun.xyz * offset;
                    float radialOffset = (offset * (2.0 * (R + surface.x) * solarElevation + offset)) /
                        (length(samplePosition) + R + surface.x);
                    // Distant shadows integrate across more ground than the foreground normal.
                    float sampleDistance = distance * (1.0 + 0.28 * smoothstep(320.0, 720.0, distance));
                    float h = terrainAt(normalize(samplePosition), sampleDistance).x;
                    obstruction = max(obstruction, smoothstep(0.02, 0.18, h - surface.x - radialOffset));
                }
                shadow *= 1.0 - obstruction * 0.89 * (1.0 - smoothstep(1200.0, 1950.0, distance));
            }
            float sunlight = max(dot(normal, sun.xyz), 0.0) * shadow;
            float isLand = step(0.0, surface.y);
            vec3 ambient = mix(vec3(0.53, 0.58, 0.65), vec3(0.085, 0.14, 0.23), isLand);
            vec3 direct = mix(vec3(0.73, 0.81, 1.0), vec3(1.98, 1.84, 1.60), isLand);
            color *= ambient * (0.13 + 0.87 * daylight(p)) + direct * sunlight;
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
            float opacity = cloudAt(p, t) * 0.94 * smoothstep(0.0, 0.035, abs(dot(p, ray))) *
                (1.0 - local * smoothstep(60.0, 290.0, t));
            if (opacity < 0.008) return;
            float shade = 0.06 + 0.94 * daylight(p);
            float depth = cloudAt(normalize(p + sun.xyz * (2.3 / R)), t);
            vec3 texture = noiseVolume(p * 2800.0 + phase);
            float light = clamp(1.10 - depth * 0.15 + texture.x * 0.10 + texture.y * 0.07, 0.68, 1.2);
            vec3 litCloud = vec3(0.93, 0.95, 0.98) * shade * light;
            float slantHaze = (1.0 - abs(dot(p, ray))) * smoothstep(220.0, 1950.0, t);
            vec3 cloudLight = mix(litCloud, scatter, 0.74 * slantHaze);
            color = vec4(mix(color.rgb, cloudLight, opacity), color.a + (1.0 - color.a) * opacity);
            haze *= 1.0 - opacity * (0.54 - slantHaze * 0.30);
        }

        void main() {
            vec2 xy = (v_Tex - 0.5) * vec2(right.w, up.w);
            vec3 ray = normalize(look.xyz + xy.x * right.xyz - xy.y * up.xyz);
            float b = dot(zenith.xyz, ray) * eyeRadius;
            vec3 atmosphere = shell(b, 80.0);
            if (atmosphere.z < 0.0 || atmosphere.y <= 0.0) discard;

            vec2 trace = surfaceHit(ray, b);
            float distance = trace.x;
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
            float haze = 1.0 - exp(-dot(column, vec2(0.0085, 0.014)));
            float lowAir = 1.0 - smoothstep(18.0, 118.0, altitude);
            if (distance >= 0.0)
                haze += (1.0 - haze) * smoothstep(48.0, 360.0, distance) * lowAir * 0.74;
            float horizonLight = smoothstep(9.0, 155.0, column.x) * lowAir * lit;
            scatter = mix(scatter, vec3(0.44, 0.63, 0.80), horizonLight * 0.75);
            float warm = pow(max(towardsSun, 0.0), 6.0) * (1.0 - exp(-column.y * 0.024)) * lit;
            scatter += vec3(0.26, 0.16, 0.07) * warm;

            if (look.w > 0.5) {
                vec3 cloud = shell(b, 6.3);
                if (cloud.z >= 0.0) {
                    compositeCloud(color, haze, ray, scatter, cloud.y, stop);
                    compositeCloud(color, haze, ray, scatter, cloud.x, stop);
                }
            }
            if (distance < 0.0) {
                // Approximate the multiple-scattered daylight that fills the sky beneath the orbital limb.
                float aboveHorizon = smoothstep(-0.03, 0.39, dot(ray, zenith.xyz));
                vec3 zenithFill = mix(vec3(0.062, 0.19, 0.43), vec3(0.018, 0.067, 0.24), aboveHorizon) *
                    (0.035 + 0.965 * lit);
                float skyFill = (1.0 - haze) * lowAir * 0.83;
                scatter = mix(scatter, zenithFill, skyFill);
                haze += skyFill;
            }
            color.rgb = mix(color.rgb, scatter, haze);
            color.a += (1.0 - color.a) * haze;
            gl_FragColor = vec4(sqrt(clamp(color.rgb / max(color.a, 0.001), 0.0, 1.0)) * color.a, color.a);
        }
    """.trimIndent()
}
