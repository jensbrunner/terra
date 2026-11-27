package terra.ui

import korlibs.image.font.SystemFont
import korlibs.korge.view.Container
import korlibs.korge.view.Text
import korlibs.korge.view.container
import terra.climate.YEAR_SECONDS
import terra.render.TectonicLayer
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.roundToInt
import terra.simulation.WorldPresentationSnapshot

/** Presents live terrain, climate, and water information for the selected tile. */
internal class TileInspector(parent: Container, font: SystemFont) {
    private val panel: Container
    private val header: Text
    private val context: Text
    private val selectionText: Text
    private val climateText: Text
    private val rows = mutableListOf<Pair<Text, Text>>()
    private val tabs = mutableListOf<AtlasButton>()
    private var tab = 0
    private var geologyLayerSelected = false
    private var elevationMode = false
    private var presentation: WorldPresentationSnapshot? = null
    private var requestedGeneration = -1L
    private var selectedTile: Pair<Int, Int>? = null

    init {
        lateinit var headerText: Text
        lateinit var contextText: Text
        lateinit var selectionLabel: Text
        lateinit var climateLabel: Text

        panel = parent.container {
            headerText = atlasText(font, "Explore the map", 20.0, 12.0, 28.0)
            contextText = atlasText(font, "Select a tile to see its conditions.", 20.0, 56.0, 17.0, muted = true)
            listOf("Overview", "Details", "Geology").forEachIndexed { index, name ->
                tabs += AtlasButton(this, font, name, 20 + index * 124.0, 96.0, 112.0, 44.0) {
                    tab = index
                    refresh()
                }
            }
            selectionLabel = atlasText(font,
                "Click a tile to inspect it.\n\nDrag to pan\nScroll to zoom\nHome to fit the map",
                20.0, 160.0, 18.0, muted = true)
            repeat(8) { index ->
                val y = 160 + index * 30.0
                rows += atlasText(font, "", 20.0, y, 17.0, muted = true) to
                    atlasText(font, "", 200.0, y, 18.0)
            }
            climateLabel = atlasText(font, "", 20.0, 402.0, 16.0, muted = true)
            tabs.first().selected = true
        }

        header = headerText
        context = contextText
        selectionText = selectionLabel
        climateText = climateLabel
    }

    fun update(snapshot: WorldPresentationSnapshot?, generation: Long, tile: Pair<Int, Int>?, layer: TectonicLayer?) {
        elevationMode = layer == TectonicLayer.ELEVATION
        val geology = layer == TectonicLayer.PLATES || layer == TectonicLayer.AGE
        if (geologyLayerSelected != geology) {
            if (geology) tab = 2
            else if (tab == 2) tab = 0
            geologyLayerSelected = geology
        }
        presentation = snapshot
        requestedGeneration = generation
        selectedTile = tile
        refresh()
    }

    private fun refresh() {
        tabs.forEachIndexed { index, button ->
            button.view.visible = !elevationMode
            button.selected = index == tab
        }
        val detailed = tab == 1
        val showingGeology = tab == 2
        val snapshot = presentation
        val ready = snapshot != null && snapshot.progress.generation == requestedGeneration
        val tile = selectedTile
        val geology = snapshot?.tectonics
        val selected = if (ready) tile else null

        selectionText.textSize = if (!showingGeology && selected != null && detailed) 16.0 else 18.0
        rows.forEach { (label, value) ->
            label.visible = !elevationMode && selected != null && !detailed
            value.visible = label.visible
        }
        climateText.visible = !elevationMode && selected != null && !detailed
        selectionText.visible = selected == null || detailed

        if (elevationMode) {
            selectionText.visible = false
            if (selected == null || geology == null) {
                header.text = "Elevation"
                context.text = "Select a tile to read its elevation."
            } else {
                val (x, y) = selected
                val metres = geology.elevationAt(y * geology.width + x).toDouble()
                header.text = "${formatNumber(abs(metres), 0)} m"
                val position = when {
                    metres < 0 -> "Below sea level"
                    metres > 0 -> "Above sea level"
                    else -> "At sea level"
                }
                context.text = "$position · Tile $x, $y"
            }
            return
        }

        if (showingGeology) {
            rows.forEach { (label, value) -> label.visible = false; value.visible = false }
            climateText.visible = false
            selectionText.visible = true
            if (selected == null || geology == null) {
                header.text = "Explore the crust"
                context.text = "Select a tile to inspect its geology."
                selectionText.text = ""
                return
            }
            val (x, y) = selected
            val index = y * geology.width + x
            header.text = if (geology.continentalAt(index)) "Continental crust" else "Oceanic crust"
            context.text = "Tile $x, $y · Plate ${geology.plateAt(index)}"
            val boundary = geology.boundaryAt(index)
            val drift = geology.driftAt(index)
            val heading = (4 * atan2(drift.east, -drift.south) / PI).roundToInt()
            val direction = listOf("N", "NE", "E", "SE", "S", "SW", "W", "NW")[(heading + 8) % 8]
            selectionText.text = buildString {
                appendLine("Drift   $direction · ${formatNumber(100 * hypot(drift.east, drift.south), 0)} tiles / 100 Myr")
                appendLine("Crust age   ${geology.crustAgeAt(index)} Myr")
                geology.hotspotAgeAt(index)?.let { appendLine("Hotspot volcanism   $it Myr ago") }
                appendLine("Elevation   ${formatNumber(geology.elevationAt(index).toDouble(), 0)} m")
                appendLine("Loose sediment   ${formatNumber(geology.sedimentAt(index).toDouble(), 0)} m")
                val sedimentaryRock = geology.sedimentaryRockAt(index)
                if (sedimentaryRock >= 1f) {
                    appendLine("Sedimentary rock   ${formatNumber(sedimentaryRock.toDouble(), 0)} m")
                    appendLine("Mean burial age   ${geology.meanBurialAgeAt(index)} Myr")
                }
                append(boundary.label)
            }
            return
        }

        if (selected == null || snapshot == null) {
            header.text = if (ready) "Explore the map" else "Building world…"
            context.text = "Select a tile to see its conditions."
            selectionText.text = "Click a tile to inspect it.\n\nDrag to pan\nScroll to zoom\nHome to fit the map\n\nChoose a colour layer above\nto explore climate patterns."
            return
        }

        val (x, y) = selected
        val world = snapshot.world
        val weather = snapshot.weather
        val drainage = snapshot.drainage
        val cell = world[x, y]
        header.text = if (drainage.isLakeTileWet(x, y)) "Lake" else cell.terrain.label
        context.text = "Tile $x, $y · Climate & weather"

        val rowsForTile = listOf(
            "Temperature" to "${formatNumber(weather.temperatureC(x, y), 1)} °C",
            "Snow" to "${formatNumber(weather.snowWaterMm(x, y), 1)} mm",
            "Humidity" to "${formatNumber(weather.relativeHumidity(x, y) * 100, 0)}%",
            "Pressure" to "${formatNumber(weather.pressureHpa(x, y), 1)} hPa",
            "Rain rate" to "${formatNumber(weather.precipitationMmPerHour(x, y), 2)} mm/h",
            "Soil moisture" to "${formatNumber(weather.soilMoisture(x, y) * 100, 0)}%",
            "Elevation" to "${formatNumber((cell.elevation - world.seaLevel) * 10_000, 0)} m",
            "Lake" to when {
                drainage.isLakeTileWet(x, y) -> "Under water"
                drainage.lakeIdAt(x, y) >= 0 -> "Dry basin"
                else -> "None"
            }
        )
        rowsForTile.forEachIndexed { index, (label, value) ->
            rows[index].first.text = label
            rows[index].second.text = value
        }

        val ecology = "Canopy ${formatNumber(world.treeCover(x, y) * 100, 0)}% · " +
            "grass ${formatNumber(world.grassCover(x, y) * 100, 0)}% · " +
            "bare ${formatNumber(world.bareCover(x, y) * 100, 0)}%\n" +
            "Growth limit: ${world.growthLimitation(x, y).name.lowercase()}"
        climateText.text = "Climate rain · ${formatNumber(weather.recentRainMmPerYear(x, y), 0)} mm/year\n" +
            "$ecology"

        if (detailed) selectionText.text = detailedText(snapshot, x, y)
    }

    private fun detailedText(snapshot: WorldPresentationSnapshot, x: Int, y: Int): String {
        val weather = snapshot.weather
        val drainage = snapshot.drainage
        return "Budget interval ${SimulationDisplayText.duration(weather.updateSeconds, YEAR_SECONDS)}\n" +
            "Annual rain   ${formatNumber(weather.rainMmThisUpdate(x, y), 3)} mm\n" +
            "Current rain rate   ${formatNumber(weather.precipitationMmPerHour(x, y), 3)} mm/h\n" +
            "Wind speed   ${formatNumber(weather.windSpeedMetersPerSecond(x, y), 1)} m/s\n" +
            "Climate rain   ${formatNumber(weather.recentRainMmPerYear(x, y), 0)} mm/year\n\n" +
            "Soil water   ${formatNumber(weather.soilWaterMm(x, y), 1)} mm\n" +
            "Drainage   ${formatNumber(weather.drainageMmThisUpdate(x, y), 2)} mm/year\n" +
            "Overflow   ${formatNumber(weather.overflowMmThisUpdate(x, y), 2)} mm/year\n\n" +
            "Upstream land   ${drainage.upstreamLandTileCount(x, y)} tiles\n" +
            "River flow   ${formatNumber(drainage.dischargeMmTilesPerDay(x, y), 2)} mm·tiles/day\n" +
            "Snow water   ${formatNumber(weather.snowWaterMm(x, y), 1)} mm"
    }
}
