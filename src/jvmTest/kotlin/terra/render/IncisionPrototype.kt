package terra.render

import kotlin.math.sqrt

/** Experimental render-only solver. All vertical and horizontal distances are in km. */
internal fun amplifyIncision(
    size: Int, spacing: Double, initial: DoubleArray, coast: DoubleArray, runoff: DoubleArray,
    erodibility: DoubleArray, iterations: Int, checkCancelled: () -> Unit
): LandscapePass {
    val bed = initial.copyOf()
    val incised = DoubleArray(bed.size)
    val nextBed = DoubleArray(bed.size)
    repeat(iterations) {
        val (order, receiver, flow, length) = routeLandscape(size, spacing, bed, coast, runoff, checkCancelled = checkCancelled)
        for ((position, i) in order.withIndex()) {
            if (position % size == 0) checkCancelled()
            val next = receiver[i]
            incised[i] = bed[i]
            if (next < 0 || bed[i] <= maxOf(0.0, bed[next])) continue
            val floor = maxOf(0.0, incised[next])
            val alpha = erodibility[i] * 0.065 * sqrt(flow[i]) / length[i]
            val cut = (bed[i] - floor) * alpha / (1 + alpha)
            incised[i] = maxOf(bed[i] - cut, coast[i] * 0.08, initial[i] - erodibility[i] * 0.32)
        }
        incised.copyInto(nextBed)
        val diffusion = minOf(0.18, 0.0015 / (spacing * spacing))
        for (y in 1 until size - 1) {
            checkCancelled()
            for (x in 1 until size - 1) {
                val i = y * size + x
                if (coast[i] <= 0.0) continue
                val laplacian = incised[i - 1] + incised[i + 1] + incised[i - size] + incised[i + size] - 4 * incised[i]
                nextBed[i] = (incised[i] + diffusion * laplacian).coerceIn(
                    maxOf(coast[i] * 0.08, initial[i] - erodibility[i] * 0.32), initial[i] + 0.08
                )
            }
        }
        nextBed.copyInto(bed)
    }
    val (_, receiver, flow, length) = routeLandscape(size, spacing, bed, coast, runoff, checkCancelled = checkCancelled)
    val alluvium = DoubleArray(bed.size) { i ->
        val next = receiver[i]
        if (next < 0) 0.0 else {
            val slope = (bed[i] - maxOf(0.0, bed[next])) / length[i]
            smoothRange(0.5, 4.0, sqrt(flow[i])) * (1 - smoothRange(0.008, 0.080, slope))
        }
    }
    return LandscapePass(bed, alluvium)
}
