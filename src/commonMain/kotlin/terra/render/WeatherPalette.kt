package terra.render

import korlibs.image.color.Colors
import kotlin.math.sqrt
import kotlin.math.roundToInt
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot

private val humidityPalette = listOf("#a34d36", "#d7a84e", "#e9e0a1", "#91c889", "#269d91", "#4dc6df")
private val precipitationPalette = listOf("#222c49", "#324b72", "#2f777f", "#4d9a80", "#87bb80", "#f6e9a3")
private val temperaturePalette = listOf("#536eeb", "#299bc4", "#a8d4c0", "#f0dfa0", "#f29a45", "#d84a3c", "#a93359")
private val pressurePalette = listOf("#3155b7", "#56a9d8", "#d4e5df", "#e9d17c", "#d84a3c")
private val annualPrecipitationPalette = listOf("#bf7c49", "#e6cc91", "#a6cfa6", "#41b7ad", "#3061bb")
private val cloudPalette = listOf("#22303b", "#8496a5", "#eef3fa")
private val lightPalette = listOf("#071321", "#6f6888", "#f5d68d")
private val soilPalette = listOf("#79452f", "#b47a53", "#e3ba79", "#afcb90", "#58a99a", "#2a717e")
private val runoffPalette = listOf("#302d41", "#424f78", "#477f91", "#7db8ae", "#dcf0d2")
internal val unavailableFieldColor = Colors["#434956"]
private const val MAX_ANNUAL_PRECIPITATION_MM = 3000.0
private const val MAX_ANNUAL_RUNOFF_MM = 2400.0

internal data class WeatherLegend(val title: String, val colors: List<String>, val low: String, val middle: String, val high: String) {
    fun colorAt(fraction: Double): RGBA = interpolatePalette(fraction, colors)
}

/** Uses the same continuous palette and fixed scale as the map. */
internal fun weatherLegend(layer: ClimateLayer): WeatherLegend? = when (layer) {
    ClimateLayer.HUMIDITY -> WeatherLegend("Relative humidity · %", humidityPalette, "0", "50", "100")
    ClimateLayer.PRECIPITATION -> WeatherLegend(
        "Precipitation · mm/h · snow in white",
        precipitationPalette, "0", "3", "12+"
    )
    ClimateLayer.PRESSURE -> WeatherLegend("Column pressure · hPa", pressurePalette, "980", "1013", "1046")
    ClimateLayer.TEMPERATURE -> WeatherLegend("Air temperature · °C", temperaturePalette, "−20", "7.5", "35+")
    ClimateLayer.ANNUAL_PRECIPITATION -> WeatherLegend(
        "Annual precipitation · mm", annualPrecipitationPalette, "0", "1,500", "3,000+"
    )
    ClimateLayer.ANNUAL_TEMPERATURE -> WeatherLegend("Annual mean temperature · °C", temperaturePalette, "−20", "7.5", "35+")
    ClimateLayer.CLOUDS -> WeatherLegend("Cloud cover · %", cloudPalette, "0", "50", "100")
    ClimateLayer.DAY_NIGHT -> WeatherLegend("Day and night", lightPalette, "Night", "Twilight", "Day")
    ClimateLayer.SOIL_MOISTURE -> WeatherLegend("Soil moisture · % capacity", soilPalette, "0", "50", "100")
    ClimateLayer.ANNUAL_RUNOFF -> WeatherLegend("Annual runoff · mm", runoffPalette, "0", "600", "2,400+")
    ClimateLayer.WIND -> null
}

internal fun tileColorAtSurfaceTile(layer: ClimateLayer, weather: EnvironmentSnapshot, tile: Int) =
    weatherColor(layer, weatherValue(layer, weather, tile),
        if (layer == ClimateLayer.PRECIPITATION) weather.snowFractionAtSurfaceTile(tile) else 0.0)

internal fun weatherValue(layer: ClimateLayer, weather: EnvironmentSnapshot, tile: Int): Double = when (layer) {
    ClimateLayer.CLOUDS -> weather.cloudCoverAtSurfaceTile(tile)
    ClimateLayer.HUMIDITY -> weather.relativeHumidityAtSurfaceTile(tile)
    ClimateLayer.PRECIPITATION -> weather.precipitationAtSurfaceTile(tile)
    ClimateLayer.PRESSURE -> weather.pressureAtSurfaceTile(tile)
    ClimateLayer.TEMPERATURE -> weather.temperatureAtSurfaceTile(tile)
    ClimateLayer.ANNUAL_PRECIPITATION -> weather.normals.annualPrecipitationMm(tile)
    ClimateLayer.ANNUAL_TEMPERATURE -> weather.normals.annualTemperatureC(tile)
    ClimateLayer.DAY_NIGHT -> weather.solarZenithCosineAtSurfaceTile(tile)
    ClimateLayer.WIND -> weather.windSpeedAtSurfaceTile(tile)
    ClimateLayer.SOIL_MOISTURE -> weather.soilMoistureAtSurfaceTile(tile)
    ClimateLayer.ANNUAL_RUNOFF -> weather.annualRunoffAtSurfaceTile(tile)
}

internal fun weatherColor(layer: ClimateLayer, value: Double, snow: Double = 0.0): RGBA = when (layer) {
    ClimateLayer.CLOUDS -> interpolatePalette(value, cloudPalette)
    ClimateLayer.HUMIDITY -> interpolatePalette(value, humidityPalette)
    ClimateLayer.PRECIPITATION -> precipitationColor(value, snow)
    ClimateLayer.PRESSURE -> interpolatePalette((value - 980.0) / 66.0, pressurePalette)
    ClimateLayer.TEMPERATURE, ClimateLayer.ANNUAL_TEMPERATURE -> interpolatePalette((value + 20.0) / 55.0, temperaturePalette)
    ClimateLayer.ANNUAL_PRECIPITATION -> interpolatePalette(value / MAX_ANNUAL_PRECIPITATION_MM, annualPrecipitationPalette)
    ClimateLayer.DAY_NIGHT -> interpolatePalette((value + 0.1) / 0.2, lightPalette)
    ClimateLayer.SOIL_MOISTURE -> interpolatePalette(value, soilPalette)
    ClimateLayer.ANNUAL_RUNOFF -> interpolatePalette(sqrt((value / MAX_ANNUAL_RUNOFF_MM).coerceIn(0.0, 1.0)), runoffPalette)
    ClimateLayer.WIND -> Colors["#f3f1d4"]
}

internal fun interpolatePalette(value: Double, colors: List<String>): RGBA {
    if (!value.isFinite()) return unavailableFieldColor
    val position = value.coerceIn(0.0, 1.0) * (colors.size - 1)
    val index = position.toInt().coerceAtMost(colors.size - 2)
    val fraction = position - index
    val a = Colors[colors[index]]; val b = Colors[colors[index + 1]]
    return RGBA((a.r + (b.r - a.r) * fraction).roundToInt(),
        (a.g + (b.g - a.g) * fraction).roundToInt(), (a.b + (b.b - a.b) * fraction).roundToInt(), 255)
}

/** Display-only mapping: sqrt makes light rain visible while retaining room for heavy rates. */
internal fun precipitationColor(rainMmPerHour: Double, snowFraction: Double = 0.0): RGBA {
    val rain = interpolatePalette(sqrt((rainMmPerHour / MAX_RAIN_DISPLAY_MM_PER_HOUR).coerceIn(0.0, 1.0)), precipitationPalette)
    val snow = if (rainMmPerHour > 0) snowFraction.coerceIn(0.0, 1.0) else 0.0
    return RGBA((rain.r + (222 - rain.r) * snow).roundToInt(),
        (rain.g + (239 - rain.g) * snow).roundToInt(), (rain.b + (255 - rain.b) * snow).roundToInt(), 255)
}

private const val MAX_RAIN_DISPLAY_MM_PER_HOUR = 12.0
