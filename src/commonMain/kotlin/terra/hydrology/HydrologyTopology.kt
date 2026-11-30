package terra.hydrology

import terra.world.Terrain
import terra.world.World
import terra.world.SphericalSurface
import terra.world.SurfaceDirection
import kotlin.math.max

/** Immutable D8 drainage geography on the cubed-sphere tile graph. */
internal class HydrologyTopology(
    elevation: DoubleArray,
    ocean: BooleanArray,
    inheritedWater: BooleanArray? = null,
    private val surface: SphericalSurface
) {
    constructor(world: World) : this(
        DoubleArray(world.surface.tileCount) { world.cellAtSurfaceTile(it).elevation },
        BooleanArray(world.surface.tileCount) { world.cellAtSurfaceTile(it).terrain == Terrain.OCEAN },
        BooleanArray(world.surface.tileCount) { world.inlandWaterDepthMm(it) > 0.0 }, world.surface)
    private val count = surface.tileCount
    /** Original immutable terrain elevation in cubed-sphere tile order. */
    val terrainElevation = elevation.copyOf()

    /** Downstream tile index, or -1 for ocean or the explicit closed-world terminal basin. */
    val downstreamIndex: IntArray

    /** Priority-Flood filled elevation used to identify spill levels; world elevations stay unchanged. */
    val filledElevation: DoubleArray

    /** Count of land tiles whose downstream paths pass through each tile, including itself if land. */
    val upstreamLandTileCount = IntArray(count)

    /** Upstream-first order; every linked downstream tile occurs later in this array. */
    val processingOrder: IntArray

    /** Meaningful potential depressions; no water is stored or rendered by this topology. */
    val lakeCandidates: List<LakeCandidate>
    private val oceanByTile = ocean.copyOf()

    init {
        require(elevation.size == count && ocean.size == count && elevation.all { it.isFinite() })
        val flood = DrainageFlood(surface)
        val closedRoot = flood.build(oceanByTile, terrainElevation::get)
        downstreamIndex = flood.downstream
        filledElevation = flood.filledElevation

        lakeCandidates = if (closedRoot < 0) findLakeCandidates(terrainElevation, inheritedWater) else listOf(
            // All-land fallback: one nonspilling basin whose wet footprint grows
            // from the global minimum. Its storage is finite; capacity is unbounded.
            LakeCandidate(0, IntArray(count) { it }, Double.POSITIVE_INFINITY, closedRoot)
        )
        processingOrder = buildProcessingOrder()
        buildUpstreamLandArea()
    }

    fun isLandTile(tileIndex: Int): Boolean = !oceanByTile[tileIndex]

    /** True when this routing edge climbs original terrain to follow a depression spill route. */
    fun isVirtualSpillLink(tileIndex: Int): Boolean {
        val downstream = downstreamIndex[tileIndex]
        return downstream >= 0 && terrainElevation[downstream] > terrainElevation[tileIndex]
    }

    private fun buildUpstreamLandArea() {
        for (tile in 0 until count) upstreamLandTileCount[tile] = if (oceanByTile[tile]) 0 else 1
        for (tile in processingOrder) {
            val downstream = downstreamIndex[tile]
            if (downstream >= 0) {
                upstreamLandTileCount[downstream] += upstreamLandTileCount[tile]
            }
        }
    }

    private fun findLakeCandidates(elevation: DoubleArray, inheritedWater: BooleanArray?): List<LakeCandidate> {
        val grouped = IntArray(count) { -1 }
        val queue = IntArray(count)
        val distances = IntArray(count)
        val basinOwner = IntArray(count) { -1 }
        val downstreamPath = IntArray(count)
        val pathGroup = IntArray(count) { -1 }
        val pathReachesGroup = BooleanArray(count)
        val candidates = ArrayList<LakeCandidate>()
        var group = 0

        fun drainsBackInto(start: Int, targetGroup: Int): Boolean {
            var cursor = start
            var pathSize = 0
            var reachesGroup = false
            while (cursor >= 0 && pathSize < count) {
                if (grouped[cursor] == targetGroup) {
                    reachesGroup = true
                    break
                }
                if (pathGroup[cursor] == targetGroup) {
                    reachesGroup = pathReachesGroup[cursor]
                    break
                }
                downstreamPath[pathSize++] = cursor
                cursor = downstreamIndex[cursor]
            }
            // Match the old bounded walk: exhausting the tile count is treated as a loop.
            if (pathSize == count) reachesGroup = true
            for (i in 0 until pathSize) {
                val tile = downstreamPath[i]
                pathGroup[tile] = targetGroup
                pathReachesGroup[tile] = reachesGroup
            }
            return reachesGroup
        }

        for (start in 0 until count) {
            if (filledElevation[start] <= elevation[start] || grouped[start] >= 0) continue
            val spillLevel = filledElevation[start]
            var head = 0
            var tail = 0
            queue[tail++] = start
            grouped[start] = group
            var maximumDepth = 0.0
            var holdsWater = false
            while (head < tail) {
                val current = queue[head++]
                maximumDepth = max(maximumDepth, spillLevel - elevation[current])
                if (inheritedWater?.get(current) == true) holdsWater = true
                for (direction in SurfaceDirection.entries) {
                    val next = surface.neighbor(current, direction)
                    if (grouped[next] >= 0 || filledElevation[next] != spillLevel ||
                        filledElevation[next] <= elevation[next]
                    ) continue
                    grouped[next] = group
                    queue[tail++] = next
                }
            }

            if (holdsWater || tail >= MIN_LAKE_BASIN_TILES && maximumDepth >= MIN_LAKE_DEPRESSION_DEPTH) {
                val basinTiles = IntArray(tail) { queue[it] }
                basinTiles.sort()
                var exitTile = -1
                var exitDownstream = -1
                var exitSaddle = Double.POSITIVE_INFINITY
                for (tile in basinTiles) {
                    for (direction in SurfaceDirection.entries) {
                        val next = surface.neighbor(tile, direction)
                        if (grouped[next] == group) continue
                        if (drainsBackInto(next, group)) continue
                        val saddle = max(elevation[tile], elevation[next])
                        if (saddle < exitSaddle ||
                            (saddle == exitSaddle && (exitTile < 0 || tile < exitTile ||
                                (tile == exitTile && next < exitDownstream)))
                        ) {
                            exitTile = tile
                            exitDownstream = next
                            exitSaddle = saddle
                        }
                    }
                }

                if (exitTile >= 0) {
                    buildSubBasins(
                        tiles = basinTiles,
                        grouped = grouped,
                        group = group,
                        elevation = elevation,
                        externalExitTile = exitTile,
                        externalDownstreamTile = exitDownstream,
                        externalSpillElevation = exitSaddle,
                        inheritedWater = inheritedWater,
                        basinOwner = basinOwner,
                        distances = distances,
                        queue = queue,
                        candidates = candidates
                    )
                }
            }
            group++
        }
        return candidates
    }

    private data class Saddle(val from: Int, val to: Int, val tile: Int, val neighbor: Int, val height: Double)

    /** Keep local basins separate, connecting them by a minimum spanning tree of saddles. */
    private fun buildSubBasins(
        tiles: IntArray, grouped: IntArray, group: Int, elevation: DoubleArray,
        externalExitTile: Int, externalDownstreamTile: Int, externalSpillElevation: Double,
        inheritedWater: BooleanArray?, basinOwner: IntArray, distances: IntArray, queue: IntArray,
        candidates: MutableList<LakeCandidate>
    ) {
        val basins = mutableListOf<MutableList<Int>>()
        // A connected inherited lake shares a water level across any submerged saddles.
        for (tile in tiles) {
            if (inheritedWater?.get(tile) != true || basinOwner[tile] >= 0) continue
            val owner = basins.size
            val members = mutableListOf(tile)
            basins.add(members)
            basinOwner[tile] = owner
            var head = 0
            while (head < members.size) {
                neighbors(members[head++]) { next ->
                    if (grouped[next] == group && basinOwner[next] < 0 && inheritedWater[next]) {
                        basinOwner[next] = owner
                        members.add(next)
                    }
                }
            }
        }
        for (tile in tiles.sortedWith(compareBy<Int> { elevation[it] }.thenBy { it })) {
            if (basinOwner[tile] >= 0) continue
            var lower = -1
            neighbors(tile) { next ->
                if (grouped[next] == group && (elevation[next] < elevation[tile] ||
                        elevation[next] == elevation[tile] && next < tile) &&
                    (lower < 0 || elevation[next] < elevation[lower] || elevation[next] == elevation[lower] && next < lower)) lower = next
            }
            if (lower < 0) basins.add(mutableListOf())
            val owner = if (lower < 0) basins.lastIndex else basinOwner[lower]
            basinOwner[tile] = owner
            basins[owner].add(tile)
        }
        val edges = mutableListOf<Saddle>()
        for (tile in tiles) neighbors(tile) { next ->
            if (next > tile && grouped[next] == group && basinOwner[tile] != basinOwner[next])
                edges.add(Saddle(basinOwner[tile], basinOwner[next], tile, next, max(elevation[tile], elevation[next])))
        }
        edges.sortWith(compareBy<Saddle> { it.height }.thenBy { minOf(it.from, it.to) }
            .thenBy { maxOf(it.from, it.to) }.thenBy { it.tile }.thenBy { it.neighbor })
        val sets = IntArray(basins.size) { it }
        fun root(start: Int): Int {
            var i = start
            while (sets[i] != i) { sets[i] = sets[sets[i]]; i = sets[i] }
            return i
        }
        val tree = Array(basins.size) { mutableListOf<Saddle>() }
        for (edge in edges) {
            val a = root(edge.from); val b = root(edge.to)
            if (a == b) continue
            sets[a] = b
            tree[edge.from].add(edge); tree[edge.to].add(edge)
        }
        val rootBasin = basinOwner[externalExitTile]
        val exits = IntArray(basins.size) { -1 }
        val downstream = IntArray(basins.size)
        val spill = DoubleArray(basins.size)
        exits[rootBasin] = externalExitTile
        downstream[rootBasin] = externalDownstreamTile
        spill[rootBasin] = externalSpillElevation
        val ready = ArrayDeque<Int>()
        ready.add(rootBasin)
        while (ready.isNotEmpty()) {
            val basin = ready.removeFirst()
            for (edge in tree[basin]) {
                val child = if (edge.from == basin) edge.to else edge.from
                if (exits[child] >= 0) continue
                exits[child] = if (child == edge.from) edge.tile else edge.neighbor
                downstream[child] = if (child == edge.from) edge.neighbor else edge.tile
                spill[child] = edge.height
                ready.add(child)
            }
        }
        for ((basin, members) in basins.withIndex()) {
            val exit = exits[basin]
            check(exit >= 0) { "Depression catchments must connect by saddle edges" }
            for (tile in members) distances[tile] = -1
            var head = 0; var tail = 0
            queue[tail++] = exit
            distances[exit] = 0
            while (head < tail) {
                val current = queue[head++]
                neighbors(current) { next ->
                    if (grouped[next] == group && basinOwner[next] == basin && distances[next] < 0) {
                        distances[next] = distances[current] + 1
                        downstreamIndex[next] = current
                        queue[tail++] = next
                    }
                }
            }
            downstreamIndex[exit] = downstream[basin]
            if (members.any { inheritedWater?.get(it) == true } ||
                (members.size >= MIN_LAKE_BASIN_TILES && spill[basin] - members.minOf { elevation[it] } >= MIN_LAKE_DEPRESSION_DEPTH))
                candidates.add(LakeCandidate(candidates.size, members.toIntArray(), spill[basin], exit))
        }
    }

    private inline fun neighbors(tile: Int, visit: (Int) -> Unit) {
        for (direction in SurfaceDirection.entries) {
            val next = surface.neighbor(tile, direction)
            if (next != tile) visit(next)
        }
    }

    private fun buildProcessingOrder(): IntArray {
        val downstreamIncomingCount = IntArray(count)
        for (tile in 0 until count) {
            val downstream = downstreamIndex[tile]
            if (downstream >= 0) downstreamIncomingCount[downstream]++
        }
        val ready = ArrayDeque<Int>()
        for (tile in 0 until count) if (downstreamIncomingCount[tile] == 0) ready.add(tile)

        val order = IntArray(count)
        var orderSize = 0
        while (ready.isNotEmpty()) {
            val tile = ready.removeFirst()
            order[orderSize++] = tile
            val downstream = downstreamIndex[tile]
            if (downstream >= 0) {
                downstreamIncomingCount[downstream]--
                if (downstreamIncomingCount[downstream] == 0) ready.add(downstream)
            }
        }
        check(orderSize == count) { "Drainage graph must be acyclic" }
        return order
    }

    companion object {
        /** Game-scale filtering policy for excluding tiny numerical terrain pits. */
        const val MIN_LAKE_BASIN_TILES = 4
        const val MIN_LAKE_DEPRESSION_DEPTH = 0.015
    }
}

/** Potential inland basin metadata; these tiles are not assumed to contain water. */
internal data class LakeCandidate(
    val id: Int,
    val tileIndices: IntArray,
    val spillElevation: Double,
    val exitTileIndex: Int
)
