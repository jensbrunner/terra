package terra.world

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.floor
import kotlin.math.sqrt
import kotlin.math.sin
import kotlin.math.cos

/** Six gnomonic cube faces with nearly uniform spherical cells and a shared tile index space. */
class CubedSphereSurface(val faceSize: Int) : SphericalSurface {
    init { require(faceSize >= 2) }

    override val tileCount = 6 * faceSize * faceSize
    private val step = 2.0 / faceSize
    private val frames = FRAMES
    private val positions = Array(tileCount) { tile ->
        val (face, x, y) = cell(tile)
        frames[face].point(-1 + (x + 0.5) * step, -1 + (y + 0.5) * step)
    }
    private val areas = DoubleArray(tileCount) { tile ->
        val (face, x, y) = cell(tile)
        val s0 = -1 + x * step
        val s1 = s0 + step
        val t0 = -1 + y * step
        val t1 = t0 + step
        val frame = frames[face]
        val a = frame.point(s0, t0)
        val b = frame.point(s1, t0)
        val c = frame.point(s1, t1)
        val d = frame.point(s0, t1)
        (triangleArea(a, b, c) + triangleArea(a, c, d)) / (4 * PI)
    }
    private val neighbors = IntArray(tileCount * SurfaceDirection.entries.size) { slot ->
        val tile = slot / SurfaceDirection.entries.size
        neighborIndex(tile, SurfaceDirection.entries[slot % SurfaceDirection.entries.size])
    }

    override fun coordinate(tile: Int): SphericalCoordinate {
        val p = positions[tile]
        return SphericalCoordinate(atan2(p.y, p.x), kotlin.math.asin(p.z.coerceIn(-1.0, 1.0)))
    }

    override fun tileAt(longitudeRadians: Double, latitudeRadians: Double): Int {
        val latCos = cos(latitudeRadians)
        return tileAtVector(latCos * cos(longitudeRadians), latCos * sin(longitudeRadians), sin(latitudeRadians))
    }

    override fun tileAtVector(x: Double, y: Double, z: Double): Int {
        val axis = when {
            abs(x) >= abs(y) && abs(x) >= abs(z) -> if (x >= 0) 0 else 1
            abs(y) >= abs(z) -> if (y >= 0) 2 else 3
            else -> if (z >= 0) 4 else 5
        }
        val frame = frames[axis]
        val denominator = x * frame.normal.x + y * frame.normal.y + z * frame.normal.z
        val s = (x * frame.u.x + y * frame.u.y + z * frame.u.z) / denominator
        val t = (x * frame.v.x + y * frame.v.y + z * frame.v.z) / denominator
        val x = floor((s + 1) / step).toInt().coerceIn(0, faceSize - 1)
        val y = floor((t + 1) / step).toInt().coerceIn(0, faceSize - 1)
        return tileIndex(axis, x, y)
    }

    override fun areaFraction(tile: Int) = areas[tile]

    override fun distanceRadians(first: Int, second: Int): Double {
        val a = positions[first]
        val b = positions[second]
        return atan2(a.cross(b).length(), a.dot(b).coerceIn(-1.0, 1.0))
    }

    override fun neighbor(tile: Int, direction: SurfaceDirection) =
        neighbors[tile * SurfaceDirection.entries.size + direction.ordinal]

    override fun rotate(
        coordinate: SphericalCoordinate,
        poleLongitudeRadians: Double,
        poleLatitudeRadians: Double,
        angleRadians: Double
    ): SphericalCoordinate {
        val point = vector(coordinate.longitudeRadians, coordinate.latitudeRadians)
        val pole = vector(poleLongitudeRadians, poleLatitudeRadians)
        val rotated = point * cos(angleRadians) + pole.cross(point) * sin(angleRadians) +
            pole * (pole.dot(point) * (1 - cos(angleRadians)))
        return SphericalCoordinate(atan2(rotated.y, rotated.x), kotlin.math.asin(rotated.z.coerceIn(-1.0, 1.0)))
    }

    private fun neighborIndex(tile: Int, direction: SurfaceDirection): Int {
        val (face, x, y) = cell(tile)
        val nx = x + direction.dx
        val ny = y + direction.dy
        if (nx in 0 until faceSize && ny in 0 until faceSize) return tileIndex(face, nx, ny)

        if (direction.dx == 0 || direction.dy == 0) {
            val source = frames[face]
            val edgeSign = if (direction.dx != 0) direction.dx else direction.dy
            val edgeNormal = (if (direction.dx != 0) source.u else source.v) * edgeSign.toDouble()
            // A sign flip can produce -0.0 components, which are geometrically equal
            // to +0.0 but need not compare equal in generated data-class equality.
            val targetFace = frames.indexOfFirst { it.normal.dot(edgeNormal) > 0.5 }
            val target = frames[targetFace]
            val alongIndex = if (direction.dx != 0) y else x
            val alongTangent = if (direction.dx != 0) source.v else source.u
            val variableS = abs(alongTangent.dot(target.u)) > 0.5
            val variableCoefficient = if (variableS) alongTangent.dot(target.u) else alongTangent.dot(target.v)
            val targetSFixed = source.normal.dot(target.u).let { if (it > 0) faceSize - 1 else 0 }
            val targetTFixed = source.normal.dot(target.v).let { if (it > 0) faceSize - 1 else 0 }
            val mappedAlong = if (variableCoefficient > 0) alongIndex else faceSize - 1 - alongIndex
            return if (variableS) tileIndex(targetFace, mappedAlong, targetTFixed)
            else tileIndex(targetFace, targetSFixed, mappedAlong)
        }

        // Continue the face's gnomonic coordinates across its edge, then select the adjacent face cell.
        val s = -1 + (nx + 0.5) * step
        val t = -1 + (ny + 0.5) * step
        val point = frames[face].point(s, t)
        return tileAt(atan2(point.y, point.x), kotlin.math.asin(point.z.coerceIn(-1.0, 1.0)))
    }

    private fun cell(tile: Int): Triple<Int, Int, Int> {
        require(tile in 0 until tileCount)
        val perFace = faceSize * faceSize
        val face = tile / perFace
        val withinFace = tile % perFace
        return Triple(face, withinFace % faceSize, withinFace / faceSize)
    }

    private fun tileIndex(face: Int, x: Int, y: Int) = face * faceSize * faceSize + y * faceSize + x

    private fun vector(longitude: Double, latitude: Double): Vector3 {
        val latitudeCos = cos(latitude)
        return Vector3(latitudeCos * cos(longitude), latitudeCos * sin(longitude), sin(latitude))
    }

    private fun triangleArea(a: Vector3, b: Vector3, c: Vector3): Double {
        val numerator = abs(a.dot(b.cross(c)))
        val denominator = 1 + a.dot(b) + b.dot(c) + c.dot(a)
        return 2 * atan2(numerator, denominator)
    }

    private data class Frame(val normal: Vector3, val u: Vector3, val v: Vector3) {
        fun point(s: Double, t: Double): Vector3 = (normal + u * s + v * t).normalized()
    }

    companion object {
        private val FRAMES = arrayOf(
            Frame(Vector3(1.0, 0.0, 0.0), Vector3(0.0, 1.0, 0.0), Vector3(0.0, 0.0, 1.0)),
            Frame(Vector3(-1.0, 0.0, 0.0), Vector3(0.0, -1.0, 0.0), Vector3(0.0, 0.0, 1.0)),
            Frame(Vector3(0.0, 1.0, 0.0), Vector3(-1.0, 0.0, 0.0), Vector3(0.0, 0.0, 1.0)),
            Frame(Vector3(0.0, -1.0, 0.0), Vector3(1.0, 0.0, 0.0), Vector3(0.0, 0.0, 1.0)),
            Frame(Vector3(0.0, 0.0, 1.0), Vector3(0.0, 1.0, 0.0), Vector3(-1.0, 0.0, 0.0)),
            Frame(Vector3(0.0, 0.0, -1.0), Vector3(0.0, 1.0, 0.0), Vector3(1.0, 0.0, 0.0))
        )

        fun forMapDimensions(width: Int, height: Int): CubedSphereSurface {
            require(width > 0 && height > 0)
            // A spherical tile covers roughly four map pixels. The original map has
            // one tile per pixel, but its rectangular area is larger than the sphere
            // implied by the world's radius; this coarser grid restores a similar physical
            // tile scale and reduces raster-remap jitter.
            return CubedSphereSurface(sqrt(width.toDouble() * height / 24).toInt().coerceAtLeast(2))
        }
    }
}
