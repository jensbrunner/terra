package terra.climate

import kotlin.math.*
import terra.world.PlanetScale
import terra.world.SurfaceDirection
import terra.world.TerrainGenerationSettings
import terra.world.TerrainNoise
import terra.world.World

/** Statistical climate, not fluid dynamics. Geography is cached; weather is evaluated only when displayed. */
internal class Atmosphere(private val world: World) {
    private val width = world.width
    private val height = world.height
    private val count = world.surface.tileCount
    val temperatureC = DoubleArray(count)
    val moisture = DoubleArray(count)
    internal class Season(tileCount: Int) {
        val precipitationMm = DoubleArray(tileCount)
        val potentialEvaporationMm = DoubleArray(tileCount)
        val temperatureC = DoubleArray(tileCount)
    }
    val seasons = List(SEASONS_PER_YEAR) { Season(count) }
    private val seasonPhase = DoubleArray(SEASONS_PER_YEAR) { thermalSeason((it + 0.5) * SEASON_SECONDS) }
    private val precipitationWeight = DoubleArray(SEASONS_PER_YEAR)
    private val temperatureAmplitude = DoubleArray(count)
    private lateinit var normals: ClimateNormals
    private val coordinates = Array(count) { world.surface.coordinate(it) }
    private val latitude = DoubleArray(count) { coordinates[it].latitudeRadians }
    private val longitude = DoubleArray(count) { coordinates[it].longitudeRadians }
    private val eastWind = DoubleArray(count) { 12 * ((1 - cos(4 * latitude[it])) * 0.5) - 6 }
    private val land = BooleanArray(count)
    private val westward = IntArray(count) { directionalNeighbor(it, -1, 0) }
    private val eastward = IntArray(count) { directionalNeighbor(it, 1, 0) }
    private val northward = IntArray(count) { directionalNeighbor(it, 0, 1) }
    private val southward = IntArray(count) { directionalNeighbor(it, 0, -1) }
    private val westMoisture = DoubleArray(count)
    private val eastMoisture = DoubleArray(count)
    private val westRain = DoubleArray(count)
    private val eastRain = DoubleArray(count)
    private val oceanExposure = DoubleArray(count)
    private val slopeRain = DoubleArray(count)
    private val cellSpacing = PlanetScale.RADIUS * sqrt(4 * PI / count)
    private val mixingRadius = max(1, (4 / cellSpacing).roundToInt())
    private val traceSteps = max(mixingRadius, (2 * 68 / cellSpacing).roundToInt())
    private val windPath = IntArray(traceSteps + 1)
    private val inlandDecay = exp(-cellSpacing / 68.0)
    private val terrainResponse = 1 - exp(-cellSpacing / 2.8)
    private val elevation = DoubleArray(count)
    private val noise = TerrainNoise(TerrainGenerationSettings())
    private val regionalNoise = DoubleArray(count) { tile ->
        noise.spherical(longitude[tile], latitude[tile], world.seed + 421, 3, 55.0)
    }
    private val weather = DoubleArray(count) { tile ->
        noise.spherical(longitude[tile], latitude[tile], world.seed + 951, 3, 18.0)
    }

    init { refreshGeography() }

    fun refreshGeography() {
        for (tile in 0 until count) {
            val cell = world.cellAtSurfaceTile(tile)
            land[tile] = world.isLandTile(tile)
            elevation[tile] = if (land[tile]) (cell.elevation - world.seaLevel) * 10_000 else 0.0
        }
        traceWind(westward, westMoisture, westRain)
        traceWind(eastward, eastMoisture, eastRain)
        for (tile in 0 until count) {
            val west = (1 - cos(4 * latitude[tile])) * 0.5
            oceanExposure[tile] = westMoisture[tile] * west + eastMoisture[tile] * (1 - west)
            slopeRain[tile] = westRain[tile] * west + eastRain[tile] * (1 - west)
        }
        val annualPrecipitation = DoubleArray(count)
        val coldestSeason = DoubleArray(count)
        val warmestSeason = DoubleArray(count)
        for (tile in 0 until count) {
            val latitudeDegrees = latitude[tile] * 180 / PI
            val sun = sin(latitude[tile]).pow(2)
            val regional = regionalNoise[tile]
            // Regional departures keep the climate belts from drawing straight lines across continents.
            val localLatitude = latitudeDegrees + 13 * regional
            // Mix nearby inland air on the spherical neighbor graph.
            var maritime = oceanExposure[tile] * (mixingRadius + 1)
            var weight = mixingRadius + 1
            if (land[tile]) {
                var north = tile
                var south = tile
                for (offset in 1..mixingRadius) {
                    north = northward[north]
                    south = southward[south]
                    val contribution = mixingRadius + 1 - offset
                    if (land[north]) {
                        maritime += oceanExposure[north] * contribution
                        weight += contribution
                    }
                    if (land[south]) {
                        maritime += oceanExposure[south] * contribution
                        weight += contribution
                    }
                }
            }
            maritime /= weight
            val continentality = 1 - maritime
            temperatureC[tile] = 28 - 41 * sun - 6 * sun * continentality -
                elevation[tile] * 0.006 + regional * 3
            temperatureAmplitude[tile] = sin(latitude[tile]) * (7 + 14 * continentality)
            val averageRain = precipitationSeasonWeight(localLatitude, maritime, slopeRain[tile], 0.0)
            val annualRain = (averageRain * (1 + 0.35 * regional))
                .coerceIn(40.0, 4000.0)
            annualPrecipitation[tile] = annualRain
            coldestSeason[tile] = Double.POSITIVE_INFINITY
            warmestSeason[tile] = Double.NEGATIVE_INFINITY
            var annualDemand = 0.0
            var weightSum = 0.0
            for (index in seasons.indices) {
                val phase = seasonPhase[index]
                val season = seasons[index]
                val temperature = temperatureC[tile] + phase * temperatureAmplitude[tile]
                season.temperatureC[tile] = temperature
                coldestSeason[tile] = min(coldestSeason[tile], temperature)
                warmestSeason[tile] = max(warmestSeason[tile], temperature)
                val demand = max(180.0, 350 + 32 * max(0.0, temperature + 5)) / SEASONS_PER_YEAR
                season.potentialEvaporationMm[tile] = demand
                annualDemand += demand
                val weight = precipitationSeasonWeight(localLatitude, maritime, slopeRain[tile], phase)
                precipitationWeight[index] = weight
                weightSum += weight
            }
            for (index in seasons.indices) {
                seasons[index].precipitationMm[tile] = annualRain * precipitationWeight[index] / weightSum
            }
            moisture[tile] = (annualRain / annualDemand).coerceIn(0.0, 1.0)
        }
        normals = ClimateNormals(temperatureC.copyOf(), annualPrecipitation, coldestSeason, warmestSeason)
    }

    private fun precipitationSeasonWeight(latitude: Double, maritime: Double, slopeRain: Double, phase: Double): Double {
        // The tropical rain belt migrates with the warm hemisphere. The storm tracks shift more slowly.
        val tropical = exp(-((latitude - 12 * phase) / 16).pow(2))
        val stormTrack = exp(-((abs(latitude - 5 * phase) - 52) / 16).pow(2))
        return 90 + 540 * tropical + 160 * stormTrack +
            maritime * (270 + 1250 * tropical + 720 * stormTrack) + 1100 * slopeRain
    }

    private fun traceWind(upwind: IntArray, vapor: DoubleArray, rain: DoubleArray) {
        for (target in 0 until count) {
            var cursor = target
            for (step in 0..traceSteps) {
                windPath[step] = cursor
                cursor = upwind[cursor]
            }
            var moisture = 0.0
            var airHeight = 0.0
            for (step in traceSteps downTo 0) {
                val tile = windPath[step]
                if (land[tile]) {
                    val ground = 0.6 * elevation[tile] + 0.2 *
                        (elevation[northward[tile]] + elevation[southward[tile]])
                    val lift = (ground - airHeight) * terrainResponse
                    airHeight += lift
                    val condensed = moisture * (1 - exp(-max(0.0, lift) / 1400))
                    moisture = (moisture - condensed) * inlandDecay
                    if (step == 0) rain[target] = condensed * 6 / cellSpacing
                } else {
                    airHeight *= 1 - terrainResponse
                    moisture = 1.0
                    if (step == 0) rain[target] = 0.0
                }
                if (step == 0) vapor[target] = moisture
            }
        }
    }

    private fun directionalNeighbor(tile: Int, eastSign: Int, northSign: Int): Int {
        val lon = longitude[tile]
        val lat = latitude[tile]
        val px = cos(lat) * cos(lon)
        val py = cos(lat) * sin(lon)
        val pz = sin(lat)
        val tx = -eastSign * sin(lon) - northSign * sin(lat) * cos(lon)
        val ty = eastSign * cos(lon) - northSign * sin(lat) * sin(lon)
        val tz = northSign * cos(lat)
        var best = world.surface.neighbor(tile, SurfaceDirection.NORTH)
        var bestScore = Double.NEGATIVE_INFINITY
        for (direction in SurfaceDirection.entries) {
            val neighbor = world.surface.neighbor(tile, direction)
            val neighborLongitude = longitude[neighbor]
            val neighborLatitude = latitude[neighbor]
            val qx = cos(neighborLatitude) * cos(neighborLongitude)
            val qy = cos(neighborLatitude) * sin(neighborLongitude)
            val qz = sin(neighborLatitude)
            val projection = px * qx + py * qy + pz * qz
            val score = (qx - projection * px) * tx + (qy - projection * py) * ty + (qz - projection * pz) * tz
            if (score > bestScore) {
                bestScore = score
                best = neighbor
            }
        }
        return best
    }

    fun snapshot(seconds: Double, updateSeconds: Double, surface: terra.hydrology.LandscapeWater, totalSeconds: Double = seconds): EnvironmentSnapshot {
        val temperature = DoubleArray(count)
        val humidity = DoubleArray(count)
        val clouds = DoubleArray(count)
        val rain = DoubleArray(count)
        val east = DoubleArray(count)
        val south = DoubleArray(count)
        val pressure = DoubleArray(count)
        val phase = thermalSeason(seconds)
        // Interpolate between quarter midpoints for continuous displayed weather across budget boundaries.
        val seasonPosition = (seconds % YEAR_SECONDS) / SEASON_SECONDS + SEASONS_PER_YEAR - 0.5
        val earlier = seasonPosition.toInt()
        val seasonBlend = seasonPosition - earlier
        val earlierRain = seasons[earlier % SEASONS_PER_YEAR].precipitationMm
        val laterRain = seasons[(earlier + 1) % SEASONS_PER_YEAR].precipitationMm
        val drift = seconds / (300 * DAY_SECONDS) * 2 * PI
        val detailDrift = seconds / (90 * DAY_SECONDS) * 2 * PI
        for (i in 0 until count) {
            val coordinate = coordinates[i]
            val fieldPoint = world.surface.rotate(coordinate, 0.0, PI / 2, drift)
            val detailPoint = world.surface.rotate(coordinate, -PI / 2, 0.28, detailDrift)
            val field = sampleWeather(fieldPoint.longitudeRadians, fieldPoint.latitudeRadians)
            val detail = sampleWeather(detailPoint.longitudeRadians, detailPoint.latitudeRadians)
            val seasonalRain = (earlierRain[i] + (laterRain[i] - earlierRain[i]) * seasonBlend) * SEASONS_PER_YEAR
            val wet = seasonalRain / 1800
            val cloud = ((field * 0.75 + detail * 0.25 + wet * 0.35 - 0.08) * 5).coerceIn(0.0, 1.0)
            clouds[i] = cloud
            humidity[i] = (0.25 + 0.45 * moisture[i] + 0.25 * cloud).coerceIn(0.0, 1.0)
            // Representative showers use the active season's precipitation normal.
            rain[i] = max(0.0, cloud - 0.55) * seasonalRain / 500
            temperature[i] = 273.15 + temperatureC[i] + phase * temperatureAmplitude[i] + field * 3
            east[i] = eastWind[i] + field * 4
            south[i] = detail * 5
            pressure[i] = 1013.25 - field * 18
        }
        return EnvironmentSnapshot(width, height, world.surface, totalSeconds, updateSeconds, humidity, clouds, rain, temperature,
            east, south, pressure, normals, surface.soil.copyOf(), surface.soilCapacityMm.copyOf(),
            DoubleArray(count) { surface.snowWaterMm(it) }, surface.precipitation.copyOf(),
            surface.drainage.copyOf(), surface.overflow.copyOf(), seconds)
    }

    private fun sampleWeather(longitude: Double, latitude: Double): Double {
        return weather[world.surface.tileAt(longitude, latitude)]
    }
}
