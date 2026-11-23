package terra.world

import kotlin.math.abs
import kotlin.math.sqrt

internal class TerrainWeathering(private val world: World, private val localRelief: DoubleArray, private val topology: PlateTopology) {
    private val width = world.width
    private val height = world.height
    private val count = width * height
    private val east = topology.east
    private val west = topology.west
    private val south = topology.south
    private val north = topology.north
    private val changes = DoubleArray(count)
    private val wavePotential = DoubleArray(count)
    private val waveDestination = IntArray(count)
    private val waveIncoming = DoubleArray(count)
    private val riverDownstream = IntArray(count)
    private val feeders = IntArray(count)
    private val runoff = DoubleArray(count)
    private val riverQueue = IntArray(count)

    fun apply(elevation: DoubleArray, myr: Double, rain: DoubleArray) {
        val strength = world.settings.erosionStrength
        if (strength == 0.0) return
        changes.fill(0.0)
        transportByWaves(elevation, strength * myr)
        erodeRivers(elevation, rain, strength * myr)
        for (i in 0 until count) {
            val h = elevation[i]
            if (h <= world.seaLevel) {
                // Spread sediment into lower seabed nearby, softening narrow scars from fresh crust.
                topology.neighbors(i) { j ->
                    if (elevation[j] < h) {
                        val sediment = (h - elevation[j]) * strength * myr * 0.025
                        changes[i] -= sediment
                        changes[j] += sediment
                    }
                }
            }
        }
        for (i in 0 until count) elevation[i] += changes[i]
    }

    private fun erodeRivers(elevation: DoubleArray, rain: DoubleArray, strength: Double) {
        riverDownstream.fill(-1)
        feeders.fill(0)
        for (i in 0 until count) {
            runoff[i] = 0.0
            val height = elevation[i]
            if (height <= world.seaLevel) continue
            runoff[i] = rain[i].coerceAtLeast(0.0) / 1000
            var slope = 0.0
            fun route(tile: Int, distanceFactor: Double) {
                val candidate = (height - elevation[tile]) * distanceFactor
                if (candidate > slope) {
                    slope = candidate
                    riverDownstream[i] = tile
                }
            }
            topology.neighbors(i) { route(it, 1.0) }
            route(west[north[i]], 0.7071)
            route(east[north[i]], 0.7071)
            route(west[south[i]], 0.7071)
            route(east[south[i]], 0.7071)
            val next = riverDownstream[i]
            if (next >= 0) feeders[next]++
        }

        // Work upstream to downstream so dry valleys can receive rain from tributaries.
        var head = 0
        var tail = 0
        for (i in 0 until count) if (feeders[i] == 0 && elevation[i] > world.seaLevel) riverQueue[tail++] = i
        while (head < tail) {
            val i = riverQueue[head++]
            val next = riverDownstream[i]
            if (next < 0) continue
            val water = (0.65 * rain[i].coerceAtLeast(0.0) / 1000 + 0.35 * sqrt(runoff[i])).coerceAtMost(2.0)
            val sediment = (elevation[i] - elevation[next]) * 0.025 * strength * water
            changes[i] -= sediment
            var settling = sediment
            if (sediment > 0 && elevation[next] <= world.seaLevel) {
                // Large rivers carry more of their fine sediment out onto the shelf.
                val export = sediment * (0.30 + 0.40 * (runoff[i] / 10).coerceAtMost(1.0))
                if (depositDownslope(elevation, next, elevation[next], export)) settling -= export
            }
            changes[next] += settling
            runoff[next] += runoff[i]
            if (--feeders[next] == 0 && elevation[next] > world.seaLevel) riverQueue[tail++] = next
        }
    }

    private fun transportByWaves(elevation: DoubleArray, strength: Double) {
        val sea = world.seaLevel
        waveDestination.fill(-1)
        waveIncoming.fill(0.0)
        for (i in 0 until count) wavePotential[i] = coastWeathering(elevation, i, elevation[i], strength)

        // Route eroded sediment through nearby water to sheltered shorelines.
        for (i in 0 until count) {
            val cut = -wavePotential[i]
            if (cut <= 0.0) continue
            var destination = -1
            var score = 0.0
            fun consider(tile: Int, reach: Double) {
                if (elevation[tile] >= sea) return
                val shelter = wavePotential[tile] * reach
                if (shelter > score) {
                    score = shelter
                    destination = tile
                }
            }
            topology.neighbors(i) { j ->
                if (elevation[j] < sea) {
                    consider(j, 1.0)
                    topology.neighbors(j) { consider(it, 0.65) }
                }
            }
            if (destination >= 0) {
                waveDestination[i] = destination
                waveIncoming[destination] += cut
            }
        }

        for (i in 0 until count) {
            val cut = -wavePotential[i]
            if (cut <= 0.0) continue
            val destination = waveDestination[i]
            val sheltered = if (destination < 0) 0.0 else
                cut * minOf(1.0, wavePotential[destination] / waveIncoming[destination])
            if (destination >= 0) changes[destination] += sheltered
            changes[i] -= sheltered

            // Export the surplus downslope into the adjoining shelf.
            val remaining = cut - sheltered
            if (remaining <= 0.0) continue
            if (depositDownslope(elevation, i, minOf(sea, elevation[i]), remaining)) changes[i] -= remaining
        }
    }

    private fun depositDownslope(elevation: DoubleArray, source: Int, height: Double, sediment: Double): Boolean {
        var total = 0.0
        topology.neighbors(source) { j -> total += (height - elevation[j]).coerceAtLeast(0.0) }
        if (total <= 0.0) return false
        topology.neighbors(source) { j ->
            val drop = (height - elevation[j]).coerceAtLeast(0.0)
            changes[j] += sediment * drop / total
        }
        return true
    }

    private fun coastWeathering(elevation: DoubleArray, i: Int, height: Double, strength: Double): Double {
        val sea = world.seaLevel
        val land = height >= sea
        val n = north[i]
        val s = south[i]
        val w = west[i]
        val e = east[i]
        fun dry(tile: Int) = if (elevation[tile] >= sea) 1 else 0
        val sides = dry(n) + dry(s) + dry(w) + dry(e)
        if (sides == 0 && !land || sides == 4 && land) return 0.0
        // Waves cut narrow headlands and fill narrow inlets. Sample a little farther out so
        // the same rule softens raster strips that are more than one tile wide.
        val support = sides * 2 + dry(west[n]) + dry(east[n]) + dry(west[s]) + dry(east[s]) +
            dry(north[n]) + dry(south[s]) + dry(west[w]) + dry(east[e])
        val shape = (support - 8) / 8.0 + 0.65 * localRelief[i]
        val shoreHeight = (elevation[n] + elevation[s] + elevation[w] + elevation[e]) * 0.25
        val slope = (shoreHeight - height).coerceIn(-0.08, 0.08) * 0.18 * strength
        if (land && shape >= 0 || !land && shape <= 0) return slope
        val contour = (sea + 0.04 * shape - height) * (strength * abs(shape)).coerceAtMost(1.0)
        return slope + contour
    }
}
