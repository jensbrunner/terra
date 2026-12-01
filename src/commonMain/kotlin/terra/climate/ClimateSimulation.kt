package terra.climate

import terra.hydrology.LandscapeWater
import terra.hydrology.LandscapeWaterState
import terra.simulation.PlanetTime
import terra.world.PlanetScale
import terra.world.VegetationState
import terra.world.World
import kotlin.math.*

/** Weather conserves vapor and water interval by interval. Deep time uses a periodic surface balance. */
internal class ClimateSimulation(private val world: World, state: ClimateState? = null) {
    private val count = world.surface.tileCount
    private val atmosphere = Atmosphere(world)
    internal var surfaceState = LandscapeWater(world)
        private set
    private val rootDemand = state?.rootDemand?.copyOf() ?: DoubleArray(count)
    private val rootSupply = state?.rootSupply?.copyOf() ?: DoubleArray(count)
    private val vapor = state?.vapor?.copyOf() ?: DoubleArray(count)
    private val queuedEvaporation = state?.queuedEvaporation?.copyOf() ?: DoubleArray(count)
    private val ice = state?.ice?.copyOf() ?: DoubleArray(count)
    private val runoff = state?.runoff?.copyOf() ?: DoubleArray(count)
    private val iceBalance = state?.iceBalance?.copyOf() ?: DoubleArray(count)
    private var boundary = state?.boundary?.copy() ?: ClimateBoundary(count)
    private var ordinaryYears = state?.ordinaryYears ?: 0.0
    private var carbonPpm = state?.carbonPpm ?: 280.0
    private var time = PlanetTime()
    private var completedSteps = state?.completedSteps ?: 0L
    private var representative = state?.representative ?: false
    private var representativeBase = state?.representativeBase
    private var sampledSeasons = 0
    private var equilibriumResidualMm = state?.equilibriumResidualMm ?: 0.0
    val elapsedSeconds get() = time.totalSeconds
    internal val seasons get() = atmosphere.seasons

    init {
        if (state != null) {
            surfaceState.restore(state.water)
            world.restoreVegetation(state.vegetation)
        }
        if (state?.boundary != null) {
            solveAtmosphere()
        } else {
            val originalWater = state?.water
            settle(initial = state == null, yearsForPlants = if (state == null) 28.0 else 0.0)
            if (originalWater != null) surfaceState.restore(originalWater)
            seedOrdinary(SEASONS_PER_YEAR - 1)
        }
    }

    private fun solveAtmosphere(surface: ClimateSurface = ClimateSurface(world, boundary), reuseThermal: Boolean = false) {
        atmosphere.solve(surface, boundary, 5.35 * ln(boundary.carbonPpm / 280), reuseThermal)
    }

    internal fun episode(index: Long) = atmosphere.weatherAt(index, vapor, queuedEvaporation)

    private fun applyWeather(index: Long) {
        val weather = episode(index)
        weather.vapor.copyInto(vapor)
        surfaceState.advance(weather.precipitationMm, weather.evaporationMm, weather.temperatureC,
            WEATHER_STEP_SECONDS, WeatherEpisode.RAIN_SECONDS, ice)
        surfaceState.actualEvaporation.copyInto(queuedEvaporation)
        accumulateRootWater(weather.temperatureC, weather.evaporationMm)
        ordinaryYears += 1.0 / WEATHER_STEPS_PER_YEAR
    }

    private fun accumulateRootWater(temperature: DoubleArray, demand: DoubleArray) {
        for (tile in 0 until count) {
            if (!world.isLandTile(tile) || temperature[tile] <= 3.0 || surfaceState.surfaceWater.isLakeWet(tile)) continue
            rootDemand[tile] += demand[tile]
            rootSupply[tile] += surfaceState.actualEvaporation[tile]
        }
    }

    private fun updateVegetation(years: Double) {
        val degreeDays = DoubleArray(count) { tile ->
            seasons.sumOf { max(0.0, it.temperatureC[tile] - 4) } * SEASON_SECONDS / DAY_SECONDS
        }
        val winter = DoubleArray(count) { tile -> seasons.minOf { it.temperatureC[tile] } }
        val wetness = DoubleArray(count) { if (rootDemand[it] > 0) rootSupply[it] / rootDemand[it] else 0.0 }
        val iceCover = DoubleArray(count) { tile ->
            if (surfaceState.surfaceWater.isLakeWet(tile)) 1.0 else groundedIceFraction(ice[tile])
        }
        world.evolveCover(years, degreeDays, winter, wetness, iceCover, surfaceState.rooting)
        rootDemand.fill(0.0)
        rootSupply.fill(0.0)
    }

    private fun PlanetTime.interval() = years * WEATHER_STEPS_PER_YEAR +
        (millisOfYear / (PlanetTime.MILLIS_PER_YEAR / WEATHER_STEPS_PER_YEAR))

    fun advance(seconds: Double) = advanceTo(time.advance(seconds))

    fun advanceTo(target: PlanetTime, deepTime: Boolean = false) {
        val end = target.interval()
        if (deepTime) {
            val base = representativeBase ?: RepresentativeWater(time.interval() / WEATHER_STEPS_PER_SEASON,
                surfaceState.checkpoint()).also { representativeBase = it }
            val completedSeasons = end / WEATHER_STEPS_PER_SEASON - base.startSeason
            val phase = if (completedSeasons > 0) (completedSeasons - 1).mod(SEASONS_PER_YEAR) + 1 else 0
            if (phase != sampledSeasons) {
                surfaceState.restore(base.water)
                val modeledIce = ice.copyOf()
                for (offset in 0 until phase) runSeason((base.startSeason + offset).mod(SEASONS_PER_YEAR), modeledIce)
                seedOrdinary((base.startSeason + phase - 1).mod(SEASONS_PER_YEAR))
                sampledSeasons = phase
                rootDemand.fill(0.0)
                rootSupply.fill(0.0)
            }
            val partial = target.millisOfYear % (PlanetTime.MILLIS_PER_YEAR / WEATHER_STEPS_PER_YEAR)
            completedSteps = max(completedSteps, end + if (partial == 0L) 0 else 1)
        } else {
            representativeBase = null
            sampledSeasons = 0
            while (completedSteps < end) {
                applyWeather(completedSteps++)
                if (completedSteps % WEATHER_STEPS_PER_YEAR == 0L) {
                    updateVegetation(1.0)
                    if ((completedSteps / WEATHER_STEPS_PER_YEAR) % 20 == 0L) {
                        // Refresh the climate response to succession without advancing the real water stores.
                        val live = surfaceState.checkpoint()
                        settle(yearsForPlants = 0.0)
                        surfaceState.restore(live)
                    }
                }
            }
        }
        representative = deepTime
        time = target
    }

    /** Advance the unresolved part of the geological interval under the preceding seasonal regime. */
    fun evolveSlowClimate(years: Double, availableWaterCubicMetres: Double) {
        val remaining = max(0.0, years - ordinaryYears)
        ordinaryYears = 0.0
        val response = -expm1(-remaining / ICE_RESPONSE_YEARS)
        var groundedVolume = 0.0
        var weathering = 0.0
        for (tile in 0 until count) {
            if (!world.isLandTile(tile)) continue
            val area = world.surface.areaFraction(tile)
            val equilibriumIce = (iceBalance[tile] * ICE_RESPONSE_YEARS).coerceIn(0.0, 2_700_000.0)
            ice[tile] += (equilibriumIce - ice[tile]) * response
            groundedVolume += area * ice[tile] * PlanetScale.SURFACE_SQUARE_METRES / 1000
            val temperature = seasons.sumOf { it.temperatureC[tile] } / SEASONS_PER_YEAR
            weathering += area * runoff[tile] * exp(((temperature - 15) / 24).coerceIn(-5.0, 3.0)) *
                (1 - groundedIceFraction(ice[tile]))
        }
        val volumeLimit = availableWaterCubicMetres * 0.40
        if (groundedVolume > volumeLimit) {
            val scale = volumeLimit / groundedVolume
            for (tile in ice.indices) ice[tile] *= scale
        }
        // A bulk volcanic input and runoff-driven removal into a slow rock/ocean carbon reservoir.
        val weatherability = (weathering / 145).coerceIn(0.07, 12.0)
        val equilibrium = 280 / weatherability
        carbonPpm += (equilibrium - carbonPpm) * -expm1(-years * weatherability / 3e6)
    }

    fun retainedWaterCubicMetres(): Double {
        val land = surfaceState.storedWaterMmTiles() / count
        val other = ice.indices.sumOf { world.surface.areaFraction(it) * (ice[it] + vapor[it] + queuedEvaporation[it]) }
        return (land + other) * PlanetScale.SURFACE_SQUARE_METRES / 1000
    }

    fun calveFloodedIce(heights: DoubleArray): Boolean {
        var calved = false
        for (tile in ice.indices) if (heights[tile] < 0 && ice[tile] > 0) {
            ice[tile] = 0.0
            calved = true
        }
        return calved
    }

    fun geographyChanged(time: PlanetTime, years: Double) {
        val previous = surfaceState
        surfaceState = LandscapeWater(world).also { it.remap(previous) }
        val remapped = ClimateBoundary(count)
        for (season in remapped.seasons.indices) for (tile in 0 until count) {
            val sameSurface = world.isLandTile(tile) == previous.isLand(tile)
            if (!sameSurface) continue
            remapped.seasons[season].albedo[tile] = boundary.seasons[season].albedo[tile]
            remapped.seasons[season].landEvaporation[tile] = boundary.seasons[season].landEvaporation[tile]
            remapped.seasons[season].lakeDepth[tile] = boundary.seasons[season].lakeDepth[tile]
        }
        boundary = remapped
        settle(yearsForPlants = years)
        seedOrdinary(SEASONS_PER_YEAR - 1)
        completedSteps = time.interval()
        representativeBase = null
        sampledSeasons = 0
        representative = true
        this.time = time
    }

    private fun seedOrdinary(season: Int) {
        seasons[season].vapor.copyInto(vapor)
        for (tile in 0 until count) queuedEvaporation[tile] = surfaceState.actualEvaporation[tile] / WEATHER_STEPS_PER_SEASON
        atmosphere.invalidateWeather()
    }

    private fun runSeason(index: Int, modeledIce: DoubleArray) {
        val season = seasons[index]
        surfaceState.advance(season.precipitationMm, season.potentialEvaporationMm, season.temperatureC,
            SEASON_SECONDS, WeatherEpisode.RAIN_SECONDS * WEATHER_STEPS_PER_SEASON, modeledIce)
    }

    /**
     * Iterate complete years on the same soil, snow and routing stores. The last year's measured
     * drainage and overflow drive erosion. Periodicity is approximate when a large lake is filling.
     */
    private fun settle(initial: Boolean = false, yearsForPlants: Double) {
        val limit = if (initial) 6 else 4
        val liveDemand = rootDemand.copyOf()
        val liveSupply = rootSupply.copyOf()
        var reuseThermal = false
        repeat(limit) { pass ->
            world.copyVegetation(boundary.trees, boundary.grass)
            ice.copyInto(boundary.ice)
            boundary.carbonPpm = carbonPpm
            val climateSurface = ClimateSurface(world, boundary)
            solveAtmosphere(climateSurface, reuseThermal)
            val updated = boundary.copy()
            val modeledIce = ice.copyOf()
            val before = surfaceState.storedWaterMmTiles()
            val startSnow = DoubleArray(count, surfaceState::snowWaterMm)
            var residual = 0.0
            var albedoChange = 0.0
            val establishPlants = pass == 0 && yearsForPlants > 0
            if (establishPlants) {
                rootDemand.fill(0.0)
                rootSupply.fill(0.0)
            }
            runoff.fill(0.0)
            iceBalance.fill(0.0)
            for (index in seasons.indices) {
                val season = seasons[index]
                runSeason(index, modeledIce)
                if (establishPlants) accumulateRootWater(season.temperatureC, season.potentialEvaporationMm)
                climateSurface.updateSeason(updated.seasons[index], surfaceState, season.temperatureC)
                for (tile in 0 until count) {
                    val area = world.surface.areaFraction(tile)
                    val old = boundary.seasons[index]
                    val next = updated.seasons[index]
                    residual += area * abs(next.landEvaporation[tile] - old.landEvaporation[tile])
                    albedoChange += area * abs(next.albedo[tile] - old.albedo[tile]) / SEASONS_PER_YEAR
                    runoff[tile] += surfaceState.drainage[tile] + surfaceState.overflow[tile]
                    iceBalance[tile] += surfaceState.iceDeposit[tile] - surfaceState.excessMelt[tile]
                }
            }
            for (tile in 0 until count) iceBalance[tile] += surfaceState.snowWaterMm(tile) - startSnow[tile]
            equilibriumResidualMm = max(residual, abs(surfaceState.storedWaterMmTiles() - before) / count)
            if (establishPlants) {
                updateVegetation(yearsForPlants)
                liveDemand.copyInto(rootDemand)
                liveSupply.copyInto(rootSupply)
            }
            if (pass == limit - 1 || (pass >= 1 && equilibriumResidualMm < 1.5 && albedoChange < 0.003)) return
            reuseThermal = albedoChange < 0.003 && (pass > 0 || yearsForPlants == 0.0)
            if (reuseThermal) for (index in seasons.indices) {
                boundary.seasons[index].albedo.copyInto(updated.seasons[index].albedo)
                boundary.seasons[index].lakeDepth.copyInto(updated.seasons[index].lakeDepth)
            }
            boundary = updated
        }
    }

    fun representativeRunoff() = runoff

    fun snapshot(weatherSeconds: Double? = null): EnvironmentSnapshot {
        val display = weatherSeconds?.let { if (it > 0) PlanetTime().advance(it) else PlanetTime() } ?: time
        return atmosphere.snapshot(display, representative, surfaceState, ice, runoff, vapor, queuedEvaporation,
            elapsedSeconds, carbonPpm, equilibriumResidualMm)
    }

    fun checkpoint() = ClimateState(representative, completedSteps, rootDemand.copyOf(), rootSupply.copyOf(),
        world.vegetationState(), surfaceState.checkpoint(), vapor.copyOf(), queuedEvaporation.copyOf(), ice.copyOf(),
        runoff.copyOf(), iceBalance.copyOf(), boundary.copy(), ordinaryYears, carbonPpm, equilibriumResidualMm, representativeBase)

    fun restoreTime(time: PlanetTime) {
        this.time = time
        representativeBase?.let {
            val elapsed = time.interval() / WEATHER_STEPS_PER_SEASON - it.startSeason
            sampledSeasons = if (elapsed > 0) (elapsed - 1).mod(SEASONS_PER_YEAR) + 1 else 0
        }
    }

    companion object { private const val ICE_RESPONSE_YEARS = 8000.0 }
}

internal data class RepresentativeWater(val startSeason: Long, val water: LandscapeWaterState)

internal data class ClimateState(
    val representative: Boolean, val completedSteps: Long, val rootDemand: DoubleArray, val rootSupply: DoubleArray,
    val vegetation: VegetationState, val water: LandscapeWaterState,
    val vapor: DoubleArray? = null, val queuedEvaporation: DoubleArray? = null, val ice: DoubleArray? = null,
    val runoff: DoubleArray? = null, val iceBalance: DoubleArray? = null, val boundary: ClimateBoundary? = null,
    val ordinaryYears: Double = 0.0, val carbonPpm: Double = 280.0, val equilibriumResidualMm: Double = 0.0,
    val representativeBase: RepresentativeWater? = null
)
