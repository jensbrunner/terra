package terra.render

import terra.world.Vector3
import kotlin.math.abs
import kotlin.math.pow

internal const val LANDSCAPE_FACE_TILES = 128
internal const val LANDSCAPE_TILE_SPAN = 2.0 / LANDSCAPE_FACE_TILES

/** The cube axes are shared with the terrain shader. V grows with texture row. */
internal enum class LandscapeFace(val normal: Vector3, val uAxis: Vector3, val vAxis: Vector3) {
    POSITIVE_X(Vector3(1.0, 0.0, 0.0), Vector3(0.0, 1.0, 0.0), Vector3(0.0, 0.0, 1.0)),
    NEGATIVE_X(Vector3(-1.0, 0.0, 0.0), Vector3(0.0, 1.0, 0.0), Vector3(0.0, 0.0, 1.0)),
    POSITIVE_Y(Vector3(0.0, 1.0, 0.0), Vector3(1.0, 0.0, 0.0), Vector3(0.0, 0.0, 1.0)),
    NEGATIVE_Y(Vector3(0.0, -1.0, 0.0), Vector3(1.0, 0.0, 0.0), Vector3(0.0, 0.0, 1.0)),
    POSITIVE_Z(Vector3(0.0, 0.0, 1.0), Vector3(1.0, 0.0, 0.0), Vector3(0.0, 1.0, 0.0)),
    NEGATIVE_Z(Vector3(0.0, 0.0, -1.0), Vector3(1.0, 0.0, 0.0), Vector3(0.0, 1.0, 0.0));

    fun point(u: Double, v: Double) = (normal + uAxis * u + vAxis * v).normalized()

    companion object {
        fun at(p: Vector3): LandscapeFace {
            val x = abs(p.x)
            val y = abs(p.y)
            val z = abs(p.z)
            return when {
                x >= y && x >= z -> if (p.x >= 0.0) POSITIVE_X else NEGATIVE_X
                y >= z -> if (p.y >= 0.0) POSITIVE_Y else NEGATIVE_Y
                else -> if (p.z >= 0.0) POSITIVE_Z else NEGATIVE_Z
            }
        }
    }
}

internal data class LandscapeAddress(val face: LandscapeFace, val x: Int, val y: Int) {
    val index get() = (face.ordinal * LANDSCAPE_FACE_TILES + y) * LANDSCAPE_FACE_TILES + x
    val minU get() = -1.0 + x * LANDSCAPE_TILE_SPAN
    val minV get() = -1.0 + y * LANDSCAPE_TILE_SPAN
    val centre get() = point(0.5, 0.5)

    fun point(u: Double, v: Double) = face.point(minU + u * LANDSCAPE_TILE_SPAN, minV + v * LANDSCAPE_TILE_SPAN)

    /** Equivalent uniform cell spacing from the cube projection's local surface area. */
    fun spacing(samples: Int): Double {
        val u = minU + LANDSCAPE_TILE_SPAN * 0.5
        val v = minV + LANDSCAPE_TILE_SPAN * 0.5
        return PLANET_RADIUS_KM * LANDSCAPE_TILE_SPAN / ((samples - 1) * (1 + u * u + v * v).pow(0.75))
    }

    fun offset(dx: Int, dy: Int): LandscapeAddress = at(point(0.5 + dx, 0.5 + dy))

    companion object {
        fun at(p: Vector3): LandscapeAddress {
            val face = LandscapeFace.at(p)
            val scale = 1.0 / (p.dot(face.normal) * LANDSCAPE_TILE_SPAN)
            fun cell(axis: Vector3) = ((p.dot(axis) * scale + LANDSCAPE_FACE_TILES * 0.5).toInt())
                .coerceIn(0, LANDSCAPE_FACE_TILES - 1)
            return LandscapeAddress(face, cell(face.uAxis), cell(face.vAxis))
        }
    }
}
