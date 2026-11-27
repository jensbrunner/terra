package terra.world

import kotlin.math.max
import kotlin.math.min

/** An age-mixed deposit measured in rock-equivalent metres above the basement. */
internal class SedimentaryRock(size: Int) {
    val thickness = FloatArray(size)
    val meanBurialYear = FloatArray(size)

    fun bury(tile: Int, amount: Float, millionYears: Int) {
        if (amount <= 0f) return
        val total = thickness[tile] + amount
        meanBurialYear[tile] += (millionYears - meanBurialYear[tile]) * amount / total
        thickness[tile] = total
    }

    fun remove(tile: Int, amount: Float): Float {
        val removed = min(amount, thickness[tile])
        thickness[tile] -= removed
        return removed
    }

    fun metamorphose(tile: Int, compression: Float): Float {
        // Deep or strongly compressed deposits become part of the basement.
        val column = thickness[tile]
        val deepBurial = max(0f, column - 1800f) * 0.034f
        val pressure = column * (compression / 24_000f).coerceIn(0f, 0.04f)
        return remove(tile, deepBurial + pressure)
    }

    fun copy(from: SedimentaryRock, source: Int, target: Int) {
        thickness[target] = from.thickness[source]
        meanBurialYear[target] = from.meanBurialYear[source]
    }
}
