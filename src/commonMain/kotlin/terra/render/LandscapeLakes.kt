package terra.render

import terra.IntHeap
import kotlin.math.ceil
import kotlin.math.sqrt

internal const val FIRST_LAKE_CODE = 128
internal const val LAKES_PER_PAGE = 128
internal const val LAKE_GATE_RANGE_KM = 4.0

/** Minimum water level for each node to connect to a seed without leaving its parent basin. */
internal fun lakeGates(
    size: Int, bed: DoubleArray, owner: IntArray, spill: DoubleArray, seed: DoubleArray,
    checkCancelled: () -> Unit
): DoubleArray {
    val gate = DoubleArray(bed.size) { Double.POSITIVE_INFINITY }
    val queue = IntHeap(bed.size) { a, b -> gate[a] < gate[b] || (gate[a] == gate[b] && a < b) }
    for (i in seed.indices) {
        val basin = owner[i]
        if (basin < 0 || bed[i] <= 0.0 || !seed[i].isFinite()) continue
        val level = maxOf(seed[i], bed[i])
        if (level > spill[basin]) continue
        gate[i] = level
        queue.add(i)
    }
    var visited = 0
    while (queue.isNotEmpty()) {
        if (visited++ % size == 0) checkCancelled()
        val i = queue.removeMin()
        val basin = owner[i]
        fun visit(j: Int) {
            if (owner[j] != basin || bed[j] <= 0.0 || gate[j].isFinite()) return
            val level = maxOf(gate[i], bed[j])
            if (level > spill[basin]) return
            gate[j] = level
            queue.add(j)
        }
        // An impermeable corner cannot join two pools.
        if (i % size > 0) visit(i - 1)
        if (i % size < size - 1) visit(i + 1)
        if (i >= size) visit(i - size)
        if (i < bed.size - size) visit(i + size)
    }
    return gate
}

internal fun encodeLakeGate(delta: Double): Int =
    ceil(sqrt((delta / LAKE_GATE_RANGE_KM).coerceIn(0.0, 1.0)) * 255.0).toInt()

internal fun decodeLakeGate(code: Int): Double {
    val root = code / 255.0
    return root * root * LAKE_GATE_RANGE_KM
}
