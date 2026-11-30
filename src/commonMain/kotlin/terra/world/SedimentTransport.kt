package terra.world

import terra.hydrology.DrainageFlood
import kotlin.math.max
import kotlin.math.min

// Part of the deposit's thickness is offset by subsidence under its own load.
internal const val SEDIMENT_SURFACE_FRACTION = 0.5f
internal const val MOBILE_SEDIMENT_LIMIT = 1000f

// Thick deposits subside under their own load, so the exposed relief grows more slowly than burial.
internal fun sedimentaryRelief(thickness: Float) = 950f * thickness / (3200f + thickness)

/** Routes loose material down the terrain and lets it settle in lowlands and on the seafloor. */
internal class SedimentTransport(
    private val surfaceGrid: SphericalSurface,
    planetRadius: Double
) {
    private val change = FloatArray(surfaceGrid.tileCount)
    private val catchment = IntArray(change.size)
    private val drainage = DrainageFlood(surfaceGrid)
    private val neighbors = IntArray(8)
    private val weights = FloatArray(8)
    private val adjacent = IntArray(surfaceGrid.tileCount * SurfaceDirection.entries.size) { slot ->
        surfaceGrid.neighbor(slot / SurfaceDirection.entries.size, SurfaceDirection.entries[slot % SurfaceDirection.entries.size])
    }
    private val tileArea = DoubleArray(surfaceGrid.tileCount) { surfaceGrid.areaFraction(it) }
    private val inverseDistance = FloatArray(adjacent.size) { slot ->
        val tile = slot / SurfaceDirection.entries.size
        1f / (surfaceGrid.distanceRadians(tile, adjacent[slot]) * planetRadius).toFloat()
    }

    fun route(surface: FloatArray, sediment: FloatArray, rock: FloatArray, seaLevel: Float, burial: FloatArray,
        ocean: BooleanArray) {
        burial.fill(0f)
        routeRivers(surface, sediment, seaLevel, ocean)
        settleChanges(surface, sediment, rock, burial)
        repeat(4) {
            change.fill(0f)
            for (tile in sediment.indices) {
                val supply = sediment[tile]
                if (supply <= 0f) continue
                val edge = tile * SurfaceDirection.entries.size
                for (direction in neighbors.indices) neighbors[direction] = adjacent[edge + direction]

                var total = 0f
                var steepest = 0f
                for (direction in neighbors.indices) {
                    val slope = max(0f, (surface[tile] - surface[neighbors[direction]]) * inverseDistance[edge + direction])
                    weights[direction] = slope * slope
                    total += weights[direction]
                    steepest = max(steepest, slope)
                }
                if (total <= 0f) continue
                val mobility = if (surface[tile] >= seaLevel) 0.0018f else 0.00028f
                val outgoing = supply * (steepest * mobility).coerceAtMost(0.66f)
                for (direction in neighbors.indices) {
                    if (weights[direction] <= 0f) continue
                    val neighbor = neighbors[direction]
                    // Keep simultaneous inflows from overshooting a receiving tile's source slopes.
                    val capacity = (surface[tile] - surface[neighbor]) / (8 * SEDIMENT_SURFACE_FRACTION)
                    val volume = min(outgoing * tileArea[tile] * weights[direction] / total,
                        capacity * tileArea[neighbor])
                    change[tile] -= (volume / tileArea[tile]).toFloat()
                    change[neighbor] += (volume / tileArea[neighbor]).toFloat()
                }
            }
            settleChanges(surface, sediment, rock, burial)
        }
    }

    private fun routeRivers(surface: FloatArray, sediment: FloatArray, seaLevel: Float, ocean: BooleanArray) {
        drainage.build(ocean) { surface[it].toDouble() }
        change.fill(0f)
        for (tile in surface.indices) catchment[tile] = if (surface[tile] >= seaLevel) 1 else 0
        for (index in drainage.downstreamFirst.indices.reversed()) {
            val tile = drainage.downstreamFirst[index]
            val next = drainage.downstream[tile]
            if (next < 0) continue
            catchment[next] += catchment[tile]
            val fall = surface[tile] - surface[next]
            // Dry channels carry load in one pass. Below-waterline floors and uphill spill links retain it.
            if (catchment[tile] < 8 || surface[tile] < seaLevel || fall <= 0f) continue
            val capacity = fall / (2 * SEDIMENT_SURFACE_FRACTION)
            val transfer = min(sediment[tile] + change[tile], capacity)
            change[tile] -= transfer
            change[next] += (transfer * tileArea[tile] / tileArea[next]).toFloat()
        }
    }

    private fun settleChanges(surface: FloatArray, sediment: FloatArray, rock: FloatArray, burial: FloatArray) {
        for (tile in sediment.indices) {
            val total = sediment[tile] + change[tile]
            val mobile = min(total, MOBILE_SEDIMENT_LIMIT)
            val newlyBuried = total - mobile
            surface[tile] += (mobile - sediment[tile]) * SEDIMENT_SURFACE_FRACTION
            if (newlyBuried > 0f) {
                val thickness = rock[tile] + burial[tile]
                surface[tile] += sedimentaryRelief(thickness + newlyBuried) - sedimentaryRelief(thickness)
                burial[tile] += newlyBuried
            }
            sediment[tile] = mobile
        }
    }
}
