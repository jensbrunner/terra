package terra.climate

import kotlin.math.*
import terra.hydrology.LandscapeWater
import terra.simulation.PlanetTime
import terra.world.PlanetScale
import terra.world.TerrainGenerationSettings
import terra.world.TerrainNoise
import terra.world.World

/** One effective thermal column with separate prognostic column vapor in ordinary time. */
internal class Atmosphere(private val world: World) {
    private val mesh = ClimateMesh(world.surface)
    private val count = mesh.count
    private val heat = SeasonalHeat(mesh)
    private val elevation = DoubleArray(count)
    private val uplift = DoubleArray(count)
    private val latitude = DoubleArray(count) { asin(mesh.position[it].z.coerceIn(-1.0, 1.0)) }
    private val noise = TerrainNoise(TerrainGenerationSettings())
    private val anomalies = DoubleArray(count) {
        val position = world.surface.coordinate(it)
        noise.spherical(position.longitudeRadians, position.latitudeRadians, world.seed + 951, 3, 20.0)
    }
    val seasons = List(SEASONS_PER_YEAR) { Season(mesh) }
    private val temperature = Array(SEASONS_PER_YEAR) { seasons[it].temperatureC }
    private val annualTemperature = DoubleArray(count)
    private val annualPrecipitation = DoubleArray(count)
    private val coldest = DoubleArray(count)
    private val warmest = DoubleArray(count)
    private lateinit var normals: ClimateNormals
    private lateinit var climateSurface: ClimateSurface
    private var cachedWeather: WeatherEpisode? = null

    internal class Season(mesh: ClimateMesh) {
        val precipitationMm = DoubleArray(mesh.count)
        val potentialEvaporationMm = DoubleArray(mesh.count)
        val oceanEvaporationMm = DoubleArray(mesh.count)
        val temperatureC = DoubleArray(mesh.count)
        val vapor = DoubleArray(mesh.count)
        val east = DoubleArray(mesh.count)
        val north = DoubleArray(mesh.count)
        val condensation = DoubleArray(mesh.count)
        val pressure = DoubleArray(mesh.count)
        val transport = MoistureTransport(mesh)
    }

    fun solve(surface: ClimateSurface, boundary: ClimateBoundary, forcing: Double, reuseThermal: Boolean) {
        climateSurface = surface
        cachedWeather = null
        if (!reuseThermal) {
            heat.solve(surface, boundary, forcing, temperature)
            for (tile in 0 until count) {
                elevation[tile] = surface.elevation[tile]
                // Smooth lift across the slope scale traversed by a moist air mass during a day.
                val i = 3 * tile
                uplift[tile] = 0.50 * elevation[tile] + (surface.elevation[mesh.neighbors[i]] +
                    surface.elevation[mesh.neighbors[i + 1]] + surface.elevation[mesh.neighbors[i + 2]]) / 6
            }
        }
        forEachClimateSeason(count) { index ->
            solveSeason(index, surface, boundary.seasons[index], reuseThermal)
        }
        for (tile in 0 until count) {
            annualTemperature[tile] = seasons.sumOf { it.temperatureC[tile] } / SEASONS_PER_YEAR
            annualPrecipitation[tile] = seasons.sumOf { it.precipitationMm[tile] }
            coldest[tile] = seasons.minOf { it.temperatureC[tile] }
            warmest[tile] = seasons.maxOf { it.temperatureC[tile] }
        }
        val groundedIceMetres = boundary.ice.takeIf { stores -> stores.any { it > 0.0 } }
            ?.let { stores -> DoubleArray(count) { stores[it] / 900.0 } }
        normals = ClimateNormals(annualTemperature.copyOf(), annualPrecipitation.copyOf(), coldest.copyOf(),
            warmest.copyOf(), groundedIceMetres)
    }

    private fun solveSeason(index: Int, surface: ClimateSurface, seasonalBoundary: SeasonBoundary,
                            reuseThermal: Boolean) {
        val season = seasons[index]
        if (!reuseThermal) diagnoseCirculation(index, season)
        for (tile in 0 until count) {
            val t = season.temperatureC[tile]
            season.vapor[tile] = 0.60 * saturationColumnMm(t)
            if (reuseThermal) continue
            // An energy-limited evaporative demand with less exchange through frozen surfaces.
            val energy = (heat.insolation(index, tile) * 0.014 + max(0.0, t) * 0.038)
            val wet = surface.ocean[tile] || seasonalBoundary.lakeDepth[tile] > 0
            val cover = if (wet) 1.0 else 0.68 + 0.31 * surface.trees[tile] + 0.16 * surface.grass[tile]
            val exposed = if (surface.ocean[tile]) 1.0 else
                (1 - surface.groundedIce[tile]) * (1 - 0.86 * frozenPrecipitationFraction(t))
            season.potentialEvaporationMm[tile] = energy * cover * exposed * SEASON_SECONDS / DAY_SECONDS
        }
        season.transport.cycle(6, season.temperatureC, surface.ocean, season.potentialEvaporationMm,
            season.condensation, seasonalBoundary.landEvaporation, SEASON_SECONDS,
            season.vapor, season.precipitationMm, season.oceanEvaporationMm, spinUpSteps = 18)
        val extrapolate = SEASON_SECONDS / WEATHER_STEP_SECONDS
        var rain = 0.0
        var source = 0.0
        for (tile in 0 until count) {
            season.oceanEvaporationMm[tile] *= extrapolate
            source += mesh.area[tile] * (season.oceanEvaporationMm[tile] + seasonalBoundary.landEvaporation[tile])
            rain += mesh.area[tile] * season.precipitationMm[tile]
        }
        // Project the small residual vapor drift out of the stationary seasonal budget.
        val scale = if (rain > 0) source / rain else 0.0
        for (tile in 0 until count) season.precipitationMm[tile] *= scale
    }

    private fun diagnoseCirculation(index: Int, season: Season) {
        val tropicalCenter = 0.19 * solarSeason((index + 0.35) * SEASON_SECONDS)
        // Remove the broad zonal temperature gradient before diagnosing regional pressure.
        for (tile in 0 until count) {
            val lat = latitude[tile]
            val reference = season.temperatureC[tile] + 0.006 * elevation[tile]
            season.pressure[tile] = -0.8 * (reference - 29 + 41 * sin(lat).pow(2))
        }
        for (tile in 0 until count) {
            val lat = latitude[tile]
            val relative = lat - tropicalCenter
            val tropical = exp(-(relative / 0.40).pow(2))
            val drag = 1.0 + if (climateSurface.ocean[tile]) 0.0 else 0.28 + 0.32 * climateSurface.trees[tile]
            val rotation = 1.9 * sin(lat)
            val px = -1.0e6 * mesh.eastGradient(season.pressure, tile)
            val py = -1.0e6 * mesh.northGradient(season.pressure, tile)
            val damping = drag * drag + rotation * rotation
            season.east[tile] = ((14 * sin(2 * lat).pow(2) - 5.8) * cos(lat) / drag +
                (drag * px + rotation * py) / damping).coerceIn(-23.0, 23.0)
            season.north[tile] = (-6.2 * sin(relative / 0.40) * tropical +
                2.3 * sin(lat) * exp(-((abs(lat) - 0.72) / 0.43).pow(2)) +
                (drag * py - rotation * px) / damping).coerceIn(-19.0, 19.0)
        }
        for (tile in 0 until count) {
            val lat = latitude[tile]
            val storm = exp(-((abs(lat) - 0.93) / 0.28).pow(2))
            val convergence = max(0.0, -mesh.eastGradient(season.east, tile) -
                mesh.northGradient(season.north, tile) +
                season.north[tile] * sin(lat) / (cos(lat).coerceAtLeast(0.10) * PlanetScale.RADIUS_METRES))
            val lift = if (climateSurface.ocean[tile]) 0.0 else
                max(0.0, season.east[tile] * mesh.eastGradient(uplift, tile) +
                    season.north[tile] * mesh.northGradient(uplift, tile))
            val rainout = 0.045 + 0.080 * storm + min(0.26, convergence * MOISTURE_SECONDS * 2.3) +
                min(0.8, lift * MOISTURE_SECONDS / 2700)
            season.condensation[tile] = -expm1(-rainout)
        }
        season.transport.setWind(season.east, season.north)
        for (tile in 0 until count) {
            season.pressure[tile] += 1013.25 * exp(-elevation[tile] / 8400)
        }
    }

    fun invalidateWeather() {
        cachedWeather = null
    }

    fun weatherAt(index: Long, vapor: DoubleArray, landEvaporation: DoubleArray): WeatherEpisode {
        cachedWeather?.let { if (it.index == index) return it }
        val episode = WeatherEpisode(index, count)
        val fraction = (index.mod(WEATHER_STEPS_PER_YEAR.toLong()) + 0.5) / WEATHER_STEPS_PER_SEASON
        val season = seasons[floor(fraction).toInt()]
        val phase = fraction - 0.5
        val previous = floor(phase).toInt()
        val intervalBlend = phase - previous
        val earlier = seasons[previous.mod(SEASONS_PER_YEAR)]
        val later = seasons[(previous + 1).mod(SEASONS_PER_YEAR)]
        val angle = ((index % 96L + 0.5) / 96) * 2 * PI
        val cosine = cos(angle)
        val sine = sin(angle)
        for (tile in 0 until count) {
            val p = mesh.position[tile]
            val field = anomalies[mesh.surface.tileAtVector(cosine * p.x - sine * p.y, sine * p.x + cosine * p.y, p.z)]
            val temperature = earlier.temperatureC[tile] +
                intervalBlend * (later.temperatureC[tile] - earlier.temperatureC[tile]) + 5 * field
            episode.temperatureC[tile] = temperature
            episode.evaporationMm[tile] = season.potentialEvaporationMm[tile] / WEATHER_STEPS_PER_SEASON
            episode.rainStart[tile] = (0.28 + 0.38 * field).coerceIn(0.03, 0.61) * WEATHER_STEP_SECONDS
            episode.east[tile] = season.east[tile]
            episode.south[tile] = -season.north[tile]
            episode.pressure[tile] = season.pressure[tile] - 16 * field
        }
        vapor.copyInto(episode.vapor)
        season.transport.cycle(6, episode.temperatureC, climateSurface.ocean, season.potentialEvaporationMm,
            season.condensation, landEvaporation, WEATHER_STEP_SECONDS, episode.vapor,
            episode.precipitationMm, episode.oceanEvaporationMm)
        for (tile in 0 until count) {
            episode.humidity[tile] = (episode.vapor[tile] / saturationColumnMm(episode.temperatureC[tile])).coerceIn(0.0, 1.0)
            episode.clouds[tile] = cloud(episode.humidity[tile], episode.precipitationMm[tile])
        }
        return episode.also { cachedWeather = it }
    }

    fun snapshot(time: PlanetTime, representative: Boolean, water: LandscapeWater, ice: DoubleArray,
                 runoff: DoubleArray, vapor: DoubleArray, evaporation: DoubleArray, totalSeconds: Double,
                 carbonPpm: Double, equilibriumResidualMm: Double): EnvironmentSnapshot {
        val seconds = time.secondsOfYear
        val seasonIndex = (seconds / SEASON_SECONDS).toInt().coerceAtMost(SEASONS_PER_YEAR - 1)
        val season = seasons[seasonIndex]
        val interval = (seconds / WEATHER_STEP_SECONDS).toLong().coerceAtMost(WEATHER_STEPS_PER_YEAR - 1L)
        val episode = if (representative) null else weatherAt(time.years * WEATHER_STEPS_PER_YEAR + interval, vapor, evaporation)
        val humidity = episode?.humidity ?: DoubleArray(count) { season.vapor[it] / saturationColumnMm(season.temperatureC[it]) }
        val offset = seconds - interval * WEATHER_STEP_SECONDS
        val temperature = episode?.temperatureC ?: season.temperatureC
        return EnvironmentSnapshot(world.width, world.height, world.surface, totalSeconds,
            if (representative) SEASON_SECONDS else WEATHER_STEP_SECONDS,
            humidity, episode?.clouds ?: DoubleArray(count) { cloud(humidity[it], season.precipitationMm[it] / WEATHER_STEPS_PER_SEASON) },
            DoubleArray(count) { episode?.precipitationRate(it, offset) ?: season.precipitationMm[it] * 3600 / SEASON_SECONDS },
            DoubleArray(count) { temperature[it] + 273.15 }, episode?.east ?: season.east.copyOf(),
            episode?.south ?: DoubleArray(count) { -season.north[it] }, episode?.pressure ?: season.pressure.copyOf(),
            normals, water.soil.copyOf(), water.soilCapacityMm.copyOf(),
            DoubleArray(count, water::snowWaterMm), water.precipitation.copyOf(), water.drainage.copyOf(),
            water.overflow.copyOf(), seconds, ice.copyOf(), DoubleArray(count) {
                if (climateSurface.ocean[it]) seaIceFraction(temperature[it]) else 0.0
            }, runoff.copyOf(), water.actualEvaporation.copyOf(), carbonPpm, equilibriumResidualMm, heat.netRadiationWattsPerSquareMetre)
    }

    private fun cloud(humidity: Double, rain: Double) = (0.70 * humidity * humidity + 0.019 * rain).coerceIn(0.0, 1.0)
}

/** One deterministic interval. The displayed rain pulse integrates to the depth delivered to hydrology. */
internal class WeatherEpisode(val index: Long, tileCount: Int) {
    val temperatureC = DoubleArray(tileCount)
    val precipitationMm = DoubleArray(tileCount)
    val evaporationMm = DoubleArray(tileCount)
    val oceanEvaporationMm = DoubleArray(tileCount)
    val vapor = DoubleArray(tileCount)
    val rainStart = DoubleArray(tileCount)
    val clouds = DoubleArray(tileCount)
    val humidity = DoubleArray(tileCount)
    val east = DoubleArray(tileCount)
    val south = DoubleArray(tileCount)
    val pressure = DoubleArray(tileCount)

    fun precipitationRate(tile: Int, offset: Double) =
        if (offset >= rainStart[tile] && offset < rainStart[tile] + RAIN_SECONDS)
            precipitationMm[tile] * 3600 / RAIN_SECONDS else 0.0

    companion object { const val RAIN_SECONDS = 0.38 * WEATHER_STEP_SECONDS }
}


// Each seasonal column has its own buffers. Join all seasons before publishing or running hydrology.
internal expect fun forEachClimateSeason(tileCount: Int, solve: (Int) -> Unit)
