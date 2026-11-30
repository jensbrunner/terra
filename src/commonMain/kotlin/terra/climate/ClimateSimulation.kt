package terra.climate

import terra.hydrology.LandscapeWater
import terra.world.World

/** Water follows the seasons. Vegetation succession follows the annual climate normals. */
internal class ClimateSimulation(private val world: World) {
    private val atmosphere = Atmosphere(world)
    internal var surfaceState = LandscapeWater(world)
        private set
    private var completedSeasons = 0L
    var elapsedSeconds = 0.0
        private set

    init {
        world.evolveWeatherCover(34.0, atmosphere.temperatureC, atmosphere.moisture)
        spinUpWater()
    }

    internal fun refreshAfterTectonics(calendarSeconds: Double) {
        elapsedSeconds = calendarSeconds
        completedSeasons = (calendarSeconds / SEASON_SECONDS).toLong()
        atmosphere.refreshGeography()
        surfaceState = LandscapeWater(world)
        world.evolveWeatherCover(150.0, atmosphere.temperatureC, atmosphere.moisture)
        spinUpWater()
    }

    /** Resume after geological fast-forward on unchanged terrain using at most one year of water budgets. */
    internal fun resumeAt(calendarSeconds: Double) {
        require(calendarSeconds >= elapsedSeconds)
        elapsedSeconds = calendarSeconds
        val target = (calendarSeconds / SEASON_SECONDS).toLong()
        val years = target / SEASONS_PER_YEAR - completedSeasons / SEASONS_PER_YEAR
        if (years > 0) world.evolveWeatherCover(years.toDouble(), atmosphere.temperatureC, atmosphere.moisture)
        for (season in maxOf(completedSeasons, target - SEASONS_PER_YEAR) until target) applyWaterBudget(season)
        completedSeasons = target
    }

    private fun spinUpWater() {
        for (season in completedSeasons - SEASONS_PER_YEAR until completedSeasons) applyWaterBudget(season)
    }

    private fun applyWaterBudget(seasonIndex: Long) {
        val season = atmosphere.seasons[((seasonIndex % SEASONS_PER_YEAR + SEASONS_PER_YEAR) % SEASONS_PER_YEAR).toInt()]
        surfaceState.advance(season.precipitationMm, season.potentialEvaporationMm, season.temperatureC, SEASON_SECONDS)
    }

    fun advance(seconds: Double) {
        require(seconds.isFinite() && seconds > 0)
        elapsedSeconds += seconds
        val target = (elapsedSeconds / SEASON_SECONDS).toLong()
        while (completedSeasons < target) {
            applyWaterBudget(completedSeasons)
            completedSeasons++
            if (completedSeasons % SEASONS_PER_YEAR == 0L) {
                world.evolveWeatherCover(1.0, atmosphere.temperatureC, atmosphere.moisture)
            }
        }
    }

    fun snapshot(totalSeconds: Double = elapsedSeconds, weatherSeconds: Double = elapsedSeconds): EnvironmentSnapshot =
        atmosphere.snapshot(weatherSeconds, SEASON_SECONDS, surfaceState, totalSeconds)
}
