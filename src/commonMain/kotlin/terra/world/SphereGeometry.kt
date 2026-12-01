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

internal fun SphericalCoordinate.unitVector(): Vector3 {
    val horizontal = kotlin.math.cos(latitudeRadians)
    return Vector3(horizontal * kotlin.math.cos(longitudeRadians),
        horizontal * kotlin.math.sin(longitudeRadians), kotlin.math.sin(latitudeRadians))
}

internal fun Vector3.coordinate() =
    SphericalCoordinate(kotlin.math.atan2(y, x), kotlin.math.asin(z.coerceIn(-1.0, 1.0)))
