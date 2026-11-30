package terra.climate

import kotlin.math.PI
import kotlin.math.sin

/** Four equal water-budget intervals in the atlas's 365-day calendar. */
internal const val SEASONS_PER_YEAR = 4
internal const val SEASON_SECONDS = YEAR_SECONDS / SEASONS_PER_YEAR
internal const val WEATHER_STEPS_PER_SEASON = 15
internal const val WEATHER_STEPS_PER_YEAR = SEASONS_PER_YEAR * WEATHER_STEPS_PER_SEASON
internal const val WEATHER_STEP_SECONDS = SEASON_SECONDS / WEATHER_STEPS_PER_SEASON
private const val MARCH_EQUINOX_DAY = 79.0
private const val THERMAL_LAG_DAYS = 30.0

internal fun solarSeason(seconds: Double) = seasonalCycle(seconds, 0.0)
internal fun thermalSeason(seconds: Double) = seasonalCycle(seconds, THERMAL_LAG_DAYS)

private fun seasonalCycle(seconds: Double, lagDays: Double): Double =
    sin(2 * PI * ((seconds % YEAR_SECONDS) / YEAR_SECONDS - (MARCH_EQUINOX_DAY + lagDays) / 365))

internal class ClimateNormals(
    private val annualTemperature: DoubleArray,
    private val annualPrecipitation: DoubleArray,
    private val coldestSeason: DoubleArray,
    private val warmestSeason: DoubleArray
) {
    fun annualTemperatureC(tile: Int) = annualTemperature[tile]
    fun annualPrecipitationMm(tile: Int) = annualPrecipitation[tile]
    fun coldestSeasonC(tile: Int) = coldestSeason[tile]
    fun warmestSeasonC(tile: Int) = warmestSeason[tile]
}
