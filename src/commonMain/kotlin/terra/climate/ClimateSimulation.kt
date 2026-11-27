package terra.climate

import terra.hydrology.LandscapeWater
import terra.world.World

/** Annual climate/vegetation steps; no daily or atmospheric substeps during fast-forward. */
class ClimateSimulation(private val world: World) {
    private val atmosphere = Atmosphere(world)
    internal var surfaceState = LandscapeWater(world)
        private set
    private val rain = atmosphere.annualRain
    private val evaporation = atmosphere.evaporation
    private val temperatureK = DoubleArray(rain.size) { atmosphere.temperatureC[it] + 273.15 }
    private var completedYears = 0L
    private var hasAnnualBudget = false
    var elapsedSeconds = 0.0
        private set

    init {
        // Establish vegetation and drainage from the climate normals before the clock starts.
        world.evolveWeatherCover(34.0, atmosphere.temperatureC, atmosphere.moisture)
        surfaceState.advance(rain, evaporation, temperatureK, YEAR_SECONDS)
        surfaceState.beginUpdate()
    }

    internal fun refreshAfterTectonics(calendarSeconds: Double) {
        elapsedSeconds = calendarSeconds
        completedYears = (elapsedSeconds / YEAR_SECONDS).toLong()
        atmosphere.refreshGeography()
        for (i in temperatureK.indices) temperatureK[i] = atmosphere.temperatureC[i] + 273.15
        surfaceState = LandscapeWater(world)
        // Establish cover and water stores for the new geography on their own timescales.
        world.evolveWeatherCover(150.0, atmosphere.temperatureC, atmosphere.moisture)
        surfaceState.advance(rain, evaporation, temperatureK, YEAR_SECONDS)
        hasAnnualBudget = true
    }

    fun advance(seconds: Double) {
        require(seconds.isFinite() && seconds > 0)
        elapsedSeconds += seconds
        val year = (elapsedSeconds / YEAR_SECONDS).toLong()
        while (completedYears < year) {
            surfaceState.beginUpdate()
            surfaceState.advance(rain, evaporation, temperatureK, YEAR_SECONDS)
            world.evolveWeatherCover(1.0, atmosphere.temperatureC, atmosphere.moisture)
            completedYears++
            hasAnnualBudget = true
        }
    }

    fun snapshot(totalSeconds: Double = elapsedSeconds): EnvironmentSnapshot =
        atmosphere.snapshot(elapsedSeconds, if (hasAnnualBudget) YEAR_SECONDS else 0.0, surfaceState, totalSeconds)
}
