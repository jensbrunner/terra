package terra.world

import kotlin.math.*

enum class PlateBoundary { INTERIOR, SPREADING, SUBDUCTION, COLLISION, TRANSFORM }

class TectonicSnapshot internal constructor(
    private val plate: IntArray, private val boundary: Array<PlateBoundary>,
    private val continental: DoubleArray, private val thickness: DoubleArray,
    private val age: DoubleArray, private val speed: DoubleArray, private val heading: DoubleArray,
    internal val sampledAreaFraction: Double
) {
    fun plateId(tile: Int) = plate[tile]
    fun boundary(tile: Int) = boundary[tile]
    fun continentalFraction(tile: Int) = continental[tile]
    fun thicknessKilometres(tile: Int) = thickness[tile]
    fun crustAgeMyr(tile: Int) = age[tile]
    fun speedCmPerYear(tile: Int) = speed[tile]
    fun headingDegrees(tile: Int) = heading[tile]
}

/** Unit quaternion mapping a plate's material coordinates into the mantle reference frame. */
internal data class PlateRotation(val w: Double, val x: Double, val y: Double, val z: Double) {
    fun forward(p: Vector3) = rotate(p, 1.0)
    fun inverse(p: Vector3) = rotate(p, -1.0)

    private fun rotate(p: Vector3, sign: Double): Vector3 {
        val tx = 2 * sign * (y * p.z - z * p.y)
        val ty = 2 * sign * (z * p.x - x * p.z)
        val tz = 2 * sign * (x * p.y - y * p.x)
        return Vector3(
            p.x + w * tx + sign * (y * tz - z * ty),
            p.y + w * ty + sign * (z * tx - x * tz),
            p.z + w * tz + sign * (x * ty - y * tx)
        )
    }

    fun advance(omega: Vector3, myr: Double): PlateRotation {
        val speed = omega.length()
        if (speed == 0.0) return this
        val half = speed * myr * 0.5
        val s = cos(half)
        val v = omega * (sin(half) / speed)
        val old = Vector3(x, y, z)
        val next = old * s + v * w + v.cross(old)
        val scalar = s * w - v.dot(old)
        val length = sqrt(scalar * scalar + next.dot(next))
        return PlateRotation(scalar / length, next.x / length, next.y / length, next.z / length)
    }

    companion object {
        val IDENTITY = PlateRotation(1.0, 0.0, 0.0, 0.0)
    }
}

/** Thicknesses are solid-equivalent metres in a material cell. Formation dates use Myr. */
internal data class CrustColumn(
    var continental: Double, var sediment: Double, val oceanFormed: Double, var relief: Double,
    var continentFormed: Double = oceanFormed,
    var arc: Double = 0.0, var overlapMyr: Double = 0.0
) {
    val buoyantThickness get() = continental + sediment
    val fraction get() = (continental / CONTINENTAL_COLUMN).coerceIn(0.0, 1.0)
    val thickness get() = buoyantThickness + (1 - fraction) * 7000.0
    val isContinental get() = continental >= 15_000.0

    fun elevation(myr: Double): Double {
        val cooling = sqrt(1 - exp(-max(0.0, myr - oceanFormed) / 54))
        val ocean = -2450 - 3110 * cooling
        val excess = continental - 33_000.0
        val continent = 580 + 0.19 * if (excess <= 0) excess else excess / (1 + excess / 32_000)
        val sedimentElevation = (0.49 - 0.22 * fraction) * sediment
        return ocean * (1 - fraction) + continent * fraction + sedimentElevation + relief + arc
    }

    companion object {
        const val CONTINENTAL_COLUMN = 32_000.0
    }
}

internal data class CrustPlate(
    val id: Int,
    var rotation: PlateRotation,
    var omega: Vector3,
    val born: Double,
    val columns: Array<CrustColumn?>
)

internal data class TectonicState(val tick: Long, val nextPlateId: Int, val plates: List<CrustPlate>)
