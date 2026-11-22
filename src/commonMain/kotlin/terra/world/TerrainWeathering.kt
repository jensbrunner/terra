package terra.world

import kotlin.math.abs
import terra.hydrology.SurfaceWaterSnapshot

internal class TerrainWeathering(private val world: World, private val localRelief: DoubleArray, private val topology: PlateTopology) {
    private val width = world.width
    private val height = world.height
    private val count = width * height
    private val east = topology.east
    private val west = topology.west
    private val south = topology.south
    private val north = topology.north
    private val changes = DoubleArray(count)

    fun apply(elevation: DoubleArray, myr: Double, rain: DoubleArray, drainage: SurfaceWaterSnapshot?) {
        val strength = world.settings.erosionStrength
        if (strength == 0.0) return
        changes.fill(0.0)
        for (i in 0 until count) {
            val h = elevation[i]
            changes[i] += coastWeathering(elevation, i, h, strength * myr)
            if (h <= world.seaLevel) {
                // Spread sediment into lower seabed nearby, softening narrow scars from fresh crust.
                topology.neighbors(i) { j ->
                    if (elevation[j] < h) {
                        val sediment = (h - elevation[j]) * strength * myr * 0.025
                        changes[i] -= sediment
                        changes[j] += sediment
                    }
                }
                continue
            }
            if (rain[i] <= 0.0) continue
            val x = i % width
            val y = i / width
            var next = i
            if (drainage != null && !drainage.isVirtualSpillLink(x, y)) {
                val routed = drainage.downstreamTileIndex(x, y)
                if (routed >= 0 && elevation[routed] < h) next = routed
            }
            if (next == i) topology.neighbors(i) { if (elevation[it] < elevation[next]) next = it }
            if (next == i) continue
            val rate = 0.025 * strength * (rain[i] / 1000).coerceAtMost(2.0)
            val sediment = (h - elevation[next]) * rate * myr
            changes[i] -= sediment
            changes[next] += sediment
        }
        for (i in 0 until count) elevation[i] += changes[i]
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
