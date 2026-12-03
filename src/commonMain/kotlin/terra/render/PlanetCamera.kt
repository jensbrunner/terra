package terra.render

import terra.world.Vector3
import kotlin.math.*

internal data class ScenicView(
    val projection: GlobeProjection, val range: Double, val tilt: Double = 0.0,
    val heading: Double = 0.0, val lens: Double = 1.0
)

internal enum class TerrainTraceKind { SKY, TERRAIN, OCEAN, BUDGET_EXHAUSTED }
internal data class TerrainTrace(val distance: Double?, val kind: TerrainTraceKind, val samples: Int)

/** A north-up perspective camera with a stable east axis at both poles. Distances are in km. */
internal class PlanetCamera(
    val projection: GlobeProjection, val width: Double, val height: Double,
    range: Double, requestedTilt: Double, private val fields: PhysicalGlobeFields, heading: Double = 0.0, lens: Double = 1.0,
    val regions: RegionalCoverage = RegionalCoverage.Empty
) {
    val zenith = projection.forward
    val aerialDetail = regions.pages.any { it.opacity > 0.0 && it.aerialWeight > 0.0 }
    private val headingNorth = projection.up * cos(heading) + projection.right * sin(heading)
    val right = projection.right * cos(heading) - projection.up * sin(heading)
    val focal = focalLength(width, height) *
        (1 + (lens - 1) * smoothRange(110.0, 650.0, range) * (1 - smoothRange(1700.0, 4400.0, range)))
    // Keep the eye tied to the reference surface while regional detail streams in.
    val altitude = range + fields.referenceHeight(zenith, range) * (1 - smoothRange(50.0, 500.0, range))
    val tilt = requestedTilt * (1 - smoothRange(190.0, 1400.0, range))
    val look = zenith * -cos(tilt) + headingNorth * sin(tilt)
    val up = headingNorth * cos(tilt) + zenith * sin(tilt)
    private val eyeRadius = PLANET_RADIUS_KM + altitude
    val eye = zenith * eyeRadius
    val clearance: Double by lazy {
        var aboveGround = range
        repeat(3) { aboveGround = altitude - surfaceHeight(zenith, aboveGround) }
        aboveGround
    }

    private fun surfaceHeight(point: Vector3, distance: Double) = fields.height(point, distance, regions)

    fun ray(x: Double, y: Double) =
        (look + right * ((x - width * 0.5) / focal) + up * ((height * 0.5 - y) / focal)).normalized()

    /** Returns the first visible land or water hit. A sky click has no simulation tile. */
    fun pointAt(x: Double, y: Double): Vector3? {
        val ray = ray(x, y)
        val distance = trace(ray).distance ?: return null
        return (eye + ray * distance).normalized()
    }

    internal fun trace(ray: Vector3): TerrainTrace {
        fun sky(samples: Int = 0) = TerrainTrace(null, TerrainTraceKind.SKY, samples)
        val along = ray.dot(zenith)
        if (along >= 0) return sky()
        val b = eyeRadius * along
        fun discriminant(height: Double) = b * b - (altitude - height) * (eyeRadius + PLANET_RADIUS_KM + height)
        val outer = discriminant(TERRAIN_CEILING_KM)
        if (outer < 0) return sky()
        var distance = maxOf(0.0, (altitude - TERRAIN_CEILING_KM) *
            (eyeRadius + PLANET_RADIUS_KM + TERRAIN_CEILING_KM) / (-b + sqrt(outer)))
        val sea = discriminant(0.0)
        val seaDistance = if (sea >= 0) altitude * (eyeRadius + PLANET_RADIUS_KM) / (-b + sqrt(sea)) else -1.0
        val stop = if (sea >= 0) seaDistance else -b
        val startHeightTimesRadius = altitude * (eyeRadius + PLANET_RADIUS_KM)

        fun gap(t: Double, position: Vector3): Double {
            val radius = position.length()
            val height = (startHeightTimesRadius + t * (2 * b + t)) / (radius + PLANET_RADIUS_KM)
            return height - surfaceHeight(position * (1 / radius), t)
        }

        var last = distance
        var lastGap = 0.0
        var ridgeEnd = -1.0
        var ridgeStride = 0.0
        val carefulTrace = aerialDetail && altitude < TRACE_NEAR_LIMIT_KM
        val steps = if (carefulTrace) TRACE_NEAR_STEPS else TRACE_STEPS
        val slope = if (carefulTrace) 0.50 + (TRACE_NEAR_SLOPE - 0.50) *
            (1 - smoothRange(45.0, TRACE_NEAR_LIMIT_KM, altitude)) else 0.50
        for (iteration in 0 until steps) {
            val position = eye + ray * distance
            val radius = position.length()
            val ground = surfaceHeight(position * (1 / radius), distance)
            var gap = (startHeightTimesRadius + distance * (2 * b + distance)) / (radius + PLANET_RADIUS_KM) - ground
            val descent = maxOf(0.0, -(b + distance) / PLANET_RADIUS_KM)
            val checkingRidge = distance < ridgeEnd
            if (distance > ridgeEnd && carefulTrace && descent < TRACE_NEAR_MAX_DESCENT && ground > 0.0 && gap in 0.0..0.012 &&
                lastGap > 0.025 && distance - last > 0.035) {
                // A large step can clear a crest and end only a few metres above its back slope.
                ridgeEnd = distance
                distance = maxOf(last, distance - TRACE_RIDGE_WINDOW_KM)
                ridgeStride = (ridgeEnd - distance) / TRACE_RIDGE_PROBES
                continue
            }
            if (gap <= if (checkingRidge) 0.0 else TRACE_EPSILON_KM) {
                val kind = if (ground <= 0.0) TerrainTraceKind.OCEAN else TerrainTraceKind.TERRAIN
                if (iteration == 0 || distance - last < 0.008) return TerrainTrace(distance, kind, iteration + 1)
                fun crossing() = ((last * gap - distance * lastGap) / minOf(gap - lastGap, -1e-6)).coerceIn(last, distance)
                var hit = crossing()
                if (-(b + distance) / PLANET_RADIUS_KM < 0.42) {
                    val middleGap = gap(hit, eye + ray * hit)
                    if (middleGap > 0.0) {
                        last = hit
                        lastGap = middleGap
                    } else {
                        distance = hit
                        gap = middleGap
                    }
                    hit = crossing()
                }
                return TerrainTrace(hit, kind, iteration + 1)
            }
            if (distance >= stop) return sky(iteration + 1)
            last = distance
            lastGap = gap
            if (checkingRidge) {
                distance = minOf(ridgeEnd, distance + ridgeStride)
                continue
            }
            val slopeAllowance = slope - (slope - 0.28) * smoothRange(135.0, 1000.0, distance)
            val step = maxOf(0.013, gap / (slopeAllowance + descent))
            // A shallow ray can cross an entire ridge between otherwise valid samples.
            val cappedStep = if (carefulTrace && descent < TRACE_NEAR_MAX_DESCENT) {
                val shallowStep = minOf(step, TRACE_NEAR_MIN_CAP_KM + TRACE_NEAR_GAP_CAP_FACTOR * gap)
                if (ground <= 0.0 && distance > 12.0) maxOf(shallowStep,
                    fields.safeOceanStep(position * (1 / radius), radius, regions.maxPositiveResidual)) else shallowStep
            } else step
            distance = minOf(stop, distance + cappedStep)
        }
        val seaFallback = seaDistance.takeIf { it >= 0 && surfaceHeight((eye + ray * it).normalized(), it) <= 0.0 }
        return TerrainTrace(seaFallback, TerrainTraceKind.BUDGET_EXHAUSTED, steps)
    }

    fun projectDirection(point: Vector3, tangent: Vector3): Vector3 {
        val sight = point * (PLANET_RADIUS_KM + surfaceHeight(point, (point * PLANET_RADIUS_KM - eye).length())) - eye
        val along = sight.dot(look).coerceAtLeast(0.1)
        return Vector3(tangent.dot(right) - sight.dot(right) / along * tangent.dot(look),
            -(tangent.dot(up) - sight.dot(up) / along * tangent.dot(look)), 0.0)
    }

    companion object {
        fun focalLength(width: Double, height: Double): Double = minOf(width, height) * 1.08
        val homeRange = PLANET_RADIUS_KM * (hypot(1.0, 1.08 / 0.444) - 1)
    }
}
