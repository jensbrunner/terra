package terra.hydrology

import terra.IntHeap
import terra.world.wrapIndex
import kotlin.math.max

/** Finds a drainage outlet for each tile on a wrapped map, including through depressions. */
internal class DrainageFlood(private val width: Int, private val height: Int) {
    private val count = width * height
    val downstream = IntArray(count)
    val filledElevation = DoubleArray(count)
    val downstreamFirst = IntArray(count)
    private val visited = BooleanArray(count)
    private val frontier = IntHeap(count) { a, b ->
        val order = filledElevation[a].compareTo(filledElevation[b])
        order < 0 || (order == 0 && a < b)
    }

    fun build(ocean: BooleanArray, elevationAt: (Int) -> Double): Int {
        visited.fill(false)
        downstream.fill(-1)
        val closedRoot = if (ocean.any { it }) -1 else downstream.indices.minBy(elevationAt)
        var end = 0
        for (tile in downstream.indices) if (ocean[tile] || tile == closedRoot) {
            visited[tile] = true
            filledElevation[tile] = elevationAt(tile)
            // Interior ocean cells are already outlets. Only the coast can extend into the watershed.
            if (tile == closedRoot || onCoast(tile, ocean)) frontier.add(tile)
            else downstreamFirst[end++] = tile
        }
        while (frontier.isNotEmpty()) {
            val tile = frontier.removeMin()
            downstreamFirst[end++] = tile
            val x = tile % width
            val y = tile / width
            for (dy in -1..1) for (dx in -1..1) {
                if (dx == 0 && dy == 0) continue
                val neighbor = wrapIndex(y + dy, height) * width + (x + dx + width) % width
                if (visited[neighbor]) continue
                visited[neighbor] = true
                filledElevation[neighbor] = max(elevationAt(neighbor), filledElevation[tile])
                downstream[neighbor] = tile
                frontier.add(neighbor)
            }
        }
        check(end == count) { "Ocean or closed basin must reach every tile" }
        followSlopes()
        return closedRoot
    }

    private fun followSlopes() {
        for (tile in downstream.indices) {
            if (downstream[tile] < 0) continue
            val elevation = filledElevation[tile]
            val x = tile % width
            val y = tile / width
            var steepest = 0.0
            var outlet = downstream[tile]
            for (dy in -1..1) for (dx in -1..1) {
                if (dx == 0 && dy == 0) continue
                val neighbor = wrapIndex(y + dy, height) * width + (x + dx + width) % width
                val drop = elevation - filledElevation[neighbor]
                val slope = if (dx != 0 && dy != 0) drop * 0.7071067811865476 else drop
                if (slope > steepest) {
                    steepest = slope
                    outlet = neighbor
                }
            }
            // A flat or filled depression keeps its flood route to avoid cycles.
            downstream[tile] = outlet
        }
    }

    private fun onCoast(tile: Int, ocean: BooleanArray): Boolean {
        val x = tile % width
        val y = tile / width
        for (dy in -1..1) {
            val row = wrapIndex(y + dy, height) * width
            for (dx in -1..1) if (!ocean[row + (x + dx + width) % width]) return true
        }
        return false
    }
}
