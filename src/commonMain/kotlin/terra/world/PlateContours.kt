package terra.world

import kotlin.math.roundToInt

private class ContourVertex {
    var degree = 0
    var offsetX = 0.0
    var offsetY = 0.0
    var sumX = 0.0
    var sumY = 0.0
}

/** Trace boundaries between tile centers so diagonal contacts do not render as staircases. */
internal fun plateContours(topology: PlateTopology, east: ByteArray, south: ByteArray): List<PlateLine> {
    val width = topology.width
    val lines = ArrayList<PlateLine>()
    val crossing = IntArray(4)
    val kinds = ByteArray(4)
    val dx = doubleArrayOf(0.0, 0.5, 0.0, -0.5)
    val dy = doubleArrayOf(-0.5, 0.0, 0.5, 0.0)
    for (i in east.indices) {
        kinds[0] = east[i]
        kinds[1] = south[topology.east[i]]
        kinds[2] = east[topology.south[i]]
        kinds[3] = south[i]
        var size = 0
        for (j in kinds.indices) if (kinds[j] != 0.toByte()) crossing[size++] = j
        if (size == 0) continue
        val x = i % width + 1.0
        val y = i / width + 1.0
        if (size == 2) {
            val a = crossing[0]
            val b = crossing[1]
            val x1 = x + dx[a]
            val y1 = y + dy[a]
            val x2 = x + dx[b]
            val y2 = y + dy[b]
            if (kinds[a] == kinds[b]) {
                lines += PlateLine(x1, y1, x2, y2, PlateBoundary.entries[kinds[a].toInt()])
            } else {
                val mx = (x1 + x2) * 0.5
                val my = (y1 + y2) * 0.5
                lines += PlateLine(x1, y1, mx, my, PlateBoundary.entries[kinds[a].toInt()])
                lines += PlateLine(mx, my, x2, y2, PlateBoundary.entries[kinds[b].toInt()])
            }
        } else {
            for (j in 0 until size) {
                val at = crossing[j]
                lines += PlateLine(x + dx[at], y + dy[at], x, y, PlateBoundary.entries[kinds[at].toInt()])
            }
        }
    }
    if (width < 3 || topology.height < 3 || lines.isEmpty()) return lines

    val vertices = HashMap<Int, ContourVertex>()
    fun vertex(x: Double, y: Double): ContourVertex {
        val index = worldIndex((x * 4).roundToInt(), (y * 4).roundToInt(), width * 4, topology.height * 4)
        return vertices.getOrPut(index) { ContourVertex() }
    }
    val starts = Array(lines.size) { vertex(lines[it].x1, lines[it].y1) }
    val ends = Array(lines.size) { vertex(lines[it].x2, lines[it].y2) }
    for (i in lines.indices) {
        starts[i].degree++
        ends[i].degree++
    }

    // Round the contour within its grid cells. Junctions and rift tips stay fixed.
    // Wrapped endpoints share the same displacement, so seams remain connected.
    repeat(2) {
        for (i in lines.indices) {
            val line = lines[i]
            val first = starts[i]
            val second = ends[i]
            val dx = line.x2 - line.x1 + second.offsetX - first.offsetX
            val dy = line.y2 - line.y1 + second.offsetY - first.offsetY
            first.sumX += dx
            first.sumY += dy
            second.sumX -= dx
            second.sumY -= dy
        }
        for (v in vertices.values) {
            if (v.degree == 2) {
                v.offsetX = (v.offsetX + 0.25 * v.sumX).coerceIn(-0.25, 0.25)
                v.offsetY = (v.offsetY + 0.25 * v.sumY).coerceIn(-0.25, 0.25)
            }
            v.sumX = 0.0
            v.sumY = 0.0
        }
    }
    return lines.mapIndexed { i, line ->
        PlateLine(line.x1 + starts[i].offsetX, line.y1 + starts[i].offsetY,
            line.x2 + ends[i].offsetX, line.y2 + ends[i].offsetY, line.kind)
    }
}
