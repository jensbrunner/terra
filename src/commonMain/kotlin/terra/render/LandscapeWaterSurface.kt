package terra.render

import terra.climate.YEAR_SECONDS
import kotlin.math.max
import kotlin.math.sqrt

internal const val LOCAL_WATER_FEATHER = 0.12
internal const val CHANNEL_DEPTH_STEP_KM = 0.000125
internal const val CHANNEL_DEPTH_CODES = 127
private const val RUNOFF_METRES_PER_YEAR = 0.28
internal const val CUBIC_METRES_PER_SECOND_PER_FLOW = RUNOFF_METRES_PER_YEAR * 1e6 / YEAR_SECONDS
private const val COASTAL_CHANNEL_MIN_FLOW = 3.0
private const val MAX_BACKWATER_DEPTH_KM = 0.014

internal data class LandscapeWaterSurface(val wet: FloatArray, val sediment: FloatArray, val channelDepth: FloatArray?)

/** Derive subtexel stream coverage and a valley-floor material proxy from the finished bed. */
internal fun landscapeWaterSurface(
    size: Int, spacing: Double, bed: DoubleArray, runoff: DoubleArray, exteriorFlow: DoubleArray?,
    checkCancelled: () -> Unit
): LandscapeWaterSurface {
    val receiver = IntArray(bed.size) { -1 }
    val inflows = IntArray(bed.size)
    val length = FloatArray(bed.size)
    val diagonal = spacing * sqrt(2.0)
    for (y in 1 until size - 1) {
        checkCancelled()
        for (x in 1 until size - 1) {
            val i = y * size + x
            if (bed[i] <= 0.0) continue
            var steepest = 0.0
            var downstream = -1
            var reach = spacing
            for (dy in -1..1) for (dx in -1..1) {
                val next = i + dy * size + dx
                val distance = if (dx == 0 || dy == 0) spacing else diagonal
                val gradient = (bed[i] - maxOf(0.0, bed[next])) / distance
                if (gradient <= steepest) continue
                steepest = gradient
                downstream = next
                reach = distance
            }
            if (downstream < 0) continue
            receiver[i] = downstream
            length[i] = reach.toFloat()
            inflows[downstream]++
        }
    }
    // Strict downhill edges form an acyclic graph. Accumulate from headwaters
    // without priority-flooding closed basins or carrying water over their rims.
    val order = IntArray(bed.size)
    val flow = DoubleArray(bed.size) { runoff[it] * spacing * spacing + (exteriorFlow?.get(it) ?: 0.0) }
    var end = 0
    for (i in inflows.indices) if (inflows[i] == 0) order[end++] = i
    var position = 0
    while (position < end) {
        if (position % size == 0) checkCancelled()
        val i = order[position++]
        val next = receiver[i]
        if (next < 0) continue
        flow[next] += flow[i]
        if (--inflows[next] == 0) order[end++] = next
    }
    val wet = FloatArray(bed.size)
    val sediment = FloatArray(bed.size)
    val valleyFloor = FloatArray(bed.size) { Float.NaN }
    val distanceToStream = FloatArray(bed.size)
    for (position in order.indices.reversed()) {
        if (position % size == 0) checkCancelled()
        val i = order[position]
        val next = receiver[i]
        if (next < 0) continue
        val drop = bed[i] - maxOf(0.0, bed[next])
        val gradient = drop / length[i]
        val discharge = flow[i] * CUBIC_METRES_PER_SECOND_PER_FLOW
        // The flux proxy uses a representative runoff depth. Width covers the
        // fraction of one grid cell occupied by the reach, including a diagonal.
        if (discharge >= 0.08) {
            val coverage = reachCoverage(discharge, gradient, length[i].toDouble(), spacing) *
                smoothRange(0.08, 0.45, discharge)
            wet[i] = max(wet[i], coverage.toFloat())
            wet[next] = max(wet[next], coverage.toFloat())
            valleyFloor[i] = bed[i].toFloat()
        } else {
            val floor = valleyFloor[next]
            val distance = distanceToStream[next] + length[i]
            if (!floor.isNaN() && distance <= 3.0) {
                valleyFloor[i] = floor
                distanceToStream[i] = distance
            }
        }

        if (!valleyFloor[i].isNaN()) {
            val relative = bed[i] - valleyFloor[i]
            sediment[i] = ((1 - smoothRange(0.006, 0.075, relative)) *
                (1 - smoothRange(0.012, 0.10, gradient)) *
                (1 - smoothRange(0.25, 2.7, distanceToStream[i].toDouble())) *
                smoothRange(0.04, 1.5, discharge)).toFloat()
        }
    }
    val channelDepth = if (exteriorFlow != null && exteriorFlow.sum() * CUBIC_METRES_PER_SECOND_PER_FLOW >= COASTAL_CHANNEL_MIN_FLOW &&
        bed.any { it <= 0.0 }) {
        connectedCoastalWater(size, spacing, bed, runoff, exteriorFlow, wet, checkCancelled)
    } else null
    return LandscapeWaterSurface(wet, sediment, channelDepth)
}

/** Backwater can span a shallow sill when the entire reach has a supported path to sea. */
private fun connectedCoastalWater(
    size: Int, spacing: Double, bed: DoubleArray, runoff: DoubleArray, exteriorFlow: DoubleArray,
    wet: FloatArray, checkCancelled: () -> Unit
): FloatArray {
    val coast = coastalOutletClasses(size, bed, checkCancelled)
    val depth = FloatArray(bed.size)
    if (coast.none { it == 0.0 }) return depth
    val (order, receiver, _, length) = routeLandscape(size, spacing, bed, coast, runoff, exteriorFlow, checkCancelled)
    val level = DoubleArray(bed.size) { Double.NaN }
    for (position in order.indices) {
        if (position % size == 0) checkCancelled()
        val i = order[position]
        if (coast[i] == 0.0) {
            level[i] = 0.0
            continue
        }
        val next = receiver[i]
        if (next < 0 || level[next].isNaN()) continue
        val water = maxOf(bed[i] + 0.0012, level[next])
        if (water - bed[i] <= MAX_BACKWATER_DEPTH_KM) level[i] = water
    }

    val accumulated = DoubleArray(bed.size) { runoff[it] * spacing * spacing + exteriorFlow[it] }
    for (position in order.indices.reversed()) {
        if (position % size == 0) checkCancelled()
        val i = order[position]
        val next = receiver[i]
        if (next < 0 || level[i].isNaN()) continue
        accumulated[next] += accumulated[i]
        val discharge = accumulated[i] * CUBIC_METRES_PER_SECOND_PER_FLOW
        if (discharge < COASTAL_CHANNEL_MIN_FLOW) continue
        val slope = (level[i] - level[next]) / length[i]
        val coverage = reachCoverage(discharge, slope, length[i], spacing).toFloat()
        wet[i] = max(wet[i], coverage)
        if (coast[next] == 0.0) wet[next] = max(wet[next], coverage)
        depth[i] = (level[i] - bed[i]).toFloat()
    }
    return depth
}

/** Only sea-level water linked to the outside of the terrain halo serves as a marine outlet. */
internal fun coastalOutletClasses(size: Int, bed: DoubleArray, checkCancelled: () -> Unit): DoubleArray {
    val coast = DoubleArray(bed.size) { 1.0 }
    val queue = IntArray(bed.size)
    var end = 0
    fun add(i: Int) {
        if (bed[i] > 0.0 || coast[i] == 0.0) return
        coast[i] = 0.0
        queue[end++] = i
    }
    for (i in 0 until size) {
        add(i)
        add((size - 1) * size + i)
        add(i * size)
        add(i * size + size - 1)
    }
    var position = 0
    while (position < end) {
        if (position % size == 0) checkCancelled()
        val i = queue[position++]
        if (i % size > 0) add(i - 1)
        if (i % size < size - 1) add(i + 1)
        if (i >= size) add(i - size)
        if (i < bed.size - size) add(i + size)
    }
    return coast
}

private fun reachCoverage(discharge: Double, slope: Double, length: Double, spacing: Double): Double {
    val widthKm = 0.006 * sqrt(discharge) * (1.25 - 0.35 * smoothRange(0.001, 0.03, slope))
    return (widthKm * length / (spacing * spacing)).coerceAtMost(0.85)
}
