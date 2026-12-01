package terra.hydrology

import terra.hydrology.SoilWaterBalance.Companion.DRAINAGE_SECONDS
import terra.climate.frozenPrecipitationFraction
import terra.climate.DAY_SECONDS
import terra.world.World
import terra.world.Vector3
import terra.world.PlanetScale
import kotlin.math.*

/** Finite soil, snow and drainage stores driven by the latest weather interval. */
internal class LandscapeWater(world: World) {
    private val surface = world.surface
    private val count = surface.tileCount
    private val land = BooleanArray(count, world::isLandTile)
    internal val surfaceWater = SurfaceWater(world)
    val soil = DoubleArray(count)
    private val soilBalance = SoilWaterBalance()
    private val snow = DoubleArray(count)
    private val mapRadius = PlanetScale.RADIUS_METRES
    private val infiltrationScale = DoubleArray(count) { tile ->
        val center = surface.unitPosition(tile)
        val elevation = world.heightMetres(tile)
        val horizontal = hypot(center.x, center.y)
        val east = if (horizontal > 1e-9) Vector3(-center.y / horizontal, center.x / horizontal, 0.0)
            else Vector3(0.0, 1.0, 0.0)
        val north = center.cross(east)
        var uu = 0.0
        var uv = 0.0
        var vv = 0.0
        var uh = 0.0
        var vh = 0.0
        for (edge in 0 until surface.edgeNeighborCount) {
            val neighbor = surface.neighbor(tile, edge)
            val offset = (surface.unitPosition(neighbor) - center) * mapRadius
            val u = offset.dot(east)
            val v = offset.dot(north)
            val height = world.heightMetres(neighbor) - elevation
            uu += u * u
            uv += u * v
            vv += v * v
            uh += u * height
            vh += v * height
        }
        val determinant = uu * vv - uv * uv
        val slope = hypot(vv * uh - uv * vh, uu * vh - uv * uh) / determinant
        (1 - 0.65 * (slope / 0.0035).coerceIn(0.0, 1.0)).coerceIn(0.25, 1.0)
    }
    /** Sloping ground has shallower effective soil and admits less infiltration. */
    val soilCapacityMm = DoubleArray(count) { tile ->
        if (land[tile]) 250 * (0.6 + 0.4 * infiltrationScale[tile]) else 1.0
    }
    val precipitation = DoubleArray(count)
    val drainage = DoubleArray(count)
    val overflow = DoubleArray(count)
    val actualEvaporation = DoubleArray(count)
    val iceDeposit = DoubleArray(count)
    val excessMelt = DoubleArray(count)
    val rooting = DoubleArray(count) { 0.75 + 0.25 * infiltrationScale[it] }

    fun storedWaterMmTiles() = surfaceWater.totalWaterMmTiles + soil.indices.sumOf {
        surface.areaFraction(it) * count * (soil[it] + snow[it])
    }

    fun remap(previous: LandscapeWater) {
        for (tile in soil.indices) if (land[tile] && previous.land[tile]) {
            soil[tile] = min(previous.soil[tile], soilCapacityMm[tile])
            snow[tile] = previous.snow[tile]
            surfaceWater.receiveDepth(tile, 0.0, previous.soil[tile] - soil[tile])
        } else {
            soil[tile] = 0.0
        }
        surfaceWater.remap(previous.surfaceWater)
    }
    init {
        for (i in 0 until count) if (land[i]) {
            soil[i] = 0.3 * soilCapacityMm[i]
        }
    }
    /** Apply precipitation and evaporation depths integrated over the interval. */
    internal fun advance(precipitationMm: DoubleArray, evaporationMm: DoubleArray, temperatureC: DoubleArray,
                         seconds: Double, rainSeconds: Double, groundedIce: DoubleArray? = null) {
        precipitationMm.copyInto(precipitation)
        drainage.fill(0.0)
        overflow.fill(0.0)
        actualEvaporation.fill(0.0)
        iceDeposit.fill(0.0)
        excessMelt.fill(0.0)
        val days = seconds / DAY_SECONDS
        val drainageDecay = exp(-seconds / DRAINAGE_SECONDS)
        for (i in 0 until count) {
            val amount = precipitationMm[i]
            if (!land[i]) continue
            val temperature = temperatureC[i]
            val frozen = frozenPrecipitationFraction(temperature)
            snow[i] += amount * frozen
            val meltCapacity = max(0.0, temperature) * 3.2 * days
            val melt = min(snow[i], meltCapacity)
            snow[i] -= melt
            iceDeposit[i] = max(0.0, snow[i] - 1400)
            snow[i] -= iceDeposit[i]
            excessMelt[i] = max(0.0, meltCapacity - melt)
            val iceMelt = groundedIce?.let { ice ->
                min(ice[i], excessMelt[i] + ice[i] * -expm1(-seconds / (8000 * 365 * DAY_SECONDS))).also {
                    ice[i] += iceDeposit[i] - it
                }
            } ?: 0.0
            val input = amount * (1 - frozen) + melt + iceMelt
            val demand = evaporationMm[i]
            if (surfaceWater.isLakeWet(i)) {
                surfaceWater.receiveLakeRainDepth(i, input)
                actualEvaporation[i] = surfaceWater.evaporateLakeDepth(i, demand)
                continue
            }
            evolveBucket(i, input, demand, seconds, if (melt + iceMelt > 0) seconds else rainSeconds, drainageDecay)
        }
        surfaceWater.advance(seconds)
    }

    private fun evolveBucket(tile: Int, input: Double, demand: Double, seconds: Double,
                             wetSeconds: Double, drainageDecay: Double) {
        val infiltrated = SoilWaterBalance.infiltratedMm(input, wetSeconds, infiltrationScale[tile])
        val rootAccess = surfaceWater.supplyRoots(tile, min(max(0.0, demand - soil[tile] - infiltrated), 0.5 * seconds / 86400.0))
        soilBalance.advance(soil[tile], soilCapacityMm[tile], input, seconds, infiltrationScale[tile], wetSeconds,
            potentialEvaporationMm = demand, rootSupplyMm = rootAccess, drainageDecay = drainageDecay)
        soil[tile] = soilBalance.soilMm
        actualEvaporation[tile] = soilBalance.evaporationMm
        drainage[tile] = soilBalance.drainageMm
        overflow[tile] = soilBalance.runoffMm
        surfaceWater.receiveDepth(tile, soilBalance.drainageMm, soilBalance.runoffMm)
    }

    fun isLand(tile: Int) = land[tile]
    fun snowWaterMm(tile: Int) = snow[tile]

    fun checkpoint() = LandscapeWaterState(
        soil.copyOf(), snow.copyOf(), precipitation.copyOf(), drainage.copyOf(), overflow.copyOf(),
        surfaceWater.checkpoint(), actualEvaporation.copyOf()
    )

    fun restore(state: LandscapeWaterState) {
        state.soil.copyInto(soil)
        state.snow.copyInto(snow)
        state.precipitation.copyInto(precipitation)
        state.drainage.copyInto(drainage)
        state.overflow.copyInto(overflow)
        state.actualEvaporation.copyInto(actualEvaporation)
        surfaceWater.restore(state.surfaceWater)
    }
}

internal data class LandscapeWaterState(
    val soil: DoubleArray, val snow: DoubleArray, val precipitation: DoubleArray, val drainage: DoubleArray,
    val overflow: DoubleArray, val surfaceWater: DrainageState,
    val actualEvaporation: DoubleArray = DoubleArray(soil.size)
)
