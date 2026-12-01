package terra.climate

import terra.world.IcosphereSurface
import terra.world.PlanetScale
import terra.world.Vector3
import kotlin.math.atan2
import kotlin.math.hypot

/** Geometry shared by heat exchange, orographic lift and the diagnostic circulation. */
internal class ClimateMesh(val surface: IcosphereSurface) {
    val count = surface.tileCount
    val area = DoubleArray(count) { surface.areaFraction(it) * PlanetScale.SURFACE_SQUARE_METRES }
    val position = Array(count, surface::unitPosition)
    val east = Array(count) {
        val p = position[it]
        val length = hypot(p.x, p.y)
        if (length > 1e-12) Vector3(-p.y / length, p.x / length, 0.0) else Vector3(0.0, 1.0, 0.0)
    }
    val north = Array(count) { position[it].cross(east[it]) }
    val neighbors = IntArray(3 * count)
    val conductance = DoubleArray(3 * count)
    private val gradientEast = DoubleArray(3 * count)
    private val gradientNorth = DoubleArray(3 * count)

    init {
        val dx = DoubleArray(3)
        val dy = DoubleArray(3)
        for (tile in 0 until count) {
            var xx = 0.0
            var xy = 0.0
            var yy = 0.0
            for (edge in 0..2) {
                val i = 3 * tile + edge
                val other = surface.neighbor(tile, edge)
                neighbors[i] = other
                val offset = (position[other] - position[tile]) * PlanetScale.RADIUS_METRES
                dx[edge] = offset.dot(east[tile])
                dy[edge] = offset.dot(north[tile])
                xx += dx[edge] * dx[edge]
                xy += dx[edge] * dy[edge]
                yy += dy[edge] * dy[edge]
                // The mesh lists edge neighbors in corner order.
                val a = surface.edgeVertex(tile, edge)
                val b = surface.edgeVertex(tile, (edge + 1) % 3)
                conductance[i] = atan2(a.cross(b).length(), a.dot(b)) / surface.distanceRadians(tile, other)
            }
            val determinant = xx * yy - xy * xy
            for (edge in 0..2) {
                gradientEast[3 * tile + edge] = (yy * dx[edge] - xy * dy[edge]) / determinant
                gradientNorth[3 * tile + edge] = (xx * dy[edge] - xy * dx[edge]) / determinant
            }
        }
    }

    fun eastGradient(field: DoubleArray, tile: Int) = gradient(field, tile, gradientEast)
    fun northGradient(field: DoubleArray, tile: Int) = gradient(field, tile, gradientNorth)

    private fun gradient(field: DoubleArray, tile: Int, weights: DoubleArray): Double {
        val i = 3 * tile
        val center = field[tile]
        return weights[i] * (field[neighbors[i]] - center) +
            weights[i + 1] * (field[neighbors[i + 1]] - center) +
            weights[i + 2] * (field[neighbors[i + 2]] - center)
    }
}
