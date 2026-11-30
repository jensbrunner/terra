package terra.ui

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import korlibs.image.font.SystemFont
import korlibs.korge.view.Container
import korlibs.korge.view.Text
import korlibs.korge.view.container
import korlibs.korge.view.image
import korlibs.korge.view.xy
import terra.climate.YEAR_SECONDS
import terra.render.ElevationPalette
import kotlin.math.PI
import kotlin.math.abs
import terra.simulation.WorldPresentationSnapshot
import terra.world.SphericalCoordinate
import terra.world.CubedSphereSurface
import terra.world.RegionalTerrain
import terra.world.WorldSnapshot

/** Presents live terrain, climate, and water information for the selected tile. */
internal class TileInspector(parent: Container, font: SystemFont) {
    private val panel: Container
    private val header: Text
    private val context: Text
    private val selectionText: Text
    private val climateText: Text
    private val regionHost: Container
    private val regionCaption: Text
    private val regionBitmap = Bitmap32(64, 64, premultiplied = true)
    private var regionGeneration = -1L
    private var regionTile = -1
    private val rows = mutableListOf<Pair<Text, Text>>()
    private val tabs = mutableListOf<AtlasButton>()
    private var tab = 0
    private var elevationMode = false
    private var presentation: WorldPresentationSnapshot? = null
    private var requestedGeneration = -1L
    private var selectedTile: Int? = null

    init {
        lateinit var headerText: Text
        lateinit var contextText: Text
        lateinit var selectionLabel: Text
        lateinit var climateLabel: Text
        lateinit var mapHost: Container
        lateinit var mapCaption: Text

        panel = parent.container {
            headerText = atlasText(font, "Explore the map", 20.0, 12.0, 28.0)
            contextText = atlasText(font, "Select a tile to see its conditions.", 20.0, 56.0, 17.0, muted = true)
            listOf("Overview", "Details", "Region").forEachIndexed { index, name ->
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
            mapHost = container {
                visible = false
                image(regionBitmap) { width = 288.0; height = 288.0; smoothing = true }.xy(56.0, 150.0)
                mapCaption = atlasText(font, "", 56.0, 446.0, 14.0, muted = true)
            }
            tabs.first().selected = true
        }

        header = headerText
        context = contextText
        selectionText = selectionLabel
        climateText = climateLabel
        regionHost = mapHost
        regionCaption = mapCaption
    }

    fun update(snapshot: WorldPresentationSnapshot?, generation: Long, tile: Int?, showElevation: Boolean) {
        elevationMode = showElevation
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
        val detailed = tab == 1 || tab == 2
        val snapshot = presentation
        val ready = snapshot != null && snapshot.progress.generation == requestedGeneration
        val tile = selectedTile
        val worldSnapshot = snapshot?.world
        val selected = if (ready) tile else null

        regionHost.visible = false
        selectionText.textSize = if (selected != null && detailed) 16.0 else 18.0
        rows.forEach { (label, value) ->
            label.visible = !elevationMode && selected != null && !detailed
            value.visible = label.visible
        }
        climateText.visible = !elevationMode && selected != null && !detailed
        selectionText.visible = selected == null || detailed

        if (elevationMode) {
            selectionText.visible = false
            if (selected == null || worldSnapshot == null) {
                header.text = "Elevation"
                context.text = "Select a tile to read its elevation."
            } else {
                val metres = worldSnapshot.heightMetres(selected)
                header.text = "${formatNumber(abs(metres), 0)} m"
                val position = when {
                    metres < 0 -> "Below sea level"
                    metres > 0 -> "Above sea level"
                    else -> "At sea level"
                }
                context.text = "$position · ${location(worldSnapshot.surface.coordinate(selected))}"
            }
            return
        }

        if (selected == null || snapshot == null) {
            header.text = if (ready) "Explore the map" else "Building world…"
            context.text = "Select a tile to see its conditions."
            selectionText.text = "Click a tile to inspect it.\n\nDrag to pan\nScroll to zoom\nHome to fit the map\n\nChoose a colour layer above\nto explore climate patterns."
            return
        }

        if (tab == 2 && snapshot.world.surface is CubedSphereSurface) {
            header.text = "Regional elevation"
            context.text = location(snapshot.world.surface.coordinate(selected))
            selectionText.visible = false
            regionHost.visible = true
            renderRegion(snapshot.world, selected)
            return
        }

        val index = selected
        val world = snapshot.world
        val weather = snapshot.weather
        val drainage = snapshot.drainage
        val cell = world.cellAtSurfaceTile(index)
        header.text = if (drainage.isLakeSurfaceTileWet(index)) "Lake" else cell.terrain.label
        context.text = location(world.surface.coordinate(index))

        val rowsForTile = listOf(
            "Temperature" to "${formatNumber(weather.temperatureAtSurfaceTile(index), 1)} °C",
            "Snow water" to "${formatNumber(weather.snowWaterAtSurfaceTile(index), 1)} mm",
            "Humidity" to "${formatNumber(weather.relativeHumidityAtSurfaceTile(index) * 100, 0)}%",
            "Pressure" to "${formatNumber(weather.pressureAtSurfaceTile(index), 1)} hPa",
            "Precipitation rate" to "${formatNumber(weather.precipitationAtSurfaceTile(index), 2)} mm/h",
            "Soil moisture" to "${formatNumber(weather.soilMoistureAtSurfaceTile(index) * 100, 0)}%",
            "Elevation" to "${formatNumber(world.heightMetres(index), 0)} m",
            "Lake" to when {
                drainage.isLakeSurfaceTileWet(index) -> "Under water"
                drainage.isLakeSurfaceTileCandidate(index) -> "Dry basin"
                else -> "None"
            }
        )
        rowsForTile.forEachIndexed { index, (label, value) ->
            rows[index].first.text = label
            rows[index].second.text = value
        }

        val trees = world.treeCoverAtSurfaceTile(index)
        val grass = world.grassCoverAtSurfaceTile(index)
        climateText.text =
            "Annual precipitation · ${formatNumber(weather.normals.annualPrecipitationMm(index), 0)} mm\n" +
            "Canopy ${formatNumber(trees * 100, 0)}% · grass ${formatNumber(grass * 100, 0)}% · " +
            "bare ${formatNumber((1 - trees - grass) * 100, 0)}%\n" +
            "Growth limit · ${world.growthLimitationAtSurfaceTile(index).name.lowercase()}"

        if (detailed) selectionText.text = detailedText(snapshot, index)
    }

    private fun detailedText(snapshot: WorldPresentationSnapshot, tile: Int): String {
        val weather = snapshot.weather
        val drainage = snapshot.drainage
        val normals = weather.normals
        val coldest = formatNumber(normals.coldestSeasonC(tile), 1)
        val warmest = formatNumber(normals.warmestSeasonC(tile), 1)
        return "Annual mean   ${formatNumber(normals.annualTemperatureC(tile), 1)} °C\n" +
            "Seasonal means   $coldest to $warmest °C\n" +
            "Annual precipitation   ${formatNumber(normals.annualPrecipitationMm(tile), 0)} mm\n" +
            "Wind speed   ${formatNumber(weather.windSpeedAtSurfaceTile(tile), 1)} m/s\n\n" +
            "Last water budget · ${SimulationDisplayText.duration(weather.updateSeconds, YEAR_SECONDS)}\n" +
            "Precipitation   ${formatNumber(weather.precipitationBudgetAtSurfaceTile(tile), 1)} mm\n" +
            "Drainage   ${formatNumber(weather.drainageAtSurfaceTile(tile), 1)} mm\n" +
            "Surface runoff   ${formatNumber(weather.overflowAtSurfaceTile(tile), 1)} mm\n" +
            "Soil water   ${formatNumber(weather.soilWaterAtSurfaceTile(tile), 1)} mm\n\n" +
            "Upstream land   ${formatNumber(drainage.contributingAreaSquareKilometres(tile), 0)} km²\n" +
            "River flow   ${formatNumber(drainage.dischargeCubicMetresPerSecond(tile), 1)} m³/s"
    }

    private fun location(coordinate: SphericalCoordinate): String {
        val north = if (coordinate.latitudeRadians >= 0) "N" else "S"
        val east = if (coordinate.longitudeRadians >= 0) "E" else "W"
        return "${formatNumber(abs(coordinate.latitudeRadians) * 180 / PI, 2)}°$north · " +
            "${formatNumber(abs(coordinate.longitudeRadians) * 180 / PI, 2)}°$east"
    }

    private fun renderRegion(world: WorldSnapshot, tile: Int) {
        if (regionGeneration == world.generation && regionTile == tile) return
        val region = RegionalTerrain(world, tile)
        regionGeneration = world.generation
        regionTile = tile
        regionBitmap.lock {
            for (y in 0 until region.size) for (x in 0 until region.size) {
                val height = region.heightMetres(x, y)
                val up = region.heightMetres(x, (y - 1).coerceAtLeast(0))
                val left = region.heightMetres((x - 1).coerceAtLeast(0), y)
                val light = ((height - (up + left) / 2) * 1.3f).toInt().coerceIn(-42, 42)
                val color = ElevationPalette.color(height)
                regionBitmap.ints[y * region.size + x] = RGBA(
                    (color.r + light).coerceIn(0, 255), (color.g + light).coerceIn(0, 255),
                    (color.b + light).coerceIn(0, 255), 255).value
            }
        }
        regionCaption.text = "Approx. ${formatNumber(region.meanSpacingMetres / 1000, 1)} km per cell"
    }
}
