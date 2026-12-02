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
internal const val TRACE_EPSILON_KM = 0.0015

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
    fun sample(metric: Vector3, warp: Vector3, phase: Vector3, range: Double): Double {
        val basis = Vector3(metric.x + 0.38 * metric.y, metric.y * 0.72 - 0.25 * metric.z, metric.z * 1.29)
        val noise = PlanetNoise.sample(basis * frequency + phase + warp * 1.7)
        // Concentrate ravines in the lower parts of this band. The third
        // channel breaks up contours that would otherwise close into rings.
        val trough = 1 - smoothRange(0.0, 0.57, abs(noise.y + 0.27))
        val ravine = trough * trough * smoothRange(-0.12, 0.62, noise.z - noise.x * 0.5)
        return (0.91 * noise.x + 0.23 * noise.y - 0.58 * ravine + 0.08) * amplitude * (1 - smoothRange(fadesFrom, fadesBy, range))
    }
}

internal val terrainBands = listOf(
    ReliefBand(0.047, 2.35, 215.0, 2700.0),
    ReliefBand(0.17, 1.7, 86.0, 680.0),
    ReliefBand(0.68, 0.54, 35.0, 210.0),
    ReliefBand(2.9, 0.069, 13.0, 65.0)
)

internal fun reliefStrength(base: Double, ruggedness: Double) =
    smoothRange(0.04, 0.73, base) * (0.018 + 0.73 * ruggedness + 0.54 * smoothRange(0.33, 1.85, base))

private fun shoreDisplacement(elevation: Double, ruggedness: Double, distance: Double, metric: Vector3, seed: Vector3): Double {
    val fade = (1 - smoothRange(0.06, 0.48, abs(elevation))) * (1 - smoothRange(450.0, 2300.0, distance))
    if (fade == 0.0) return 0.0
    val irregularity = PlanetNoise.sample(metric * 0.105 + seed).x * 0.068 +
        PlanetNoise.sample(metric * 0.71 + seed).y * 0.023 * (1 - smoothRange(35.0, 260.0, distance))
    return irregularity * (0.37 + 0.63 * ruggedness) * fade
}

/** Camera-independent textures. Geometry survives weather and vegetation updates. */
internal class PhysicalGlobeFields(val terrain: Bitmap32, val appearance: Bitmap32, val phase: Double, val channels: PlanetChannels) {
    private fun sample(p: Vector3, bitmap: Bitmap32, band: Int): Pair<Double, Double> {
        val rows = terrain.height
        val x = 1 + (0.5 + atan2(p.y, p.x) / (2 * PI)) * (terrain.width - 2)
        val y = (0.5 - asin(p.z.coerceIn(-1.0, 1.0)) / PI) * (rows - 1)
        val left = x.toInt().coerceIn(0, terrain.width - 2)
        val top = y.toInt().coerceAtMost(rows - 2)
        val fx = x - left
        val fy = y - top
        var metres = 0.0
        var fraction = 0.0
        for (dy in 0..1) for (dx in 0..1) {
            val weight = (if (dx == 0) 1 - fx else fx) * (if (dy == 0) 1 - fy else fy)
            val texel = RGBA(bitmap.ints[(rows * band + top + dy) * bitmap.width + left + dx])
            metres += (((texel.r shl 8) + texel.g - 32768) * 0.0005) * weight
            fraction += (texel.b / 255.0) * weight
        }
        return metres to fraction
    }

    fun height(p: Vector3, distance: Double): Double {
        val (base, ruggedness) = sample(p, terrain, 0)
        if (base <= -0.48) return 0.0
        val metric = p * PLANET_RADIUS_KM
        val seed = Vector3(phase, phase * 0.63, phase * -0.47)
        val coast = base + shoreDisplacement(base, ruggedness, distance, metric, seed)
        if (coast <= 0.0) return 0.0
        val strength = reliefStrength(coast, ruggedness)
        val detail = if (distance < terrainBands.first().fadesBy) {
            val warp = PlanetNoise.sample(metric * 0.026 + seed)
            terrainBands.sumOf { band ->
                if (distance >= band.fadesBy) 0.0 else band.sample(metric, warp, seed, distance)
            } * strength
        } else 0.0
        val bed = maxOf(coast + detail, coast * 0.15)
        val channelBed = channels.bed(p, bed, distance)
        val (weightedLevel, coverage) = sample(p, appearance, 1)
        return lakeSurface(channelBed, weightedLevel, coverage)
    }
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

    fun sample(p: Vector3): Vector3 {
        val x = floor(p.x).toInt()
        val y = floor(p.y).toInt()
        val z = floor(p.z).toInt()
        val fx = smoothRange(0.0, 1.0, p.x - x)
        val fy = smoothRange(0.0, 1.0, p.y - y)
        val fz = smoothRange(0.0, 1.0, p.z - z)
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
        return Vector3(red * (2.0 / 255) - 1, green * (2.0 / 255) - 1, blue * (2.0 / 255) - 1)
    }
}
