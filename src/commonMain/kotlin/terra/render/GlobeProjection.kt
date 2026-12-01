package terra.render

import terra.world.Vector3
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/** Orthographic camera in unit-sphere coordinates. Screen Y increases downwards. */
internal class GlobeProjection(longitude: Double, latitude: Double) {
    val right = Vector3(-sin(longitude), cos(longitude), 0.0)
    val up = Vector3(-sin(latitude) * cos(longitude), -sin(latitude) * sin(longitude), cos(latitude))
    val forward = Vector3(cos(latitude) * cos(longitude), cos(latitude) * sin(longitude), sin(latitude))
    fun pointAt(x: Double, y: Double): Vector3? {
        val depthSquared = 1 - x * x - y * y
        if (depthSquared < 0) return null
        return right * x - up * y + forward * sqrt(depthSquared)
    }

    fun project(point: Vector3) = Vector3(point.dot(right), -point.dot(up), point.dot(forward))
}
