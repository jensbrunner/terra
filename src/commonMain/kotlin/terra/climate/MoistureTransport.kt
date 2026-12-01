package terra.climate

import terra.world.IcosphereSurface
import terra.world.PlanetScale
import kotlin.math.*

/** Forward transport of extensive vapor with the mesh's nonnegative interpolation weights.
 * Every donor's weights sum to one. Return flow and unresolved eddies are implicit in this
 * effective tracer velocity, which is independent of the dry column mass.
 */
internal class MoistureTransport(private val mesh: ClimateMesh) {
    private val count = mesh.count
    private val offsets = IntArray(count + 1)
    private var targets = IntArray(0)
    private var weights = FloatArray(0)
    private val water = DoubleArray(count)
    private val incoming = DoubleArray(count)
    private val inverseSaturationMass = DoubleArray(count)
    private val condensationThreshold = DoubleArray(count)
    private val evaporation = DoubleArray(count)
    private val inverseArea = DoubleArray(count) { 1 / mesh.area[it] }
    private val eddyExchange = DoubleArray(3 * count) { edge ->
        val tile = edge / 3
        // Symmetric face conductance divided by donor area. Bounded at coarse and fine cells.
        min(0.16 * min(mesh.area[tile], mesh.area[mesh.neighbors[edge]]),
            56_000 * MOISTURE_SECONDS * mesh.conductance[edge]) * inverseArea[tile]
    }

    fun setWind(east: DoubleArray, north: DoubleArray) {
        val tiles = IntArray(IcosphereSurface.MAX_SAMPLES)
        val fractions = DoubleArray(tiles.size)
        val entryForTarget = IntArray(count) { -1 }
        val compactWeights = DoubleArray(tiles.size)
        val travelTime = MOISTURE_SECONDS / PlanetScale.RADIUS_METRES
        if (targets.isEmpty()) {
            targets = IntArray(8 * count)
            weights = FloatArray(targets.size)
        }
        var size = 0
        for (tile in 0 until count) {
            offsets[tile] = size
            val displacement = mesh.east[tile] * east[tile] + mesh.north[tile] * north[tile]
            val endpoint = mesh.position[tile] + displacement * travelTime
            val samples = mesh.surface.sample(endpoint, tiles, fractions)
            if (size + samples > targets.size) {
                targets = targets.copyOf(targets.size * 3 / 2)
                weights = weights.copyOf(targets.size)
            }
            val start = size
            for (sample in 0 until samples) {
                val tileIndex = tiles[sample]
                val entry = entryForTarget[tileIndex]
                if (entry >= start) compactWeights[entry - start] += fractions[sample]
                else {
                    targets[size] = tileIndex
                    compactWeights[size - start] = fractions[sample]
                    entryForTarget[tileIndex] = size++
                }
            }
            // The largest share receives the remainder. This leaves ample room for rounding
            // the smaller shares to floats, so their sum stays safely below one.
            var largest = start
            for (i in start + 1 until size) {
                if (compactWeights[i - start] > compactWeights[largest - start]) largest = i
            }
            val last = size - 1
            val remainderTarget = targets[largest]
            targets[largest] = targets[last]
            targets[last] = remainderTarget
            compactWeights[largest - start] = compactWeights[last - start]
            for (i in start until last) weights[i] = compactWeights[i - start].toFloat()
        }
        offsets[count] = size
    }

    /** Advance positive vapor and accumulate precipitation and actual ocean evaporation in mm. */
    fun cycle(
        steps: Int, temperature: DoubleArray, ocean: BooleanArray, potential: DoubleArray,
        precipitationFraction: DoubleArray, landSource: DoubleArray, sourceSeconds: Double,
        vapor: DoubleArray, rain: DoubleArray, oceanEvaporation: DoubleArray, spinUpSteps: Int = 0
    ) {
        rain.fill(0.0)
        oceanEvaporation.fill(0.0)
        for (tile in 0 until count) {
            water[tile] = vapor[tile] * mesh.area[tile]
            val saturation = saturationColumnMm(temperature[tile])
            inverseSaturationMass[tile] = 1 / (saturation * mesh.area[tile])
            condensationThreshold[tile] = 0.79 * saturation * mesh.area[tile]
            evaporation[tile] = if (ocean[tile]) {
                potential[tile] * MOISTURE_SECONDS / SEASON_SECONDS * (1 - 0.90 * seaIceFraction(temperature[tile]))
            } else landSource[tile] * MOISTURE_SECONDS / sourceSeconds
        }
        for (step in -spinUpSteps until steps) {
            val measure = step >= 0
            incoming.fill(0.0)
            for (tile in 0 until count) {
                var depth = evaporation[tile]
                if (ocean[tile]) {
                    val rh = water[tile] * inverseSaturationMass[tile]
                    depth *= ((1 - rh) / 0.40).coerceIn(0.0, 1.8)
                    if (measure) oceanEvaporation[tile] += depth
                }
                val available = water[tile] + depth * mesh.area[tile]
                var remaining = available
                val last = offsets[tile + 1] - 1
                for (i in offsets[tile] until last) {
                    val amount = available * weights[i]
                    incoming[targets[i]] += amount
                    remaining -= amount
                }
                incoming[targets[last]] += remaining
            }
            for (tile in 0 until count) incoming[tile] *= inverseArea[tile]
            for (tile in 0 until count) {
                // A bulk stratiform/storm sink plus saturation adjustment in converging or rising air.
                val amount = mix(incoming, tile) * mesh.area[tile]
                val background = amount * precipitationFraction[tile]
                val excess = max(0.0, amount - background - condensationThreshold[tile])
                val fallen = background + 0.66 * excess
                water[tile] = amount - fallen
                if (measure) rain[tile] += fallen * inverseArea[tile]
            }
        }
        // Condensate falls across a short footprint rather than entirely in its source column.
        for (tile in 0 until count) {
            vapor[tile] = water[tile] * inverseArea[tile]
            incoming[tile] = mix(rain, tile)
        }
        incoming.copyInto(rain)
    }

    private fun mix(field: DoubleArray, tile: Int): Double {
        val start = tile * 3
        val local = field[tile]
        var mixed = local
        for (edge in start until start + 3) {
            mixed += eddyExchange[edge] * (field[mesh.neighbors[edge]] - local)
        }
        return mixed
    }
}

internal const val MOISTURE_SECONDS = WEATHER_STEP_SECONDS / 6
internal fun saturationColumnMm(temperatureC: Double) =
    24 * exp(17.27 * (temperatureC - 15) / (temperatureC.coerceAtLeast(-100.0) + 237.3) * 0.94)
