package terra.climate

import terra.world.EquirectangularProjection
import terra.world.IcosphereSurface
import kotlin.math.hypot

/** Current weather, climate normals, and the most recent committed water budget. */
class EnvironmentSnapshot internal constructor(
    val width: Int, val height: Int,
    private val surface: IcosphereSurface,
    val elapsedSeconds: Double, val updateSeconds: Double,
    private val humidity: DoubleArray, private val clouds: DoubleArray, private val rainRate: DoubleArray,
    private val temperature: DoubleArray, private val east: DoubleArray, private val south: DoubleArray,
    private val pressure: DoubleArray,
    internal val normals: ClimateNormals, private val soil: DoubleArray, private val capacity: DoubleArray,
    private val snow: DoubleArray, private val precipitation: DoubleArray, private val drainage: DoubleArray,
    private val overflow: DoubleArray,
    localSeconds: Double = elapsedSeconds,
    private val ice: DoubleArray = DoubleArray(surface.tileCount),
    private val seaIce: DoubleArray = DoubleArray(surface.tileCount),
    private val annualRunoff: DoubleArray = DoubleArray(surface.tileCount),
    private val evapotranspiration: DoubleArray = DoubleArray(surface.tileCount),
    val carbonDioxidePpm: Double = 280.0,
    val climateResidualMm: Double = 0.0,
    val netRadiationWattsPerSquareMetre: Double = 0.0
) {
    internal val landscapeWeatherKey = (localSeconds / if (updateSeconds > WEATHER_STEP_SECONDS)
        SEASON_SECONDS else WEATHER_STEP_SECONDS).toInt()
    private val mapProjection = EquirectangularProjection(surface, width, height)
    private fun i(x: Int, y: Int) = mapProjection.tileAtPixel(x, y)
    internal fun relativeHumidityAtSurfaceTile(tile: Int) = humidity[tile].coerceIn(0.0, 1.0)
    internal fun cloudCoverAtSurfaceTile(tile: Int) = clouds[tile].coerceIn(0.0, 1.0)
    internal fun precipitationAtSurfaceTile(tile: Int) = rainRate[tile]
    internal fun snowFractionAtSurfaceTile(tile: Int) = frozenPrecipitationFraction(temperatureAtSurfaceTile(tile))
    internal fun pressureAtSurfaceTile(tile: Int) = pressure[tile]
    internal fun temperatureAtSurfaceTile(tile: Int) = temperature[tile] - 273.15
    internal fun windEastAtSurfaceTile(tile: Int) = east[tile]
    internal fun windSouthAtSurfaceTile(tile: Int) = south[tile]
    internal fun windSpeedAtSurfaceTile(tile: Int) = hypot(east[tile], south[tile])
    internal fun solarZenithCosineAtSurfaceTile(tile: Int) = sunlight.cosineZenithAtSurfaceTile(tile)
    internal fun precipitationBudgetAtSurfaceTile(tile: Int) = precipitation[tile]
    internal fun drainageAtSurfaceTile(tile: Int) = drainage[tile]
    internal fun overflowAtSurfaceTile(tile: Int) = overflow[tile]
    internal fun snowWaterAtSurfaceTile(tile: Int) = snow[tile]
    internal fun landIceMetresAtSurfaceTile(tile: Int) = ice[tile] / 900
    internal fun landIceFractionAtSurfaceTile(tile: Int) = groundedIceFraction(ice[tile])
    internal fun seaIceFractionAtSurfaceTile(tile: Int) = seaIce[tile]
    internal fun annualRunoffAtSurfaceTile(tile: Int) = annualRunoff[tile]
    internal fun evapotranspirationAtSurfaceTile(tile: Int) = evapotranspiration[tile]
    internal fun soilWaterAtSurfaceTile(tile: Int) = soil[tile]
    internal fun soilMoistureAtSurfaceTile(tile: Int) = soil[tile] / capacity[tile]
    fun relativeHumidity(x: Int, y: Int) = humidity[i(x, y)].coerceIn(0.0, 1.0)
    fun cloudCover(x: Int, y: Int) = clouds[i(x, y)].coerceIn(0.0, 1.0)
    fun precipitationMmPerHour(x: Int, y: Int) = rainRate[i(x, y)]
    fun snowFraction(x: Int, y: Int) = snowFractionAtSurfaceTile(i(x, y))
    fun pressureHpa(x: Int, y: Int) = pressure[i(x, y)]
    fun precipitationMmThisUpdate(x: Int, y: Int) = precipitationBudgetAtSurfaceTile(i(x, y))
    fun rainMmThisUpdate(x: Int, y: Int) = precipitationMmThisUpdate(x, y)
    fun drainageMmThisUpdate(x: Int, y: Int) = drainageAtSurfaceTile(i(x, y))
    fun overflowMmThisUpdate(x: Int, y: Int) = overflowAtSurfaceTile(i(x, y))
    fun annualPrecipitationMm(x: Int, y: Int) = normals.annualPrecipitationMm(i(x, y))
    fun recentRainMmPerYear(x: Int, y: Int) = annualPrecipitationMm(x, y)
    fun annualMeanTemperatureC(x: Int, y: Int) = normals.annualTemperatureC(i(x, y))
    fun coldestSeasonMeanC(x: Int, y: Int) = normals.coldestSeasonC(i(x, y))
    fun warmestSeasonMeanC(x: Int, y: Int) = normals.warmestSeasonC(i(x, y))
    fun temperatureC(x: Int, y: Int) = temperature[i(x, y)] - 273.15
    fun windEastMetersPerSecond(x: Int, y: Int) = east[i(x, y)]
    fun windSouthMetersPerSecond(x: Int, y: Int) = south[i(x, y)]
    fun windSpeedMetersPerSecond(x: Int, y: Int) = windSpeedAtSurfaceTile(i(x, y))
    private val sunlight = PlanetarySunlight(width, height, surface).apply { update(localSeconds) }
    internal fun sunDirection() = sunlight.direction()
    fun nightOpacity(x: Int, y: Int) = sunlight.nightOpacity(x, y)
    fun snowWaterMm(x: Int, y: Int) = snowWaterAtSurfaceTile(i(x, y))
    fun soilWaterMm(x: Int, y: Int) = soilWaterAtSurfaceTile(i(x, y))
    fun soilCapacityMm(x: Int, y: Int) = capacity[i(x, y)]
    fun soilMoisture(x: Int, y: Int) = soilMoistureAtSurfaceTile(i(x, y))
}
