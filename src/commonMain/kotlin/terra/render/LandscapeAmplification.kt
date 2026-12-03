package terra.render

import terra.world.Vector3
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.pow
import kotlin.math.roundToInt

/** Cascade of slope-oriented tributary seeds, implicit incision, and downhill mass wasting. */
internal fun multiscaleTerrain(
    nodes: DoubleArray, parentSize: Int, extentKm: Double, finalSize: Int, humidity: Double,
    iterations: Int = 4, seed: Double = 0.0, checkCancelled: () -> Unit = {}
): DoubleArray {
    var previous = nodes
    var previousSize = parentSize
    val original = nodes
    val stages = listOf(49, 121, 241, finalSize).filter { it > parentSize && it <= finalSize }.distinct()
    for (size in stages) {
        val spacing = extentKm / (size - 1)
        val parentSpacing = extentKm / (previousSize - 1)
        val bed = DoubleArray(size * size)
        val rim = DoubleArray(bed.size)
        val rain = DoubleArray(bed.size)
        val rock = DoubleArray(bed.size)
        for (y in 0 until size) {
            checkCancelled()
            for (x in 0 until size) {
                val i = y * size + x
                val u = x.toDouble() / (size - 1)
                val v = y.toDouble() / (size - 1)
                val px = u * (previousSize - 1)
                val py = v * (previousSize - 1)
                val base = sampleCubic(original, parentSize, u * (parentSize - 1), v * (parentSize - 1))
                rim[i] = base
                if (x == 0 || x == size - 1 || y == 0 || y == size - 1 || base <= 0.0) {
                    bed[i] = base
                    continue
                }
                val width = maxOf(parentSpacing, 3.2 * spacing)
                val position = Vector3(u * extentKm / width, v * extentKm / width, 11.0 + size * 0.31 + seed)
                val warp = PlanetNoise.sample(position * 0.62)
                val east = (sampleCubic(previous, previousSize, px + 0.6, py) -
                    sampleCubic(previous, previousSize, px - 0.6, py)) / (1.2 * parentSpacing)
                val north = (sampleCubic(previous, previousSize, px, py + 0.6) -
                    sampleCubic(previous, previousSize, px, py - 0.6)) / (1.2 * parentSpacing)
                val slope = hypot(east, north)
                val orientation = maxOf(0.07, slope)
                val direction = Vector3(east / orientation, north / orientation, 0.0)
                val domain = position + warp * 0.7
                val detail = PlanetNoise.sample(domain)
                // Average downhill to elongate the seed into the parent slope instead
                // of rotating absolute map coordinates with a changing local direction.
                val aligned = (PlanetNoise.sample(domain + direction * 0.72).y +
                    PlanetNoise.sample(domain - direction * 0.72).y + detail.y) / 3
                val rough = smoothRange(0.015, 0.24, slope) * smoothRange(0.008, 0.10, base)
                val strength = 0.21 * width * rough
                val germ = strength * (detail.x * 0.45 + aligned * 0.55)
                val anchor = smoothRange(0.0, 0.10, minOf(u, v, 1 - u, 1 - v))
                val prior = sampleCubic(previous, previousSize, px, py)
                bed[i] = maxOf(0.01, prior + anchor * germ)
                rain[i] = humidity * (0.83 + 0.17 * warp.z)
                rock[i] = 0.48 + 0.52 * rough
            }
        }
        val slide = DoubleArray(bed.size)
        repeat(iterations) {
            val (order, receiver, flow, length) = routeLandscape(size, spacing, bed, rim, rain, checkCancelled = checkCancelled)
            val starting = bed.copyOf()
            for ((step, i) in order.withIndex()) {
                if (step % size == 0) checkCancelled()
                val next = receiver[i]
                if (next < 0 || starting[i] <= maxOf(0.0, starting[next])) continue
                val k = 0.34 * rock[i] * flow[i].pow(0.47) / length[i]
                val cut = (starting[i] - maxOf(0.0, bed[next])) * k / (1 + k)
                val ageBudget = 0.34 + 0.22 * smoothRange(0.4, 2.8, rim[i])
                bed[i] = maxOf(starting[i] - cut, rim[i] - ageBudget, 0.012)
            }
            slide.fill(0.0)
            for (y in 1 until size - 1) {
                checkCancelled()
                for (x in 1 until size - 1) {
                    val i = y * size + x
                    if (rim[i] <= 0.0) continue
                    // Account for each undirected pair once and move equal thickness in both directions.
                    for (axis in 0..1) {
                        val j = i + if (axis == 0) 1 else size
                        if ((axis == 0 && x == size - 2) || (axis == 1 && y == size - 2) || rim[j] <= 0.0) continue
                        val excess = (abs(bed[i] - bed[j]) - 0.63 * spacing).coerceAtLeast(0.0)
                        val transport = 0.16 * excess
                        val signed = if (bed[i] >= bed[j]) transport else -transport
                        slide[i] -= signed
                        slide[j] += signed
                    }
                }
            }
            for (i in bed.indices) bed[i] += slide[i]
        }
        restoreParentMean(bed, rim, size, parentSize, checkCancelled)
        previous = bed
        previousSize = size
    }
    return previous
}

/** Keep the broad relief while returning mean incision to each coarse footprint. */
private fun restoreParentMean(
    bed: DoubleArray, rim: DoubleArray, size: Int, parentSize: Int, checkCancelled: () -> Unit
) {
    val residual = DoubleArray(parentSize * parentSize)
    val counts = IntArray(residual.size)
    val scale = (parentSize - 1.0) / (size - 1)
    for (i in bed.indices) {
        if (i % size == 0) checkCancelled()
        if (rim[i] <= 0.0) continue
        val x = (i % size * scale).roundToInt()
        val y = (i / size * scale).roundToInt()
        val coarse = y * parentSize + x
        residual[coarse] += bed[i] - rim[i]
        counts[coarse]++
    }
    for (i in residual.indices) residual[i] /= maxOf(1, counts[i])
    for (y in 1 until size - 1) {
        checkCancelled()
        for (x in 1 until size - 1) {
            val i = y * size + x
            if (rim[i] <= 0.0) continue
            val edge = minOf(x, y, size - 1 - x, size - 1 - y)
            val fade = smoothRange(0.0, 2.0 / scale, edge.toDouble())
            bed[i] = maxOf(0.012, bed[i] - fade * sampleCubic(residual, parentSize, x * scale, y * scale))
        }
    }
}

private fun sampleCubic(values: DoubleArray, size: Int, x: Double, y: Double): Double {
    val left = floor(x).toInt()
    val top = floor(y).toInt()
    val u = x - left
    val v = y - top
    fun interpolate(a: Double, b: Double, c: Double, d: Double, t: Double): Double {
        val polynomial = b + 0.5 * t * (c - a + t * (2 * a - 5 * b + 4 * c - d + t * (3 * (b - c) + d - a)))
        return polynomial.coerceIn(minOf(b, c), maxOf(b, c))
    }
    fun row(offset: Int): Double {
        val start = (top + offset).coerceIn(0, size - 1) * size
        fun sample(dx: Int) = values[start + (left + dx).coerceIn(0, size - 1)]
        return interpolate(sample(-1), sample(0), sample(1), sample(2), u)
    }
    return interpolate(row(-1), row(0), row(1), row(2), v)
}

/** Keep the local contrast of the candidate while the regional page supplies the broad relief. */
internal fun aerialHighPass(size: Int, spacing: Double, change: DoubleArray, checkCancelled: () -> Unit): DoubleArray {
    val radius = (1.35 / spacing).roundToInt().coerceIn(1, size - 1)
    val horizontal = DoubleArray(change.size)
    fun smooth(input: DoubleArray, output: DoubleArray, stride: Int, lineStride: Int) {
        for (line in 0 until size) {
            checkCancelled()
            val offset = line * lineStride
            var first = 0
            var last = radius
            var total = 0.0
            for (i in first..last) total += input[offset + i * stride]
            for (i in 0 until size) {
                output[offset + i * stride] = total / (last - first + 1)
                if (i >= radius) total -= input[offset + first++ * stride]
                if (last < size - 1) total += input[offset + ++last * stride]
            }
        }
    }
    smooth(change, horizontal, 1, size)
    val broad = DoubleArray(change.size)
    smooth(horizontal, broad, size, 1)
    for (i in broad.indices) broad[i] = change[i] - broad[i]
    return broad
}
