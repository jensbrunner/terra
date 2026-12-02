package terra.render

import terra.world.IcosphereSurface
import terra.world.Vector3
import terra.world.WorldSnapshot
import terra.world.coordinate
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/** Frames an actual coast in the current simulation, looking inland from offshore. */
internal class CoastalFlyover(val projection: GlobeProjection, val heading: Double) {
    companion object {
        const val ALTITUDE = 122.0
        const val TILT = 62.0 * PI / 180
        private val RIDGE_ROWS = doubleArrayOf(-0.15, -0.077, -0.035, 0.014)
        private val COAST_ROWS = doubleArrayOf(0.17, 0.29, 0.40)
        private val COLUMNS = doubleArrayOf(-0.52, -0.26, 0.0, 0.26, 0.52)

        fun find(world: WorldSnapshot): CoastalFlyover? {
            val surface = world.surface
            val heights = DoubleArray(surface.tileCount, world::heightMetres)
            val relief = DoubleArray(surface.tileCount) { tile ->
                val height = heights[tile].coerceAtLeast(0.0)
                (0 until surface.neighborCount(tile)).maxOf { edge ->
                    abs(height - heights[surface.neighbor(tile, edge)].coerceAtLeast(0.0))
                }
            }
            val sampleTiles = IntArray(IcosphereSurface.MAX_SAMPLES)
            val weights = DoubleArray(sampleTiles.size)
            fun elevation(point: Vector3): Double {
                val size = surface.sample(point, sampleTiles, weights)
                var value = 0.0
                for (index in 0 until size) value += heights[sampleTiles[index]] * weights[index]
                return value
            }

            val altitudeTerm = ALTITUDE * (2 * PLANET_RADIUS_KM + ALTITUDE)
            val seaward = 155.0 / PLANET_RADIUS_KM
            val tiltSin = sin(TILT)
            val tiltCos = cos(TILT)
            var bestScore = Double.NEGATIVE_INFINITY
            var best: CoastalFlyover? = null
            for (land in heights.indices) {
                if (world.isOcean(land)) continue
                val ground = surface.unitPosition(land)
                for (edge in 0 until surface.neighborCount(land)) {
                    val adjacent = surface.neighbor(land, edge)
                    if (!world.isOcean(adjacent)) continue
                    var dry = ground
                    var wet = surface.unitPosition(adjacent)
                    repeat(7) {
                        val middle = (dry + wet).normalized()
                        if (elevation(middle) > 0) dry = middle else wet = middle
                    }
                    val coast = (dry + wet).normalized()
                    val inland = (ground - coast * ground.dot(coast)).normalized()
                    val alongshore = coast.cross(inland)

                    for (side in -1..1 step 2) {
                        val bearing = inland * 0.82 + alongshore * (side * sqrt(1 - 0.82 * 0.82))
                        val eye = coast * cos(seaward) - bearing * sin(seaward)
                        if (elevation(eye) >= 0) continue
                        val ahead = (coast - eye * eye.dot(coast)).normalized()
                        val right = ahead.cross(eye)
                        val look = ahead * tiltSin - eye * tiltCos
                        val up = ahead * tiltCos + eye * tiltSin
                        val cameraPosition = eye * (PLANET_RADIUS_KM + ALTITUDE)
                        fun spherePoint(x: Double, y: Double): Vector3 {
                            val ray = (look + right * x - up * y).normalized()
                            val halfB = cameraPosition.dot(ray)
                            val t = altitudeTerm / (-halfB + sqrt((halfB * halfB - altitudeTerm).coerceAtLeast(0.0)))
                            return (cameraPosition + ray * t).normalized()
                        }
                        var water = 0
                        for (y in COAST_ROWS) for (x in COLUMNS) {
                            if (elevation(spherePoint(x, y)) < 0) water++
                        }
                        if (water == 0) continue
                        var score = 0.0
                        for (y in RIDGE_ROWS) for (x in COLUMNS) {
                            val point = spherePoint(x, y)
                            val height = elevation(point)
                            if (height <= 0) continue
                            val tile = surface.tileAtVector(point.x, point.y, point.z)
                            val foothillWeight = 1.0 + y * 3
                            score += (height * 0.46 + relief[tile] * 1.29) *
                                foothillWeight * (1.0 - abs(x) * 0.18)
                        }
                        // Water in one corner and visible land at the other keeps the coast in frame.
                        score *= 1.0 - abs(water - 7) * 0.055
                        if (score <= bestScore) continue
                        bestScore = score
                        val coordinate = eye.coordinate()
                        val projection = GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
                        val heading = atan2(ahead.dot(projection.right), ahead.dot(projection.up))
                        best = CoastalFlyover(projection, heading)
                    }
                }
            }
            return best
        }
    }
}
