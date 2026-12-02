package terra.render

import terra.world.Vector3
import kotlin.math.*

internal data class ScenicView(
    val projection: GlobeProjection, val range: Double, val tilt: Double = 0.0,
    val heading: Double = 0.0, val lens: Double = 1.0
)

/** A north-up perspective camera with a stable east axis at both poles. Distances are in km. */
internal class PlanetCamera(
    val projection: GlobeProjection, val width: Double, val height: Double,
    range: Double, requestedTilt: Double, private val fields: PhysicalGlobeFields, heading: Double = 0.0, lens: Double = 1.0,
    private val region: RegionalLandscape? = null, private val refinement: Double = 0.0
) {
    val zenith = projection.forward
    private val headingNorth = projection.up * cos(heading) + projection.right * sin(heading)
    val right = projection.right * cos(heading) - projection.up * sin(heading)
    val focal = focalLength(width, height) *
        (1 + (lens - 1) * smoothRange(110.0, 650.0, range) * (1 - smoothRange(1700.0, 4400.0, range)))
    val altitude = range + surfaceHeight(zenith, range) * (1 - smoothRange(50.0, 500.0, range))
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

    private fun surfaceHeight(point: Vector3, distance: Double) = fields.height(point, distance, region, refinement)

    fun ray(x: Double, y: Double) =
        (look + right * ((x - width * 0.5) / focal) + up * ((height * 0.5 - y) / focal)).normalized()

    /** Returns the first visible land or water hit. A sky click has no simulation tile. */
    fun pointAt(x: Double, y: Double): Vector3? {
        val ray = ray(x, y)
        val along = ray.dot(zenith)
        if (along >= 0) return null
        val b = eyeRadius * along
        fun discriminant(height: Double) = b * b - (altitude - height) * (eyeRadius + PLANET_RADIUS_KM + height)
        val outer = discriminant(TERRAIN_CEILING_KM)
        if (outer < 0) return null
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
        repeat(TRACE_STEPS) { iteration ->
            var gap = gap(distance, eye + ray * distance)
            if (gap <= TRACE_EPSILON_KM) {
                if (iteration == 0 || distance - last < 0.008) return (eye + ray * distance).normalized()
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
                return (eye + ray * hit).normalized()
            }
            if (distance >= stop) return null
            last = distance
            lastGap = gap
            val descent = maxOf(0.0, -(b + distance) / PLANET_RADIUS_KM)
            val slopeAllowance = 0.50 - 0.22 * smoothRange(135.0, 1000.0, distance)
            distance = minOf(stop, distance + maxOf(0.013, gap / (slopeAllowance + descent)))
        }
        return if (seaDistance >= 0) (eye + ray * seaDistance).normalized() else null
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
