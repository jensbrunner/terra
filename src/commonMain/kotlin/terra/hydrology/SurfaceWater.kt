package terra.hydrology

import terra.world.World
import terra.world.EquirectangularProjection
import terra.world.IcosphereSurface
import terra.world.PlanetScale
import kotlin.math.*

/** Fixed drainage graph, three slow stores: groundwater, channels and lakes.
 * Tile stores are depths; transfers and lake inventories use mean-cell-area volume units.
 * Only water reaching an ocean tile is returned as boundary export.
 */
internal class SurfaceWater(
    world: World, initialGroundwaterMm: Double = 0.0, initialLakeFraction: Double = 0.0
) {
    private val topology = HydrologyTopology(world)
    private val count = world.surface.tileCount
    private val tileArea = DoubleArray(count) { world.surface.areaFraction(it) * count }
    private val lakeIds = IntArray(count) { -1 }
    private val basins = topology.lakeCandidates.map { candidate ->
        Lake(candidate, topology.terrainElevation, tileArea, initialLakeFraction)
    }
    private val groundwater = DoubleArray(count) { if (topology.isLandTile(it)) initialGroundwaterMm else 0.0 }
    private val channels = DoubleArray(count)
    private val recharge = DoubleArray(count)
    private val runoff = DoubleArray(count)
    private val incoming = DoubleArray(count)
    private val lakeIncoming = DoubleArray(basins.size)
    private val discharge = DoubleArray(count)
    private val geography: SurfaceWaterGeography
    private var pendingSeconds = 0.0
    private var revision = 0L
    private var publishedRevision = -1L
    private var published: SurfaceWaterSnapshot? = null
    private val wet = BooleanArray(count)
    private val lakeLevel = DoubleArray(basins.size)

    init {
        for (lake in topology.lakeCandidates) for (tile in lake.tileIndices) lakeIds[tile] = lake.id
        geography = SurfaceWaterGeography(world.width, world.height,
            BooleanArray(count) { topology.isLandTile(it) }, topology.downstreamIndex,
            topology.upstreamLandTileCount, topology.upstreamLandFraction,
            BooleanArray(count) { topology.isVirtualSpillLink(it) }, lakeIds,
            IntArray(basins.size) { basins[it].bottomTile },
            DoubleArray(basins.size) { basins[it].candidate.spillElevation },
            world.surface)
        // Time-zero baseflow and channel inventories are funded by the initial
        // groundwater store, just as soil/lake inventories are initial conditions.
        for (tile in topology.processingOrder) {
            val flow = incoming[tile] + groundwater[tile] / (60 * 86400.0)
            if (lakeIds[tile] >= 0) continue
            discharge[tile] = flow
            if (!geography.land[tile]) continue
            channels[tile] = flow * 43200.0
            val downstream = topology.downstreamIndex[tile]
            if (downstream >= 0) incoming[downstream] += flow * tileArea[tile] / tileArea[downstream]
        }
        incoming.fill(0.0)
        refreshLakes()
    }

    val totalWaterMmTiles get() = basins.sumOf { it.water } + tileArea.indices.sumOf { tile ->
        tileArea[tile] * (groundwater[tile] + channels[tile] + recharge[tile] + runoff[tile])
    }
    fun groundwaterMmAt(tile: Int) = groundwater[tile] + recharge[tile]
    fun lakeWaterMmTiles(id: Int) = basins[id].water
    /** Adds volume measured in mm over one mean-area tile. */
    fun receive(tile: Int, drainage: Double, overflow: Double) {
        receiveDepth(tile, drainage / tileArea[tile], overflow / tileArea[tile])
    }
    fun receiveDepth(tile: Int, drainageMm: Double, overflowMm: Double) {
        recharge[tile] += drainageMm; runoff[tile] += overflowMm
    }
    /** Root-zone access transfers real local groundwater / bank storage, never a wetness source. */
    fun supplyRoots(tile: Int, demand: Double): Double {
        val ground = min(demand, groundwater[tile])
        groundwater[tile] -= ground
        val bank = if (topology.upstreamLandTileCount[tile] >= 12) min(demand - ground, channels[tile]) else 0.0
        channels[tile] -= bank
        return ground + bank
    }

    fun isLakeWet(tile: Int) = wet[tile]
    fun lakeDepthMetres(tile: Int) = if (wet[tile]) lakeLevel[lakeIds[tile]] - topology.terrainElevation[tile] else 0.0
    /** Adds a volume measured in mm over mean-area tiles. */
    fun receiveLakeRain(tile: Int, amount: Double) { basins[lakeIds[tile]].water += amount }
    fun receiveLakeRainDepth(tile: Int, amountMm: Double) {
        basins[lakeIds[tile]].water += amountMm * tileArea[tile]
    }
    fun evaporateLake(tile: Int, demand: Double): Double {
        val lake = basins[lakeIds[tile]]
        val amount = min(demand, lake.water)
        lake.water -= amount
        return amount
    }
    fun evaporateLakeDepth(tile: Int, demandMm: Double): Double {
        val lake = basins[lakeIds[tile]]
        val availableDepth = max(0.0, lake.level() - topology.terrainElevation[tile]) * MM_PER_ELEVATION
        val depth = min(demandMm, availableDepth)
        val volume = depth * tileArea[tile]
        lake.water -= volume
        return depth
    }

    fun advance(seconds: Double): Double {
        pendingSeconds += seconds
        if (pendingSeconds < 21600.0) return 0.0
        val dt = pendingSeconds
        pendingSeconds = 0.0
        incoming.fill(0.0); lakeIncoming.fill(0.0)
        // Exact dS/dt=I-S/tau. All tiles share these two recession constants;
        // compute their exponential responses once per routing interval.
        val groundX = dt / (60 * 86400.0)
        val channelX = dt / 43200.0
        val groundResponse = -expm1(-groundX)
        val channelResponse = -expm1(-channelX)
        var exported = 0.0
        for (tile in topology.processingOrder) {
            val nextGround = groundwater[tile] * (1 - groundResponse) + recharge[tile] * groundResponse / groundX
            val supply = groundwater[tile] + recharge[tile] - nextGround + runoff[tile] + incoming[tile]
            groundwater[tile] = nextGround
            recharge[tile] = 0.0; runoff[tile] = 0.0
            val lakeId = lakeIds[tile]
            var out: Double
            if (lakeId >= 0) {
                val lake = basins[lakeId]
                lakeIncoming[lakeId] += supply * tileArea[tile]
                if (tile != lake.candidate.exitTileIndex) { discharge[tile] = 0.0; continue }
                lake.water += lakeIncoming[lakeId]
                val outVolume = max(0.0, lake.water - lake.capacity)
                lake.water -= outVolume
                out = outVolume / tileArea[tile]
            } else if (!geography.land[tile]) {
                exported += supply * tileArea[tile]
                discharge[tile] = supply / dt
                continue
            } else {
                val total = channels[tile] + supply
                val next = channels[tile] * (1 - channelResponse) + supply * channelResponse / channelX
                out = max(0.0, total - next)
                channels[tile] = next
            }
            discharge[tile] = out / dt
            val downstream = topology.downstreamIndex[tile]
            if (downstream >= 0) incoming[downstream] += out * tileArea[tile] / tileArea[downstream]
            else channels[tile] += out // Explicit closed-world terminal, never an implicit ocean.
        }
        refreshLakes()
        revision++
        return exported
    }

    private fun refreshLakes() {
        for (lake in basins) {
            val level = lake.level()
            lakeLevel[lake.candidate.id] = level
            for (tile in lake.candidate.tileIndices) wet[tile] = topology.terrainElevation[tile] < level
        }
    }

    fun remap(previous: SurfaceWater) {
        for (tile in 0 until count) if (geography.land[tile]) {
            groundwater[tile] = previous.groundwater[tile]
            recharge[tile] = previous.recharge[tile]
            runoff[tile] += previous.runoff[tile]
            if (lakeIds[tile] < 0) channels[tile] = previous.channels[tile]
            else runoff[tile] += previous.channels[tile]
        }
        // Reinject the old basin's water locally and route it over the new relief.
        // Flooded footprints exchange their former land water with the ocean.
        for (lake in previous.basins) {
            if (lake.water <= 0) continue
            val level = lake.level()
            var remaining = lake.water
            for (tile in lake.candidate.tileIndices) {
                val volume = min(remaining, max(0.0, level - previous.topology.terrainElevation[tile]) *
                    tileArea[tile] * MM_PER_ELEVATION)
                if (geography.land[tile]) runoff[tile] += volume / tileArea[tile]
                remaining -= volume
            }
            val outlet = lake.candidate.exitTileIndex
            if (geography.land[outlet]) runoff[outlet] += remaining / tileArea[outlet]
        }
    }

    fun checkpoint() = DrainageState(
        groundwater.copyOf(), channels.copyOf(), recharge.copyOf(), runoff.copyOf(),
        discharge.copyOf(), DoubleArray(basins.size) { basins[it].water }, pendingSeconds
    )

    fun restore(state: DrainageState) {
        require(state.lakes.size == basins.size) { "Saved drainage does not match the terrain." }
        state.groundwater.copyInto(groundwater)
        state.channels.copyInto(channels)
        state.recharge.copyInto(recharge)
        state.runoff.copyInto(runoff)
        state.discharge.copyInto(discharge)
        for (i in basins.indices) basins[i].water = state.lakes[i]
        pendingSeconds = state.pendingSeconds
        refreshLakes()
        revision++
    }

    fun snapshot(): SurfaceWaterSnapshot {
        if (published == null || revision != publishedRevision) {
            published = SurfaceWaterSnapshot(geography, wet.copyOf(), discharge.copyOf(), lakeLevel.copyOf(), revision)
            publishedRevision = revision
        }
        return published!!
    }

    /** Sorted hypsometry gives a finite volume/level relation in O(log n). */
    private class Lake(
        val candidate: LakeCandidate,
        elevation: DoubleArray,
        tileArea: DoubleArray,
        initialFraction: Double
    ) {
        private val sortedTiles = candidate.tileIndices.sortedBy { elevation[it] }.toIntArray()
        val bottomTile get() = sortedTiles.first()
        private val heights = DoubleArray(sortedTiles.size) { elevation[sortedTiles[it]] }
        private val areas = DoubleArray(sortedTiles.size) { tileArea[sortedTiles[it]] }
        private val prefix = DoubleArray(heights.size + 1)
        private val areaPrefix = DoubleArray(heights.size + 1)
        private val threshold = DoubleArray(heights.size)
        val capacity: Double
        var water: Double
        init {
            for (i in heights.indices) {
                prefix[i + 1] = prefix[i] + heights[i] * areas[i]
                areaPrefix[i + 1] = areaPrefix[i] + areas[i]
                threshold[i] = (heights[i] * areaPrefix[i] - prefix[i]) * MM_PER_ELEVATION
            }
            capacity = heights.indices.sumOf {
                max(0.0, candidate.spillElevation - heights[it]) * areas[it]
            } * MM_PER_ELEVATION
            water = if (capacity.isFinite()) capacity * initialFraction else 0.0
        }
        fun level(): Double {
            if (water <= 0) return heights[0]
            var low = 0; var high = heights.size
            while (low + 1 < high) {
                val mid = (low + high) / 2
                if (threshold[mid] <= water) low = mid else high = mid
            }
            val flooded = low + 1
            return min(candidate.spillElevation,
                (water / MM_PER_ELEVATION + prefix[flooded]) / areaPrefix[flooded])
        }
    }
    private companion object { const val MM_PER_ELEVATION = 1000.0 }
}

internal data class DrainageState(
    val groundwater: DoubleArray, val channels: DoubleArray, val recharge: DoubleArray, val runoff: DoubleArray,
    val discharge: DoubleArray, val lakes: DoubleArray, val pendingSeconds: Double
)

internal class SurfaceWaterGeography(
    val width: Int, val height: Int, val land: BooleanArray, val downstream: IntArray,
    val upstream: IntArray, val upstreamLandFraction: DoubleArray, val virtualSpill: BooleanArray, val lakeIds: IntArray,
    val lakeBottomTiles: IntArray, val lakeSpillLevels: DoubleArray,
    val surface: IcosphereSurface
)
{
    val projection = EquirectangularProjection(surface, width, height)
}

class SurfaceWaterSnapshot internal constructor(
    private val geography: SurfaceWaterGeography, private val wet: BooleanArray,
    private val discharge: DoubleArray, private val lakeLevels: DoubleArray, val revision: Long
) {
    val width get() = geography.width
    val height get() = geography.height
    private fun index(x: Int, y: Int) = geography.projection.tileAtPixel(x, y)
    internal val tileCount get() = geography.land.size
    internal fun isLandSurfaceTile(tile: Int) = geography.land[tile]
    internal fun downstreamSurfaceTile(tile: Int) = geography.downstream[tile]
    internal fun isVirtualSpillSurfaceTile(tile: Int) = geography.virtualSpill[tile]
    internal fun isLakeSurfaceTileWet(tile: Int) = wet[tile]
    internal fun isLakeSurfaceTileCandidate(tile: Int) = geography.lakeIds[tile] >= 0
    internal fun lakeIdAtSurfaceTile(tile: Int) = geography.lakeIds[tile]
    internal val lakeCount get() = lakeLevels.size
    internal fun lakeLevelMetres(id: Int) = lakeLevels[id]
    internal fun lakeBottomTile(id: Int) = geography.lakeBottomTiles[id]
    internal fun lakeSpillMetres(id: Int) = geography.lakeSpillLevels[id]
    internal fun lakeLevelMetresAtSurfaceTile(tile: Int) = lakeLevels.getOrNull(geography.lakeIds[tile])
    internal fun upstreamLandSurfaceTileCount(tile: Int) = geography.upstream[tile]
    internal fun dischargeSurfaceTileMmTilesPerDay(tile: Int) = discharge[tile] * 86400.0
    fun contributingAreaSquareKilometres(tile: Int) =
        geography.upstreamLandFraction[tile] * PlanetScale.SURFACE_SQUARE_METRES / 1e6
    fun dischargeCubicMetresPerSecond(tile: Int) =
        discharge[tile] * geography.surface.areaFraction(tile) * PlanetScale.SURFACE_SQUARE_METRES / 1000
    internal fun isStreamSurfaceTile(tile: Int) = isLandSurfaceTile(tile) &&
        upstreamLandSurfaceTileCount(tile) >= 12 && dischargeSurfaceTileMmTilesPerDay(tile) > 0.01
    fun isLandTile(x: Int, y: Int) = geography.land[index(x, y)]
    fun downstreamTileIndex(x: Int, y: Int) = geography.downstream[index(x, y)]
    fun upstreamLandTileCount(x: Int, y: Int) = geography.upstream[index(x, y)]
    fun isVirtualSpillLink(x: Int, y: Int) = geography.virtualSpill[index(x, y)]
    fun isLakeTileWet(x: Int, y: Int) = wet[index(x, y)]
    fun lakeIdAt(x: Int, y: Int) = geography.lakeIds[index(x, y)]
    fun isLakeCandidateTile(x: Int, y: Int) = lakeIdAt(x, y) >= 0
    fun dischargeMmTilesPerDay(x: Int, y: Int) = discharge[index(x, y)] * 86400.0
    fun isStreamTile(x: Int, y: Int) = isLandTile(x, y) && upstreamLandTileCount(x, y) >= 12 && dischargeMmTilesPerDay(x, y) > 0.01
}
