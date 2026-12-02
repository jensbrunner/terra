package terra.render

import terra.simulation.WorldPresentationSnapshot
import terra.world.Vector3
import terra.world.coordinate
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.sin

/** Locates a prominent range with an adjacent valley for a low, oblique view. */
internal class MountainFlyover private constructor(private val mountain: Vector3, private val approach: Vector3) {
    fun aircraft(): ScenicView {
        val angle = 32.0 / PLANET_RADIUS_KM
        val eye = mountain * cos(angle) - approach * sin(angle)
        val projection = projectionAt(eye)
        val heading = atan2(mountain.dot(projection.right), mountain.dot(projection.up))
        return ScenicView(projection, FLIGHT_CLEARANCE_KM, 81.0 * PI / 180, heading)
    }

    fun satellite(): ScenicView = ScenicView(projectionAt(mountain), 814.5, lens = 2.6)

    private fun projectionAt(point: Vector3): GlobeProjection {
        val coordinate = point.coordinate()
        return GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
    }

    companion object {
        fun find(snapshot: WorldPresentationSnapshot, fields: PhysicalGlobeFields? = null): MountainFlyover? {
            val world = snapshot.world
            val surface = world.surface
            val heights = DoubleArray(surface.tileCount, world::heightMetres)
            val prominence = DoubleArray(heights.size) { tile ->
                val point = surface.unitPosition(tile)
                val difference = (0 until surface.neighborCount(tile)).maxOf { index ->
                    heights[tile] - heights[surface.neighbor(tile, index)].coerceAtLeast(0.0)
                }
                val cold = snapshot.weather.normals.coldestSeasonC(tile)
                val seasonalSnow = 1 - smoothRange(-8.0, 19.0, cold)
                (heights[tile] * 0.86 + difference * 1.15) *
                    (0.64 + 0.59 * seasonalSnow) * (1 - 0.2 * abs(point.z * point.z))
            }
            val candidates = heights.indices.filter { heights[it] > 0 }.sortedByDescending { prominence[it] }.take(96)
            var best: MountainFlyover? = null
            var bestScore = Double.NEGATIVE_INFINITY
            val centers = ArrayList<Vector3>()
            for (tile in candidates) {
                val center = surface.unitPosition(tile)
                if (centers.any { it.dot(center) > 0.99978 }) continue
                if (centers.size == 18) break
                centers += center
                val lower = (0 until surface.neighborCount(tile)).map { surface.neighbor(tile, it) }
                    .minBy { heights[it] }
                val lowPoint = surface.unitPosition(lower)
                val uphill = (center * center.dot(lowPoint) - lowPoint).normalized()
                val cross = center.cross(uphill)
                for (side in -1..1 step 2) {
                    val bearing = (uphill * 0.76 + cross * (side * 0.65)).normalized()
                    val view = MountainFlyover(center, bearing)
                    if (fields == null) return view
                    val frame = view.aircraft()
                    val camera = PlanetCamera(frame.projection, 1160.0, 800.0, frame.range, frame.tilt, fields, frame.heading)
                    var high = 0.0
                    var low = Double.POSITIVE_INFINITY
                    var relief = 0.0
                    for (row in 0..2) {
                        var previous: Double? = null
                        for (column in 0..4) {
                            val p = camera.pointAt(245.0 + 168 * column, 454.0 + 105 * row) ?: continue
                            val distance = (p * PLANET_RADIUS_KM - camera.eye).length()
                            val height = fields.height(p, distance)
                            high = maxOf(high, height)
                            low = minOf(low, height)
                            previous?.let { relief += abs(height - it) }
                            previous = height
                        }
                    }
                    val cold = snapshot.weather.normals.coldestSeasonC(tile)
                    val current = snapshot.weather.temperatureAtSurfaceTile(tile)
                    val temperature = current * 0.66 + cold * 0.34 - 6.2 * (high - heights[tile] * 0.001)
                    val snow = 1 - smoothRange(-5.0, 18.0, temperature)
                    val score = (high * 0.72 + (high - low) * 1.9 + relief * 0.23) * (0.58 + 1.03 * snow)
                    if (score > bestScore) {
                        bestScore = score
                        best = view
                    }
                }
            }
            return best
        }
    }
}
