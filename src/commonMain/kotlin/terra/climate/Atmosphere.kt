package terra.climate

import kotlin.math.*
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH
import terra.world.TerrainGenerationSettings
import terra.world.TerrainNoise
import terra.world.World

/** Statistical climate, not fluid dynamics. Geography is cached; weather is evaluated only when displayed. */
internal class Atmosphere(private val world: World) {
    private val width = world.width
    private val height = world.height
    private val count = width * height
    val temperatureC = DoubleArray(count)
    val annualRain = DoubleArray(count)
    val evaporation = DoubleArray(count)
    val moisture = DoubleArray(count)
    private val latitude = DoubleArray(height) { asin(1 - 2.0 * (it + 0.5) / height) }
    private val westExposure = DoubleArray(height) { (1 - cos(4 * latitude[it])) * 0.5 }
    private val eastWind = DoubleArray(height) { 12 * westExposure[it] - 6 }
    private val land = BooleanArray(count)
    private val westMoisture = DoubleArray(width)
    private val eastMoisture = DoubleArray(width)
    private val westRain = DoubleArray(width)
    private val eastRain = DoubleArray(width)
    private val oceanExposure = DoubleArray(count)
    private val slopeRain = DoubleArray(count)
    private val mixingRadius = max(1, (height / REFERENCE_HEIGHT * 4).roundToInt())
    private val cellSpacing = REFERENCE_WIDTH / width
    private val inlandDecay = exp(-cellSpacing / 68.0)
    private val terrainResponse = 1 - exp(-cellSpacing / 2.8)
    private val elevation = DoubleArray(count)
    private val continentality = DoubleArray(count)
    private val noise = TerrainNoise(TerrainGenerationSettings())
    private val regionalNoise = DoubleArray(count) { i ->
        noise.periodic((i % width + 0.5) * REFERENCE_WIDTH / width, (i / width + 0.5) * REFERENCE_HEIGHT / height,
            world.seed + 421, 3, 55.0)
    }
    private val weatherWidth = 64
    private val weatherHeight = 32
    private val weather = DoubleArray(weatherWidth * weatherHeight) {
        noise.periodic(it % weatherWidth * REFERENCE_WIDTH / weatherWidth, it / weatherWidth * REFERENCE_HEIGHT / weatherHeight,
            world.seed + 951, 3, 18.0)
    }

    init { refreshGeography() }

    fun refreshGeography() {
        for (i in 0 until count) {
            val x = i % width
            val y = i / width
            elevation[i] = world.elevationMeters(x, y)
            land[i] = world.isLand(x, y)
        }
        for (y in 0 until height) {
            crossLatitude(y, 1, westMoisture, westRain)
            crossLatitude(y, -1, eastMoisture, eastRain)
            val west = westExposure[y]
            for (x in 0 until width) {
                val i = y * width + x
                oceanExposure[i] = westMoisture[x] * west + eastMoisture[x] * (1 - west)
                slopeRain[i] = westRain[x] * west + eastRain[x] * (1 - west)
            }
        }
        for (y in 0 until height) {
            val latitudeDegrees = latitude[y] * 180 / PI
            val sun = sin(latitude[y]).pow(2)
            for (x in 0 until width) {
                val i = y * width + x
                val regional = regionalNoise[i]
                // Regional departures keep the climate belts from drawing straight lines across continents.
                val lat = abs(latitudeDegrees + 13 * regional)
                val tropical = exp(-(lat / 16).pow(2))
                val stormTrack = exp(-((lat - 52) / 16).pow(2))
                // Mix nearby inland air so peninsulas and passes cannot draw row-wide rain stripes.
                var maritime = oceanExposure[i] * (mixingRadius + 1)
                var weight = mixingRadius + 1
                if (land[i]) {
                    for (offset in -mixingRadius..mixingRadius) {
                        if (offset == 0 || y + offset !in 0 until height) continue
                        val neighbor = i + offset * width
                        if (!land[neighbor]) continue
                        val contribution = mixingRadius + 1 - abs(offset)
                        maritime += oceanExposure[neighbor] * contribution
                        weight += contribution
                    }
                }
                maritime /= weight
                continentality[i] = 1 - maritime
                temperatureC[i] = 28 - 41 * sun - 6 * sun * continentality[i] - elevation[i] * 0.006 + regional * 3
                val localRain = 90 + 540 * tropical + 160 * stormTrack
                val oceanRain = maritime * (270 + 1250 * tropical + 720 * stormTrack)
                annualRain[i] = ((localRain + oceanRain + 1100 * slopeRain[i]) * (1 + 0.35 * regional))
                    .coerceIn(40.0, 4000.0)
                evaporation[i] = max(180.0, 350 + 32 * max(0.0, temperatureC[i] + 5))
                moisture[i] = (annualRain[i] / evaporation[i]).coerceIn(0.0, 1.0)
            }
        }
    }

    private fun crossLatitude(y: Int, direction: Int, vapor: DoubleArray, rain: DoubleArray) {
        val row = y * width
        val north = max(0, y - 1) * width
        val south = min(height - 1, y + 1) * width
        var moisture = 0.0
        var airHeight = 0.0
        // A second circuit carries moisture and windward relief through the longitude seam.
        repeat(width * 2) { step ->
            val x = if (direction > 0) step % width else width - 1 - step % width
            val i = row + x
            if (land[i]) {
                val ground = 0.6 * elevation[i] + 0.2 * (elevation[north + x] + elevation[south + x])
                val lift = (ground - airHeight) * terrainResponse
                airHeight += lift
                val condensed = moisture * (1 - exp(-max(0.0, lift) / 1400))
                moisture = (moisture - condensed) * inlandDecay
                rain[x] = condensed * 6 / cellSpacing
            } else {
                airHeight *= 1 - terrainResponse
                moisture = 1.0
                rain[x] = 0.0
            }
            vapor[x] = moisture
        }
    }

    fun snapshot(seconds: Double, updateSeconds: Double, surface: terra.hydrology.LandscapeWater, totalSeconds: Double = seconds): EnvironmentSnapshot {
        val temperature = DoubleArray(count)
        val humidity = DoubleArray(count)
        val clouds = DoubleArray(count)
        val rain = DoubleArray(count)
        val east = DoubleArray(count)
        val south = DoubleArray(count)
        val pressure = DoubleArray(count)
        val season = sin(2 * PI * (seconds / YEAR_SECONDS - 0.25))
        val drift = seconds / (300 * DAY_SECONDS)
        val driftSouth = 0.015 * sin(seconds / (12 * DAY_SECONDS))
        for (y in 0 until height) for (x in 0 until width) {
            val i = y * width + x
            val field = sampleWeather(x.toDouble() / width - drift,
                y.toDouble() / height + driftSouth)
            val detail = sampleWeather(x.toDouble() / width * 3 - seconds / (18 * DAY_SECONDS),
                y.toDouble() / height * 3 + seconds / (90 * DAY_SECONDS))
            val wet = annualRain[i] / 1800
            val cloud = ((field * 0.75 + detail * 0.25 + wet * 0.35 - 0.08) * 5).coerceIn(0.0, 1.0)
            clouds[i] = cloud
            humidity[i] = (0.25 + 0.45 * moisture[i] + 0.25 * cloud).coerceIn(0.0, 1.0)
            // A representative current shower, independent of the annual landscape budget.
            rain[i] = max(0.0, cloud - 0.55) * annualRain[i] / 500
            temperature[i] = 273.15 + temperatureC[i] + season * sin(latitude[y]) *
                (7 + 14 * continentality[i]) + field * 3
            east[i] = eastWind[y] + field * 4
            south[i] = detail * 5
            pressure[i] = 1013.25 - field * 18
        }
        return EnvironmentSnapshot(width, height, totalSeconds, updateSeconds, humidity, clouds, rain, temperature,
            east, south, pressure, annualRain.copyOf(), surface.soil.copyOf(), surface.soilCapacityMm.copyOf(),
            DoubleArray(count) { surface.snowWaterMm(it) }, surface.rain.copyOf(),
            surface.drainage.copyOf(), surface.overflow.copyOf(), seconds)
    }

    private fun sampleWeather(x: Double, y: Double): Double {
        val xx = (x - floor(x)) * weatherWidth
        val yy = (y - floor(y)) * weatherHeight
        val ix = floor(xx).toInt(); val iy = floor(yy).toInt()
        val tx = xx - ix; val ty = yy - iy
        val a = weather[iy * weatherWidth + ix]
        val b = weather[iy * weatherWidth + (ix + 1) % weatherWidth]
        val c = weather[(iy + 1) % weatherHeight * weatherWidth + ix]
        val d = weather[(iy + 1) % weatherHeight * weatherWidth + (ix + 1) % weatherWidth]
        return (a + (b - a) * tx) * (1 - ty) + (c + (d - c) * tx) * ty
    }
}
