package terra.climate

import terra.hydrology.LandscapeWater
import terra.hydrology.LandscapeWaterState
import terra.simulation.PlanetTime
import terra.world.VegetationState
import terra.world.World
import kotlin.math.max

/** Weather intervals drive water; growing-season water availability drives annual succession. */
internal class ClimateSimulation(private val world: World, state: ClimateState? = null) {
    private val atmosphere = Atmosphere(world)
    internal var surfaceState = LandscapeWater(world)
        private set
    private val rootDemand = DoubleArray(world.surface.tileCount)
    private val rootSupply = DoubleArray(world.surface.tileCount)
    private val waterAvailability = DoubleArray(world.surface.tileCount)
    private var time = PlanetTime()
    private var completedSteps = state?.completedSteps ?: 0L
    private var representative = state?.representative ?: false
    val elapsedSeconds get() = time.totalSeconds

    init {
        if (state == null) {
            for (step in -WEATHER_STEPS_PER_YEAR.toLong() until 0) applyWeather(step)
            updateVegetation(34.0)
        } else {
            state.rootDemand.copyInto(rootDemand)
            state.rootSupply.copyInto(rootSupply)
            surfaceState.restore(state.water)
            world.restoreVegetation(state.vegetation)
        }
    }

    private fun applyWeather(index: Long) {
        val weather = atmosphere.weatherAt(index)
        applyWater(weather.precipitationMm, weather.evaporationMm, weather.temperatureC,
            WEATHER_STEP_SECONDS, WeatherEpisode.RAIN_SECONDS)
    }

    private fun applyWater(rain: DoubleArray, evaporation: DoubleArray, temperature: DoubleArray,
                           seconds: Double, rainSeconds: Double) {
        surfaceState.advance(rain, evaporation, temperature, seconds, rainSeconds)
        for (tile in rootDemand.indices) {
            if (!world.isLandTile(tile) || temperature[tile] <= 1.0) continue
            rootDemand[tile] += evaporation[tile]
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

    private fun PlanetTime.interval() = years * WEATHER_STEPS_PER_YEAR +
        (millisOfYear / (PlanetTime.MILLIS_PER_YEAR / WEATHER_STEPS_PER_YEAR))

    fun advance(seconds: Double) = advanceTo(time.advance(seconds))

    fun advanceTo(target: PlanetTime, deepTime: Boolean = false) {
        if (deepTime) {
            if (!representative) settle()
        } else {
            representative = false
            val end = target.interval()
            while (completedSteps < end) {
                applyWeather(completedSteps++)
                if (completedSteps % WEATHER_STEPS_PER_YEAR == 0L) updateVegetation(1.0)
            }
        }
        if (deepTime) {
            // Resume on a whole weather interval after the representative climate.
            val partial = target.millisOfYear % (PlanetTime.MILLIS_PER_YEAR / WEATHER_STEPS_PER_YEAR)
            completedSteps = target.interval() + if (partial == 0L) 0 else 1
        }
        time = target
    }

    fun geographyChanged(time: PlanetTime) {
        atmosphere.refreshGeography()
        settle()
        completedSteps = time.interval()
        this.time = time
    }

    private fun settle() {
        surfaceState = LandscapeWater(world)
        rootDemand.fill(0.0)
        rootSupply.fill(0.0)
        for (season in atmosphere.seasons) {
            applyWater(season.precipitationMm, season.potentialEvaporationMm, season.temperatureC,
                SEASON_SECONDS, SEASON_SECONDS * 0.08)
        }
        updateVegetation(1000.0)
        representative = true
    }

    fun representativeRunoff(): DoubleArray = DoubleArray(world.surface.tileCount) { tile ->
        atmosphere.seasons.sumOf { season ->
            val rain = season.precipitationMm[tile]
            max(0.0, rain - 0.82 * season.potentialEvaporationMm[tile]) + 0.07 * rain
        }
    }

    fun snapshot(weatherSeconds: Double? = null): EnvironmentSnapshot {
        val display = weatherSeconds?.let { if (it > 0) PlanetTime().advance(it) else PlanetTime() } ?: time
        return atmosphere.snapshot(display, if (representative) SEASON_SECONDS else WEATHER_STEP_SECONDS,
            surfaceState, elapsedSeconds)
    }

    fun checkpoint() = ClimateState(representative, completedSteps, rootDemand.copyOf(), rootSupply.copyOf(),
        world.vegetationState(), surfaceState.checkpoint())

    fun restoreTime(time: PlanetTime) {
        this.time = time
    }
}

internal data class ClimateState(
    val representative: Boolean, val completedSteps: Long, val rootDemand: DoubleArray, val rootSupply: DoubleArray,
    val vegetation: VegetationState, val water: LandscapeWaterState
)
