package terra.world

import kotlin.math.sqrt

data class SphericalCoordinate(val longitudeRadians: Double, val latitudeRadians: Double)

internal data class Vector3(val x: Double, val y: Double, val z: Double) {
    operator fun plus(other: Vector3) = Vector3(x + other.x, y + other.y, z + other.z)
    operator fun minus(other: Vector3) = Vector3(x - other.x, y - other.y, z - other.z)
    operator fun times(scale: Double) = Vector3(x * scale, y * scale, z * scale)
    fun dot(other: Vector3) = x * other.x + y * other.y + z * other.z
    fun cross(other: Vector3) = Vector3(
        y * other.z - z * other.y,
        z * other.x - x * other.z,
        x * other.y - y * other.x
    )
    fun length() = sqrt(dot(this))
    fun normalized() = this * (1 / length())
}

/** Direction in the tile's local 2D panel coordinates. */
enum class SurfaceDirection(val dx: Int, val dy: Int) {
    NORTH(0, -1), EAST(1, 0), SOUTH(0, 1), WEST(-1, 0),
    NORTH_EAST(1, -1), SOUTH_EAST(1, 1), SOUTH_WEST(-1, 1), NORTH_WEST(-1, -1)
}

/** Discrete 2D surface with spherical distances and connected cell neighborhoods. */
interface SphericalSurface {
    val tileCount: Int
    fun coordinate(tile: Int): SphericalCoordinate
    fun tileAt(longitudeRadians: Double, latitudeRadians: Double): Int
    fun tileAtVector(x: Double, y: Double, z: Double): Int
    fun areaFraction(tile: Int): Double
    fun distanceRadians(first: Int, second: Int): Double
    fun neighbor(tile: Int, direction: SurfaceDirection): Int
    fun rotate(coordinate: SphericalCoordinate, poleLongitudeRadians: Double,
               poleLatitudeRadians: Double, angleRadians: Double): SphericalCoordinate
}
