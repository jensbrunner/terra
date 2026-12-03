package terra.render

import terra.world.Vector3
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sqrt

internal data class RiverCrossing(
    val startX: Int, val startY: Int, val endX: Int, val endY: Int,
    val discharge: Double, val width: Double
)

/** Locate reach crossings on the same world-space edge at both page resolutions. */
internal fun inlandRiverCrossings(address: LandscapeAddress, intervals: Int, halo: Int, channels: PlanetChannels): List<RiverCrossing> {
    val face = address.face
    val centre = address.centre
    val pageRadius = PLANET_RADIUS_KM * LANDSCAPE_TILE_SPAN
    val commonIntervals = REGIONAL_SIZE - 1
    fun project(point: Vector3): Pair<Double, Double> {
        val facing = point.dot(face.normal)
        if (facing <= 0.0) return Double.POSITIVE_INFINITY to Double.POSITIVE_INFINITY
        return (point.dot(face.uAxis) / facing - address.minU) / LANDSCAPE_TILE_SPAN to
            (point.dot(face.vAxis) / facing - address.minV) / LANDSCAPE_TILE_SPAN
    }
    fun inside(p: Pair<Double, Double>) = p.first in 0.0..1.0 && p.second in 0.0..1.0
    fun coordinate(value: Double) = halo + (value.coerceIn(0.0, 1.0) * commonIntervals).roundToInt() * intervals / commonIntervals

    return buildList {
        for (reach in channels.reaches) {
            if (reach.discharge < 500.0) continue
            val length = reach.tangent.length() * PLANET_RADIUS_KM
            if (reach.sourceLevel - reach.outletLevel > 0.012 * length ||
                (centre - reach.start).length() * PLANET_RADIUS_KM > length + pageRadius) continue
            val steps = ceil(length).toInt().coerceAtLeast(2)
            fun edge(from: Double, to: Double, wasInside: Boolean): Pair<Double, Double> {
                var left = from
                var right = to
                repeat(18) {
                    val mid = (left + right) * 0.5
                    if (inside(project(reach.pointAt(mid))) == wasInside) left = mid else right = mid
                }
                return project(reach.pointAt((left + right) * 0.5))
            }
            fun append(start: Pair<Double, Double>, end: Pair<Double, Double>) {
                val x = coordinate(start.first)
                val y = coordinate(start.second)
                val ex = coordinate(end.first)
                val ey = coordinate(end.second)
                if (maxOf(abs(x - ex), abs(y - ey)) >= 4) add(RiverCrossing(x, y, ex, ey, reach.discharge, reach.width))
            }
            val source = project(reach.start)
            var entry = source.takeIf(::inside)
            for (i in 1..steps) {
                val point = project(reach.pointAt(i.toDouble() / steps))
                if (inside(point) && entry == null) {
                    entry = edge((i - 1.0) / steps, i.toDouble() / steps, false)
                } else if (!inside(point) && entry != null) {
                    append(entry, edge((i - 1.0) / steps, i.toDouble() / steps, true))
                    entry = null
                }
                if (i == steps && entry != null) append(entry, point)
            }
        }
    }
}

/** Follow the lowest supported course through each coarse reach corridor. */
internal fun traceInlandRiver(
    size: Int, spacing: Double, bed: DoubleArray, crossing: RiverCrossing, checkCancelled: () -> Unit
): Pair<IntArray, DoubleArray>? {
    val dx = crossing.endX - crossing.startX
    val dy = crossing.endY - crossing.startY
    val majorX = abs(dx) >= abs(dy)
    val from = if (majorX) crossing.startX else crossing.startY
    val to = if (majorX) crossing.endX else crossing.endY
    val firstLateral = if (majorX) crossing.startY else crossing.startX
    val lastLateral = if (majorX) crossing.endY else crossing.endX
    val steps = abs(to - from)
    if (steps == 0) return null
    val direction = if (to > from) 1 else -1
    val radius = (3.4 / spacing).roundToInt().coerceAtLeast(2)
    val width = 2 * radius + 1
    val lanes = IntArray(steps + 1) { (firstLateral + (lastLateral - firstLateral) * it.toDouble() / steps).roundToInt() - radius }
    val water = DoubleArray((steps + 1) * width) { Double.POSITIVE_INFINITY }
    val cost = DoubleArray(water.size) { Double.POSITIVE_INFINITY }
    val receiver = IntArray(water.size) { -1 }
    val depth = 0.0012 + 0.005 * smoothRange(250.0, 9000.0, crossing.discharge)
    fun cell(step: Int, lateral: Int): Int {
        val position = from + direction * step
        return if (majorX) lateral * size + position else position * size + lateral
    }
    val outlet = cell(steps, lastLateral)
    if (bed[outlet] <= 0.0) return null
    water[steps * width + radius] = bed[outlet] + depth
    cost[steps * width + radius] = 0.0
    for (step in steps - 1 downTo 0) {
        checkCancelled()
        fun relax(lane: Int, next: Int, travelled: Double) {
            val lateral = lanes[step] + lane
            if (lateral !in 1 until size - 1) return
            val height = bed[cell(step, lateral)]
            if (height <= 0.0) return
            val node = step * width + lane
            val level = maxOf(water[next], height + depth)
            if (level - height > 0.014) return
            val deviation = (lane - radius).toDouble() / radius
            val pathCost = cost[next] + travelled * (1 + 0.65 * deviation * deviation) + 90.0 * (level - height - depth)
            if (level > water[node] || level == water[node] && pathCost >= cost[node]) return
            cost[node] = pathCost
            water[node] = level
            receiver[node] = next
        }
        for (lane in 0 until width) {
            val lateral = lanes[step] + lane
            for (shift in -1..1) {
                val nextLane = lateral + shift - lanes[step + 1]
                if (nextLane !in 0 until width) continue
                val next = (step + 1) * width + nextLane
                val travelled = (if (shift == 0) 1.0 else sqrt(2.0)) * spacing
                relax(lane, next, travelled)
            }
        }
        // Allow cross-valley motion on a slice when a bend lies perpendicular to the coarse reach.
        for (lane in 1 until width) relax(lane, step * width + lane - 1, spacing)
        for (lane in width - 2 downTo 0) relax(lane, step * width + lane + 1, spacing)
    }
    if (receiver[radius] < 0) return null
    val path = ArrayList<Int>(steps + 1)
    var node = radius
    while (node >= 0) {
        val step = node / width
        path += cell(step, lanes[step] + node % width)
        node = receiver[node]
    }
    val levels = DoubleArray(path.size)
    var downstream = bed[outlet] + depth
    for (i in path.indices.reversed()) {
        val height = bed[path[i]]
        downstream = maxOf(height + depth, downstream)
        if (downstream - height > 0.014) return null
        levels[i] = downstream
    }
    return path.toIntArray() to levels
}

internal fun paintInlandRiver(
    size: Int, spacing: Double, bed: DoubleArray, path: IntArray, level: DoubleArray, width: Double,
    coverage: FloatArray, depth: FloatArray, sediment: FloatArray
) {
    val halfWidth = width * 0.5
    val bankWidth = (width * 3.0).coerceIn(0.4, 1.3)
    val radius = ceil((halfWidth + bankWidth) / spacing).toInt()
    for (i in 0 until path.lastIndex) {
        val x = path[i] % size
        val y = path[i] / size
        val dx = path[i + 1] % size - x
        val dy = path[i + 1] / size - y
        val slope = (level[i] - level[i + 1]) / (hypot(dx.toDouble(), dy.toDouble()) * spacing)
        val retention = 0.65 * (1 - smoothRange(0.001, 0.015, slope))
        for (row in maxOf(0, y - radius)..minOf(size - 1, y + radius)) {
            for (column in maxOf(0, x - radius)..minOf(size - 1, x + radius)) {
                val fraction = (((column - x) * dx + (row - y) * dy).toDouble() / (dx * dx + dy * dy)).coerceIn(0.0, 1.0)
                val distance = hypot(column - x - fraction * dx, row - y - fraction * dy) * spacing
                val node = row * size + column
                val waterDepth = level[i] + (level[i + 1] - level[i]) * fraction - bed[node]
                if (waterDepth < 0.0 && distance - halfWidth < bankWidth) {
                    val bank = retention * (1 - smoothRange(0.0, bankWidth, distance - halfWidth)) *
                        (1 - smoothRange(0.001, 0.017, -waterDepth))
                    sediment[node] = maxOf(sediment[node], bank.toFloat())
                }
                val portion = (0.5 + (halfWidth - distance) / spacing).coerceIn(0.0, 1.0)
                if (portion <= 0.0) continue
                if (waterDepth !in 0.0002..0.014) continue
                coverage[node] = maxOf(coverage[node], portion.toFloat())
                depth[node] = maxOf(depth[node], waterDepth.toFloat())
            }
        }
    }
}
