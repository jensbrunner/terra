package terra.hydrology

import terra.hydrology.SoilWaterBalance.Companion.DRAINAGE_SECONDS
import terra.world.World
import terra.world.SurfaceDirection
import terra.world.TerrainGenerationSettings
import terra.world.TerrainNoise
import terra.world.PlanetScale
import kotlin.math.*

/** Finite soil, snow and drainage stores driven by the latest weather interval. */
internal class LandscapeWater(world: World) {
    private val surface = world.surface
    private val count = surface.tileCount
    private val land = BooleanArray(count, world::isLandTile)
    internal var surfaceWater = SurfaceWater(world)
        private set
    val soil = DoubleArray(count)
    private val soilBalance = SoilWaterBalance()
    private val snow = DoubleArray(count)
    private val substrateNoise = TerrainNoise(TerrainGenerationSettings())
    private val mapRadius = PlanetScale.RADIUS_METRES
    private val infiltrationScale = DoubleArray(count) { tile ->
        val east = surface.neighbor(tile, SurfaceDirection.EAST)
        val west = surface.neighbor(tile, SurfaceDirection.WEST)
        val south = surface.neighbor(tile, SurfaceDirection.SOUTH)
        val north = surface.neighbor(tile, SurfaceDirection.NORTH)
        val eastDistance = surface.distanceRadians(tile, east) * mapRadius
        val westDistance = surface.distanceRadians(tile, west) * mapRadius
        val southDistance = surface.distanceRadians(tile, south) * mapRadius
        val northDistance = surface.distanceRadians(tile, north) * mapRadius
        val slope = abs(world.heightMetres(east) - world.heightMetres(west)) /
            max(1e-6, eastDistance + westDistance) +
            abs(world.heightMetres(south) - world.heightMetres(north)) /
            max(1e-6, southDistance + northDistance)
        (1 - 0.65 * (slope / 0.0035).coerceIn(0.0, 1.0)).coerceIn(0.25, 1.0)
    }
    /** Fixed substrate/rooting depth: spatial soil texture and slope, independent of cover. */
    val soilCapacityMm = DoubleArray(count) { i ->
        val coordinate = surface.coordinate(i)
        val texture = 0.5 + 0.5 * substrateNoise.spherical(coordinate.longitudeRadians,
            coordinate.latitudeRadians, world.seed + 913, 3, 20.0)
        if (land[i]) (160 + 90 * texture) * (0.6 + 0.4 * infiltrationScale[i]) else 1.0
    }
    val precipitation = DoubleArray(count)
    val drainage = DoubleArray(count)
    val overflow = DoubleArray(count)
    val actualEvaporation = DoubleArray(count)
    init {
        for (i in 0 until count) if (land[i]) {
            soil[i] = 0.3 * soilCapacityMm[i]
        }
    }
    /** Apply precipitation and evaporation depths integrated over the interval. */
    internal fun advance(precipitationMm: DoubleArray, evaporationMm: DoubleArray, temperatureC: DoubleArray,
                         seconds: Double, rainSeconds: Double) {
        precipitationMm.copyInto(precipitation)
        drainage.fill(0.0)
        overflow.fill(0.0)
        actualEvaporation.fill(0.0)
        val days = seconds / 86400.0
        val drainageDecay = exp(-seconds / DRAINAGE_SECONDS)
        for (i in 0 until count) {
            val amount = precipitationMm[i]
            if (!land[i]) continue
            val temperature = temperatureC[i]
            val frozen = ((1.0 - temperature / 2.0) / 2.0).coerceIn(0.0, 1.0)
            snow[i] += amount * frozen
            val melt = min(snow[i], max(0.0, temperature) * 3.2 * days)
            snow[i] -= melt
            val input = amount * (1 - frozen) + melt
            val demand = evaporationMm[i]
            if (surfaceWater.isLakeWet(i)) {
                surfaceWater.receiveLakeRainDepth(i, input)
                actualEvaporation[i] = surfaceWater.evaporateLakeDepth(i, demand)
                continue
            }
            evolveBucket(i, input, demand, seconds, if (melt > 0) seconds else rainSeconds, drainageDecay)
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

    fun snowWaterMm(tile: Int) = snow[tile]
}
