package terra.climate

import terra.hydrology.LandscapeWater
import terra.world.World

/** Weather intervals drive water; growing-season water availability drives annual succession. */
internal class ClimateSimulation(private val world: World) {
    private val atmosphere = Atmosphere(world)
    internal val surfaceState = LandscapeWater(world)
    private val rootDemand = DoubleArray(world.surface.tileCount)
    private val rootSupply = DoubleArray(world.surface.tileCount)
    private val waterAvailability = DoubleArray(world.surface.tileCount)
    private var completedSteps = 0L
    var elapsedSeconds = 0.0
        private set

    init {
        for (step in -WEATHER_STEPS_PER_YEAR.toLong() until 0) applyWeather(step)
        updateVegetation(34.0)
    }

    private fun applyWeather(index: Long) {
        val weather = atmosphere.weatherAt(index)
        surfaceState.advance(weather.precipitationMm, weather.evaporationMm, weather.temperatureC,
            WEATHER_STEP_SECONDS, WeatherEpisode.RAIN_SECONDS)
        for (tile in rootDemand.indices) {
            if (!world.isLandTile(tile) || weather.temperatureC[tile] <= 1.0) continue
            rootDemand[tile] += weather.evaporationMm[tile]
            rootSupply[tile] += surfaceState.actualEvaporation[tile]
        }
    }

    private fun updateVegetation(years: Double) {
        for (tile in rootDemand.indices) {
            val norm = atmosphere.moisture[tile]
            val available = if (rootDemand[tile] > 0) rootSupply[tile] / rootDemand[tile] else norm
            waterAvailability[tile] = 0.44 * norm + 0.56 * available
        }
        world.evolveWeatherCover(years, atmosphere.temperatureC, waterAvailability)
        rootDemand.fill(0.0)
        rootSupply.fill(0.0)
    }

    fun advance(seconds: Double) {
        require(seconds.isFinite() && seconds > 0)
        advanceTo(elapsedSeconds + seconds)
    }

    fun advanceTo(calendarSeconds: Double) {
        require(calendarSeconds.isFinite() && calendarSeconds >= elapsedSeconds)
        elapsedSeconds = calendarSeconds
        val target = (elapsedSeconds / WEATHER_STEP_SECONDS).toLong()
        while (completedSteps < target) {
            applyWeather(completedSteps)
            completedSteps++
            if (completedSteps % WEATHER_STEPS_PER_YEAR == 0L) updateVegetation(1.0)
        }
    }

    fun snapshot(totalSeconds: Double = elapsedSeconds, weatherSeconds: Double = elapsedSeconds): EnvironmentSnapshot =
        atmosphere.snapshot(weatherSeconds, WEATHER_STEP_SECONDS, surfaceState, totalSeconds)
}
