package terra.world

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.hypot

/** A tapered depression and outer rise on the downgoing side of an active trench. */
internal class TrenchRelief(private val width: Int, private val height: Int, private val sx: Double, private val sy: Double) {
    private data class Offset(val x: Int, val y: Int, val depression: Double, val rise: Double)

    private val profiles = mutableMapOf<Pair<Double, Double>, List<Offset>>()
    private val depression = DoubleArray(width * height)
    private val rise = DoubleArray(width * height)

    fun clear() {
        depression.fill(0.0)
        rise.fill(0.0)
    }

    fun bend(lower: Int, inwardX: Double, inwardY: Double, convergence: Double, owners: IntArray, continental: BooleanArray) {
        val offsets = profiles.getOrPut(inwardX to inwardY) { profile(inwardX, inwardY) }
        val load = (convergence / 0.32).coerceIn(0.0, 1.2)
        val x = lower % width
        val y = lower / width
        val plate = owners[lower]
        for (offset in offsets) {
            val i = worldIndex(x + offset.x, y + offset.y, width, height)
            if (owners[i] != plate || continental[i]) continue
            depression[i] = maxOf(depression[i], load * offset.depression)
            rise[i] = maxOf(rise[i], load * offset.rise)
        }
    }

    fun deflection(i: Int, previous: Double, elevation: Double, sea: Double): Double {
        val lift = minOf(rise[i], (sea - 0.045 - elevation).coerceAtLeast(0.0))
        val sink = minOf(depression[i], (elevation - sea + 0.42).coerceAtLeast(0.0))
        val target = lift - sink
        return previous + (target - previous) * if (abs(target) > abs(previous)) 0.19 else 0.10
    }

    private fun profile(nx: Double, ny: Double): List<Offset> {
        val rx = ceil(8 * sx).toInt()
        val ry = ceil(8 * sy).toInt()
        val strikeWidth = maxOf(2.0, 0.52 * hypot(1 / sx, 1 / sy))
        return buildList {
            for (oy in -ry..ry) for (ox in -rx..rx) {
                val x = ox / sx
                val y = oy / sy
                val across = x * nx + y * ny
                if (across < -0.85 || across > 7.75) continue
                val along = x * ny - y * nx
                val taper = lobe(along / strikeWidth)
                val down = 0.115 * lobe((across - 0.2) / 3.0) * taper
                val up = 0.018 * lobe((across - 5.0) / 2.75) * taper
                if (down > 0 || up > 0) add(Offset(ox, oy, down, up))
            }
        }
    }

    private fun lobe(distance: Double): Double {
        val t = (1 - abs(distance)).coerceAtLeast(0.0)
        return t * t * (3 - 2 * t)
    }
}
