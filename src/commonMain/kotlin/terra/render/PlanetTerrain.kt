package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.world.PlanetScale
import terra.world.Vector3
import kotlin.math.*

internal const val PLANET_RADIUS_KM = PlanetScale.RADIUS_METRES / 1000
internal const val TERRAIN_CEILING_KM = 22.0
internal const val FLIGHT_CLEARANCE_KM = 10.0
internal const val TRACE_STEPS = 72
internal const val TRACE_NEAR_STEPS = 384
internal const val TRACE_NEAR_SLOPE = 0.75
internal const val TRACE_NEAR_LIMIT_KM = 75.0
internal const val TRACE_NEAR_MAX_DESCENT = 0.20
internal const val TRACE_NEAR_MIN_CAP_KM = 0.06
internal const val TRACE_NEAR_GAP_CAP_FACTOR = 1.1
internal const val TRACE_RIDGE_PROBES = 12
internal const val TRACE_RIDGE_WINDOW_KM = 0.12
internal const val TRACE_EPSILON_KM = 0.0015
// Shore displacement is at most 91 m. The approximate deep-water GPU lookup can
// round filtered RGBA8 height bytes by up to 64.25 m before the shoreline check.
internal const val OCEAN_BOUND_MARGIN_KM = 0.160
internal const val APPEARANCE_BANDS = 5

internal fun phaseForSeed(seed: Long): Double {
    val mixed = (seed xor (seed ushr 33)) * -49064778989728563L
    return ((mixed xor (mixed ushr 33)) and 65535) / 65536.0 * 19.0
}

internal fun smoothRange(low: Double, high: Double, value: Double): Double {
    val t = ((value - low) / (high - low)).coerceIn(0.0, 1.0)
    return t * t * (3 - 2 * t)
}

/** The bands have planet-space directions, wavelengths in km and distance-based filtering.
 * Keep the shader and this picking sampler on the same terrain definition.
 */
internal data class ReliefBand(
    val frequency: Double, val amplitude: Double, val fadesFrom: Double, val fadesBy: Double
) {
    fun sample(x: Double, y: Double, z: Double, phase: Vector3, range: Double): Double {
        val relief = PlanetNoise.sampleChannels(x * frequency + phase.x, y * frequency + phase.y,
            z * frequency + phase.z, ::reliefProfile)
        return relief * amplitude * (1 - smoothRange(fadesFrom, fadesBy, range))
    }
}

private fun reliefProfile(x: Double, y: Double, z: Double): Double {
    val highest = maxOf(x, y, z)
    val runnerUp = maxOf(minOf(x, y), minOf(maxOf(x, y), z))
    // Smooth uplift carries the mass of the range, localized crests define
    // its summits, and junctions in the fields add branching valley cuts.
    val crest = 1 - abs(y * 0.86 + z * 0.14)
    val ridge = crest * crest * crest * (0.30 + 0.70 * smoothRange(-0.28, 0.7, x))
    val valley = 1 - smoothRange(0.0, 0.46, highest - runnerUp)
    return 0.76 * x + 0.36 * z + 0.86 * (ridge - 0.20) - valley * valley * 0.18
}

internal val terrainBands = listOf(
    ReliefBand(0.019, 2.55, 820.0, 5700.0),
    ReliefBand(0.061, 1.92, 620.0, 2600.0),
    ReliefBand(0.21, 1.02, 255.0, 1560.0),
    ReliefBand(0.76, 0.25, 62.0, 1020.0),
    ReliefBand(2.6, 0.062, 14.0, 76.0),
    ReliefBand(6.4, 0.022, 11.0, 31.0)
)

internal fun reliefStrength(base: Double, ruggedness: Double) =
    smoothRange(0.06, 0.59, base) *
        (0.038 + 1.38 * smoothRange(0.03, 0.37, ruggedness) + 0.64 * smoothRange(0.32, 1.29, base))

/** Preserve the simulation's large-scale elevation. Compress procedural relief
 * progressively at high amplitudes so nearby ranges keep plausible heights. */
private fun visualBed(elevation: Double, ruggedness: Double, detail: Double): Double {
    val limit = if (detail >= 0) {
        0.54 + 1.85 * smoothRange(0.37, 2.25, elevation) + 0.32 * ruggedness
    } else elevation * 0.82
    val span = limit * 0.68
    val excess = (abs(detail) - limit * 0.32).coerceAtLeast(0.0)
    val displacement = abs(detail) - excess * excess / (span + excess)
    return (elevation + displacement * sign(detail)).coerceAtMost(TERRAIN_CEILING_KM - 0.5)
}

private fun shoreDisplacement(elevation: Double, ruggedness: Double, metric: Vector3, seed: Vector3): Double {
    val fade = (1 - smoothRange(0.06, 0.48, abs(elevation)))
    if (fade == 0.0) return 0.0
    val irregularity = PlanetNoise.sample(metric * 0.105 + seed).x * 0.068 +
        PlanetNoise.sample(metric * 0.71 + seed).y * 0.023
    return irregularity * (0.37 + 0.63 * ruggedness) * fade
}

/** Camera-independent textures. Geometry survives weather and vegetation updates. */
internal class PhysicalGlobeFields(val terrain: Bitmap32, val appearance: Bitmap32, val phase: Double, val channels: PlanetChannels) {
    private val seed = Vector3(phase, phase * 0.63, phase * -0.47)

    private fun sample(p: Vector3, bitmap: Bitmap32, band: Int): Pair<Double, Double> {
        val rows = terrain.height
        val x = 1 + (0.5 + atan2(p.y, p.x) / (2 * PI)) * (terrain.width - 2)
        val y = (0.5 - asin(p.z.coerceIn(-1.0, 1.0)) / PI) * (rows - 1)
        return sampleTerrainTexels(bitmap, x, rows * band + y, rows * (band + 1) - 2)
    }

    fun coarse(p: Vector3) = sample(p, terrain, 0)

    fun safeOceanStep(point: Vector3, radius: Double, maxResidual: Double): Double {
        val longitudeCells = terrain.width - 2
        val latitudeCells = terrain.height - 1
        val horizontal = hypot(point.x, point.y)
        val x = 1 + (0.5 + atan2(point.y, point.x) / (2 * PI)) * longitudeCells
        val y = (0.5 - atan2(point.z, horizontal) / PI) * latitudeCells
        val left = floor(x).toInt().coerceIn(0, terrain.width - 2)
        val top = floor(y).toInt().coerceIn(0, terrain.height - 2)
        for (dy in 0..1) for (dx in 0..1) {
            val node = RGBA(terrain.ints[(top + dy) * terrain.width + left + dx])
            val height = (((node.r shl 8) or node.g) - 32768) * 0.0005
            if (height + OCEAN_BOUND_MARGIN_KM + maxResidual >= 0.0) return 0.0
        }
        val eastWest = minOf(x - left, left + 1 - x) * (2 * PI / longitudeCells)
        val northSouth = minOf(y - top, top + 1 - y) * (PI / latitudeCells)
        // Euclidean distances to the nearest meridian plane and latitude cone.
        return (0.98 * radius * minOf(horizontal * sin(eastWest), sin(northSouth)) - 0.005).coerceAtLeast(0.0)
    }

    fun coast(p: Vector3, base: Double, ruggedness: Double) =
        base + shoreDisplacement(base, ruggedness, p * PLANET_RADIUS_KM, seed)

    fun proceduralBed(p: Vector3, coast: Double, ruggedness: Double, distance: Double, bandCount: Int = terrainBands.size): Double {
        val strength = reliefStrength(coast, ruggedness)
        if (strength <= 0.001 || distance >= terrainBands.first().fadesBy) return coast
        val mx = p.x * PLANET_RADIUS_KM
        val my = p.y * PLANET_RADIUS_KM
        val mz = p.z * PLANET_RADIUS_KM
        return PlanetNoise.sampleChannels(mx * 0.014 + seed.x, my * 0.014 + seed.y, mz * 0.014 + seed.z) { wx, wy, wz ->
            val x = mx + 0.41 * my + wx * 24.0
            val y = my * 0.81 - 0.27 * mz + wy * 24.0
            val z = mz * 1.22 + wz * 24.0
            var detail = 0.0
            for (i in 0 until bandCount) {
                val band = terrainBands[i]
                if (distance < band.fadesBy) detail += band.sample(x, y, z, seed, distance)
            }
            visualBed(coast, ruggedness, detail * strength)
        }
    }

    fun referenceHeight(p: Vector3, distance: Double): Double {
        val (base, ruggedness) = coarse(p)
        val shore = coast(p, base, ruggedness)
        if (shore <= 0.0) return 0.0
        return resolvedLandscapeBed(shore, channels.bed(p, proceduralBed(p, shore, ruggedness, distance), distance), 0.0)
    }

    fun height(p: Vector3, distance: Double, regions: RegionalCoverage = RegionalCoverage.Empty): Double {
        val (base, ruggedness) = coarse(p)
        val coast = coast(p, base, ruggedness)
        val regional = regions.sample(p)
        val weight = regional?.weight ?: 0.0
        val residual = (regional?.height ?: 0.0) * weight
        if (coast <= 0.0) return maxOf(0.0, coast + residual)
        val channelBed = channels.bed(p, proceduralBed(p, coast, ruggedness, distance), distance)
        val bed = resolvedLandscapeBed(coast, channelBed, residual)
        val (weightedLevel, coverage) = sample(p, appearance, 1)
        val fallbackLake = lakeSurface(bed, weightedLevel, coverage) - bed
        val lake = regional?.lake
        val localDepth = if (lake == null || lake.id < 0 || lake.coverage <= 0.0) 0.0 else {
            val level = RGBA(appearance.ints[terrain.height * APPEARANCE_BANDS * appearance.width + lake.id])
            val water = (((level.r shl 8) or level.g) - 32768) * 0.0005 - bed
            maxOf(0.0, water) * smoothRange(0.0, 0.0005, water - lake.gate / lake.coverage) *
                smoothRange(0.0, 0.75, lake.coverage)
        }
        val lakeWeight = regional?.lakeWeight ?: 0.0
        val lakeDepth = fallbackLake + (localDepth - fallbackLake) * lakeWeight
        return bed + maxOf(lakeDepth, regional?.visibleChannelDepth ?: 0.0)
    }
}

internal fun resolvedLandscapeBed(shore: Double, reference: Double, residual: Double): Double {
    if (shore <= 0.0) return shore + residual
    val landFloor = shore * 0.04
    return maxOf(landFloor, maxOf(landFloor, reference) + residual)
}

internal fun sampleTerrainTexels(bitmap: Bitmap32, x: Double, y: Double, maxTop: Int): Pair<Double, Double> {
    val left = x.toInt().coerceIn(0, bitmap.width - 2)
    val top = y.toInt().coerceAtMost(maxTop)
    val fx = x - left
    val fy = y - top
    var height = 0.0
    var fraction = 0.0
    for (dy in 0..1) for (dx in 0..1) {
        val weight = (if (dx == 0) 1 - fx else fx) * (if (dy == 0) 1 - fy else fy)
        val texel = RGBA(bitmap.ints[(top + dy) * bitmap.width + left + dx])
        height += (((texel.r shl 8) + texel.g - 32768) * 0.0005) * weight
        fraction += (texel.b / 255.0) * weight
    }
    return height to fraction
}

internal fun lakeSurface(bed: Double, weightedLevel: Double, coverage: Double) =
    bed + maxOf(weightedLevel / maxOf(coverage, 0.001) - bed, 0.0) * smoothRange(0.23, 0.52, coverage)

/** A repeatable 3D lattice stored as guarded XY slices. Hardware filtering does
 * the first two axes and the shader blends Z. CPU picking samples the same bytes.
 */
internal object PlanetNoise {
    const val SIZE = 64
    const val SLICE = SIZE + 2
    const val ACROSS = 8
    private fun hash(x: Int, y: Int, z: Int, channel: Int): Int {
        var value = x * 0x1f123bb5 xor (y * 0x5f356495) xor (z * 0x0f913fff) xor (channel * 0x6c50b47d)
        value = (value xor (value ushr 16)) * 0x7feb352d
        value = (value xor (value ushr 15)) * 0x846ca68b.toInt()
        return (value xor (value ushr 16)) and 255
    }

    val texture by lazy {
        Bitmap32(ACROSS * SLICE, (SIZE / ACROSS) * SLICE, premultiplied = true).apply {
            for (z in 0 until SIZE) {
                val left = (z % ACROSS) * SLICE
                val top = (z / ACROSS) * SLICE
                for (j in 0 until SLICE) for (i in 0 until SLICE) {
                    val x = (i - 1) and (SIZE - 1)
                    val y = (j - 1) and (SIZE - 1)
                    ints[(top + j) * width + left + i] = RGBA(hash(x, y, z, 1), hash(x, y, z, 2), hash(x, y, z, 3), 255).value
                }
            }
        }
    }

    fun sample(p: Vector3): Vector3 = sampleChannels(p.x, p.y, p.z, ::Vector3)

    inline fun <T> sampleChannels(px: Double, py: Double, pz: Double, result: (Double, Double, Double) -> T): T {
        val x = floor(px).toInt()
        val y = floor(py).toInt()
        val z = floor(pz).toInt()
        val fx = smoothRange(0.0, 1.0, px - x)
        val fy = smoothRange(0.0, 1.0, py - y)
        val fz = smoothRange(0.0, 1.0, pz - z)
        var red = 0.0
        var green = 0.0
        var blue = 0.0
        val image = texture
        for (dz in 0..1) {
            val slice = (z + dz) and (SIZE - 1)
            val left = slice % ACROSS * SLICE + (x and (SIZE - 1)) + 1
            val top = slice / ACROSS * SLICE + (y and (SIZE - 1)) + 1
            for (dy in 0..1) for (dx in 0..1) {
                val w = (if (dx == 0) 1 - fx else fx) *
                    (if (dy == 0) 1 - fy else fy) * (if (dz == 0) 1 - fz else fz)
                val texel = RGBA(image.ints[(top + dy) * image.width + left + dx])
                red += w * texel.r
                green += w * texel.g
                blue += w * texel.b
            }
        }
        return result(red * (2.0 / 255) - 1, green * (2.0 / 255) - 1, blue * (2.0 / 255) - 1)
    }
}
