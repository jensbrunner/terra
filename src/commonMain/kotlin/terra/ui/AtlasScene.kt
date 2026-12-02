package terra.ui

import korlibs.event.Key
import korlibs.image.font.SystemFont
import korlibs.korge.input.keys
import korlibs.korge.input.onClick
import korlibs.korge.input.onMouseDrag
import korlibs.korge.input.onScroll
import korlibs.korge.scene.Scene
import korlibs.korge.style.styles
import korlibs.korge.view.*
import korlibs.korge.ui.uiSlider
import korlibs.korge.ui.UISlider
import korlibs.korge.ui.uiSelectedColor
import korlibs.math.geom.Size
import kotlin.math.pow
import kotlin.time.TimeSource
import terra.WINDOW_HEIGHT
import terra.WINDOW_WIDTH
import terra.render.ClimateLayer
import terra.render.GeologyLayer
import terra.render.GlobeLayer
import terra.render.boundaryColor
import terra.render.seafloorAgeColor
import terra.world.PlateBoundary
import terra.render.WindGlyph
import terra.render.GlobeMapView
import terra.render.ElevationPalette
import terra.render.LandscapeColors
import terra.render.weatherLegend
import terra.simulation.SimulationSpeed
import terra.simulation.SimulationWorker
import terra.simulation.WorldRequest
import terra.simulation.WorldFileStatus
import terra.simulation.WorldPresentationSnapshot
import terra.climate.DAY_SECONDS
import terra.climate.YEAR_SECONDS
import terra.world.IcosphereSurface
import terra.world.TerrainGenerationSettings

/** Coordinates world generation, simulation, input, and the map UI. */
class AtlasScene : Scene() {
    private var terrainSettings = TerrainGenerationSettings()
    private var worldFrequency = IcosphereSurface.DEFAULT_FREQUENCY
    private var requestedGeneration = 0L
    private val simulation = SimulationWorker(WorldRequest(generation = requestedGeneration,
        terrain = terrainSettings, frequency = worldFrequency))
    private var presentation: WorldPresentationSnapshot? = null
    private lateinit var background: View
    private lateinit var mapBackground: View
    private lateinit var mapHint: Text
    private lateinit var gridButton: AtlasButton
    private lateinit var headerBackground: View
    private lateinit var headerActions: Container
    private lateinit var footerBackground: View
    private lateinit var layerPanel: Container
    private lateinit var helpShade: View
    private lateinit var helpContent: Container
    private var layoutWidth = 0.0
    private var layoutHeight = 0.0
    private lateinit var mapViewport: FixedSizeContainer
    private var globeView: GlobeMapView? = null
    private var previousGlobe: GlobeMapView? = null
    private lateinit var settingsPanel: TerrainSettingsPanel
    private lateinit var uiFont: SystemFont
    private val layerButtons = mutableMapOf<ClimateLayer, AtlasButton>()
    private lateinit var layerContent: Container
    private lateinit var elevationButton: AtlasButton
    private var baseLayer: GlobeLayer = GlobeLayer.Physical
    private val showElevation get() = baseLayer == GlobeLayer.Elevation
    private val geologyLayer get() = (baseLayer as? GlobeLayer.Geology)?.field
    private var showWind = false
    private var cloudOverlay = false
    private var solarLighting = false
    private var viewingMode = false
    private var inspecting = false
    private lateinit var viewButton: AtlasButton
    private lateinit var cloudButton: AtlasButton
    private lateinit var sunlightButton: AtlasButton
    private lateinit var inspectorHost: Container
    private lateinit var sidebarBackground: View
    private val sidebarTabs = mutableListOf<AtlasButton>()
    private lateinit var speedLabel: Text
    private lateinit var speedSlider: UISlider
    private lateinit var calendarLabel: Text
    private lateinit var footerLabel: Text
    private lateinit var saveButton: AtlasButton
    private lateinit var loadButton: AtlasButton
    private var shownFileStatus: WorldFileStatus? = null
    private var fileStatusSeconds = 0.0
    private lateinit var pauseButton: AtlasButton
    private lateinit var tileInspector: TileInspector
    private lateinit var simulationLabel: Text
    private lateinit var pauseLabel: Text
    private lateinit var frameTimeLabel: Text
    private lateinit var helpPanel: Container
    private lateinit var windLegendPanel: Container
    private lateinit var legendPanel: Container
    private val geologyButtons = mutableMapOf<GeologyLayer, AtlasButton>()
    private var selectedTile: Int? = null
    private var paused = false
    private var simulationSpeed = SimulationSpeed.ONE_YEAR
    private val liveSunlight get() = !simulationSpeed.isDeepTime && (paused ||
        (simulationSpeed.simulatedSecondsPerRealSecond ?: Double.POSITIVE_INFINITY) <= DAY_SECONDS / 8)
    private var syncingSpeedSlider = false
    private var smoothedFrameTimeSeconds = 1.0 / 60.0
    private var frameTimeDisplayElapsed = 0.0
    private var statusDisplayElapsed = 0.1
    private var previousFrameTime = TimeSource.Monotonic.markNow()
    private var previousDragX = 0.0
    private var previousDragY = 0.0
    private var draggedMap = false
    private var tileGrid = false
    private var layoutPixelScale = 0.0

    override suspend fun SContainer.sceneMain() {
        uiFont = SystemFont.getDefaultFont()
        styles.uiSelectedColor = AtlasUi.accent
        background = solidRect(WINDOW_WIDTH, WINDOW_HEIGHT, AtlasUi.background)
        mapBackground = solidRect(1.0, 1.0, AtlasUi.canvas)
        mapViewport = fixedSizeContainer(Size(WINDOW_WIDTH, WINDOW_HEIGHT), clip = true)
        mapHint = atlasText(uiFont, "Drag to rotate  ·  Scroll to zoom", 0.0, 0.0, 15.0, muted = true)
        gridButton = AtlasButton(this, uiFont, "Cells  G", 0.0, 0.0, 78.0, 34.0) { toggleTileGrid() }
        cloudButton = AtlasButton(this, uiFont, "Clouds  C", 0.0, 0.0, 95.0, 34.0) { toggleClouds() }
        sunlightButton = AtlasButton(this, uiFont, "Sunlight  L", 0.0, 0.0, 100.0, 34.0) { toggleSunlight() }

        drawControls()
        drawSimulationControls()
        drawSelectionPanel()
        legendPanel = container { }.xy(1112.0, 378.0)
        drawWindLegend()
        refreshLegend()
        refreshOverlays()
        settingsPanel = TerrainSettingsPanel(this, uiFont, terrainSettings, ::updateTerrainSettings) {
            helpPanel.visible = false
        }
        settingsPanel.updateCoverSummary(presentation?.world?.landCoverSummary() ?: "Generating world…")
        drawFrameTimeCounter()
        drawHelp()
        layoutWindow()

        mapViewport.keys {
            ClimateLayer.entries.forEach { layer ->
                justDown(Key.valueOf(if (layer.key.isDigit()) "N${layer.key}" else layer.key.toString())) {
                    if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleLayer(layer)
                }
            }
            justDown(Key.P) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleGeology(GeologyLayer.PLATES) }
            justDown(Key.O) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleGeology(GeologyLayer.SEAFLOOR_AGE) }
            justDown(Key.E) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleElevation() }
            justDown(Key.G) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleTileGrid() }
            justDown(Key.C) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu() && cloudButton.enabled) toggleClouds() }
            justDown(Key.L) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu() && sunlightButton.enabled) toggleSunlight() }
            justDown(Key.TAB) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) toggleViewingMode() }
            justDown(Key.M) { showHelp() }
            justDown(Key.SPACE) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) togglePause() }
            justDown(Key.F) {
                if (!helpPanel.visible && !settingsPanel.hasOpenMenu())
                    scenicView(coast = views.input.keys[Key.SHIFT])
            }
            justDown(Key.V) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) scenicView(satellite = true) }
            justDown(Key.HOME) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) homeView() }
            justDown(Key.H) { toggleHelp() }
            justDown(Key.ESCAPE) { helpPanel.visible = false; settingsPanel.closeMenus() }
            justDown(Key.UP) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) globeView?.lookAround(8.0) }
            justDown(Key.DOWN) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) globeView?.lookAround(-8.0) }
            justDown(Key.N) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) globeView?.level() }
            justDown(Key.LEFT) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) cycleSpeed(-1) }
            justDown(Key.RIGHT) { if (!helpPanel.visible && !settingsPanel.hasOpenMenu()) cycleSpeed(1) }
        }

        mapViewport.addUpdater { _ ->
            layoutWindow()
            val frameTime = TimeSource.Monotonic.markNow()
            val realSeconds = (frameTime - previousFrameTime).inWholeNanoseconds / 1e9
            previousFrameTime = frameTime
            updateFrameTimeCounter(realSeconds)
            globeView?.advanceCamera(realSeconds, simulationSpeed, paused)
            fileStatusSeconds = (fileStatusSeconds - realSeconds).coerceAtLeast(0.0)
            updateWorldFileStatus()
            val snapshot = simulation.latestSnapshot()
            if (snapshot != null && snapshot.progress.generation == requestedGeneration && snapshot !== presentation) {
                acceptPresentation(snapshot)
            }
            // Status strings only change with publications/controls, not at the
            // display refresh rate. Keep formatting off the animation hot path.
            statusDisplayElapsed += realSeconds
            if (statusDisplayElapsed >= 0.1) {
                statusDisplayElapsed %= 0.1
                updateSimulationStatus()
            }

        }

        mapViewport.onClick { event ->
            if (!draggedMap && !helpPanel.visible && !settingsPanel.hasOpenMenu()) {
                val tile = globeView?.tileAt(event.currentPosLocal.x, event.currentPosLocal.y)
                if (tile != null) selectSurfaceTile(tile)
            }
            draggedMap = false
        }
        mapViewport.onScroll { event ->
            if (helpPanel.visible || settingsPanel.hasOpenMenu()) return@onScroll
            val delta = event.scrollDeltaYLines.toDouble().coerceIn(-64.0, 64.0)
            if (delta != 0.0) {
                val factor = 1.12.pow(-delta)
                globeView?.zoomBy(factor, event.currentPosLocal.x, event.currentPosLocal.y)
            }
        }
        mapViewport.onMouseDrag { drag ->
            if (helpPanel.visible || settingsPanel.hasOpenMenu()) return@onMouseDrag
            val offset = drag.localDXY
            if (drag.start) {
                previousDragX = 0.0
                previousDragY = 0.0
                draggedMap = false
            }
            if (!draggedMap && offset.x * offset.x + offset.y * offset.y > 16) {
                draggedMap = true
                globeView?.setInteracting(true)
            }
            if (draggedMap) {
                val dx = offset.x - previousDragX
                val dy = offset.y - previousDragY
                if (baseLayer == GlobeLayer.Physical && !tileGrid && input.keys[Key.SHIFT])
                    globeView?.lookAround(dy * 0.19, dx * 0.24)
                else globeView?.rotateBy(dx, dy)
                previousDragX = offset.x
                previousDragY = offset.y
                if (drag.end) globeView?.setInteracting(false)
            }
        }
    }

    private fun layoutWindow() {
        val bounds = views.bp.actualVirtualBounds
        val width = bounds.width
        val height = bounds.height
        val pixelScale = views.bp.globalToWindowScaleAvg
        if (width == layoutWidth && height == layoutHeight && pixelScale == layoutPixelScale) return
        layoutWidth = width
        layoutHeight = height
        layoutPixelScale = pixelScale
        background.width = width; background.height = height
        val top = 96.0
        val bodyHeight = (height - top - 58).coerceAtLeast(360.0)
        headerBackground.width = width - 40
        headerActions.xy(width - 754, 24.0)
        layerPanel.xy(width - 420, top)
        sidebarBackground.height = bodyHeight
        legendPanel.xy(width - 400, top + 480)
        layerPanel.visible = !viewingMode
        legendPanel.visible = !viewingMode && !inspecting
        footerBackground.width = width; footerBackground.y = height - 44
        footerLabel.xy(24.0, height - 32)
        saveButton.view.xy(width - 238, height - 38)
        loadButton.view.xy(width - 124, height - 38)
        frameTimeLabel.xy(width - 502, height - 32)
        windLegendPanel.xy(32.0, top + bodyHeight - 110)
        val viewportWidth = width - if (viewingMode) 40 else 454
        mapBackground.xy(20.0, top)
        mapBackground.width = viewportWidth
        mapBackground.height = bodyHeight
        mapViewport.xy(20.0, top)
        mapViewport.unscaledSize = Size(viewportWidth, bodyHeight)
        mapViewport.invalidateRender()
        val toolbarY = top + bodyHeight - 45
        mapHint.xy(36.0, toolbarY + 8)
        gridButton.view.xy(viewportWidth - 70, toolbarY)
        sunlightButton.view.xy(viewportWidth - 178, toolbarY)
        cloudButton.view.xy(viewportWidth - 281, toolbarY)
        globeView?.resize(viewportWidth, bodyHeight, pixelScale)
        helpShade.width = width; helpShade.height = height
        helpContent.xy((width - 960) / 2, (height - 720) / 2)
        settingsPanel.resize(width, height)
    }

    override suspend fun sceneDestroy() {
        globeView?.close()
        previousGlobe?.close()
        simulation.close()
        super.sceneDestroy()
    }

    private fun SContainer.drawSimulationControls() {
        calendarLabel = atlasText(uiFont, "Generating world…", 148.0, 24.0, 22.0)
        simulationLabel = atlasText(uiFont, "", 148.0, 53.0, 14.0, muted = true)
        footerBackground = solidRect(WINDOW_WIDTH, 44.0, AtlasUi.panel).xy(0.0, 920.0)
        footerLabel = atlasText(uiFont, "", 24.0, 928.0, 16.0, muted = true)
        saveButton = AtlasButton(this, uiFont, "Save world", 0.0, 0.0, 106.0, 32.0) { simulation.saveWorld() }
        loadButton = AtlasButton(this, uiFont, "Load world", 0.0, 0.0, 106.0, 32.0) { simulation.loadWorld() }
    }

    private fun updateWorldFileStatus() {
        val status = simulation.worldFileStatus ?: return
        if (status === shownFileStatus) return
        shownFileStatus = status
        fileStatusSeconds = 8.0
        val request = status.loaded ?: return
        requestedGeneration = request.generation
        terrainSettings = request.terrain
        worldFrequency = request.frequency
        settingsPanel.loadSettings(request.terrain)
        selectedTile = null
        globeView?.selectTile(null)
        paused = true
        pauseLabel.text = "Resume"
        pauseButton.selected = true
    }

    private fun updateSimulationStatus() {
        val snapshot = presentation
        val clearance = globeView?.clearanceKm
        val scale = globeView?.scaleAtCenterKm(84.0)
        if (clearance != null || scale != null) {
            val lighting = when {
                baseLayer != GlobeLayer.Physical || tileGrid -> ""
                snapshot?.progress?.deepTime == true && (cloudOverlay || solarLighting) -> " · Atlas light in deep time"
                solarLighting && !liveSunlight -> " · Pause or slow down for sunlight"
                else -> ""
            }
            val footprint = scale?.let { "${formatNumber(it, if (it < 10) 1 else 0)} km / 84 px at center" }
            val altitude = clearance?.let { "${formatNumber(it, if (it < 100) 1 else 0)} km above surface" }
            mapHint.text = listOfNotNull(footprint, altitude).joinToString(" · ") + lighting
        }
        when {
            simulation.failure != null -> {
                calendarLabel.text = "Simulation stopped"
                simulationLabel.text = "Open Settings and rebuild to recover."
                footerLabel.text = simulation.failure.toString().take(100)
            }
            snapshot == null || snapshot.progress.generation != requestedGeneration -> {
                calendarLabel.text = "Building your world…"
                simulationLabel.text = "Terrain, climate and water"
                footerLabel.text = "Please wait for generation to finish."
            }
            else -> {
                val p = snapshot.progress
                calendarLabel.text = SimulationDisplayText.date(p.time, p.deepTime)
                simulationLabel.text = if (paused && !p.paused) "Pausing…" else if (p.paused) "Paused"
                    else if (p.rateLimited) "Limited by simulation"
                    else if (p.deepTime) "Geological playback" else "Running"
                footerLabel.text = buildList {
                    add(if (p.paused) "Paused" else "Actual ${SimulationDisplayText.rate(p.achievedSecondsPerWallSecond, YEAR_SECONDS)}")
                    if (p.deepTime || showElevation) snapshot.tectonics?.let {
                        val level = formatNumber(it.seaLevelMetres, 0)
                        add("Sea level ${if (it.seaLevelMetres >= 0.5) "+" else ""}$level m")
                    }
                    if (!p.paused && p.pendingSeconds > p.quantumSeconds) add("Queued ${SimulationDisplayText.duration(p.pendingSeconds, YEAR_SECONDS)}")
                }.joinToString("   ·   ")
            }
        }
        if (fileStatusSeconds > 0.0) footerLabel.text = shownFileStatus?.message.orEmpty()
    }

    private fun SContainer.drawSelectionPanel() {
        tileInspector = TileInspector(inspectorHost, uiFont) { selectedTile?.let { globeView?.focus(it) } }
    }

    private fun SContainer.drawFrameTimeCounter() {
        frameTimeLabel = atlasText(uiFont, "", 1176.0, 928.0, 16.0, muted = true)
        frameTimeLabel.visible = false
    }

    private fun refreshLegend() {
        if (!::legendPanel.isInitialized) return
        windLegendPanel.visible = showWind
        mapHint.visible = !windLegendPanel.visible
        legendPanel.removeChildren()
        legendPanel.solidRect(360.0, 1.0, AtlasUi.line).xy(0.0, -13.0)
        if (showElevation) {
            legendPanel.atlasText(uiFont, "Elevation · m", 0.0, 0.0, 18.0)
            legendPanel.atlasText(uiFont, "Seafloor", 0.0, 28.0, 14.0, muted = true)
            legendPanel.atlasText(uiFont, "Land", 192.0, 28.0, 14.0, muted = true)
            repeat(120) { index ->
                val elevation = ((index + 0.5f) / 60 - 1) * ElevationPalette.LIMIT_METRES
                legendPanel.solidRect(3.0, 12.0, ElevationPalette.color(elevation)).xy(index * 3.0, 50.0)
            }
            listOf("−6000", "−3000", "0", "3000", "6000").forEachIndexed { index, label ->
                val x = index * 90.0
                legendPanel.solidRect(1.0, 5.0, AtlasUi.muted).xy(x.coerceAtMost(359.0), 63.0)
                val text = legendPanel.atlasText(uiFont, label, 0.0, 73.0, 14.0, muted = true)
                text.x = (x - text.width / 2).coerceIn(0.0, 360.0 - text.width)
            }
            return
        }
        when (geologyLayer) {
            GeologyLayer.PLATES -> {
                legendPanel.atlasText(uiFont, "Tectonic plates", 0.0, 0.0, 18.0)
                val contacts = listOf(PlateBoundary.SPREADING to "Spreading", PlateBoundary.SUBDUCTION to "Subduction",
                    PlateBoundary.COLLISION to "Collision", PlateBoundary.TRANSFORM to "Transform")
                contacts.forEachIndexed { i, (type, label) ->
                    val x = (i % 2) * 180.0
                    val y = 35.0 + (i / 2) * 24.0
                    legendPanel.solidRect(16.0, 3.0, boundaryColor(type)).xy(x, y + 9)
                    legendPanel.atlasText(uiFont, label, x + 23, y, 14.0, muted = true)
                }
                return
            }
            GeologyLayer.SEAFLOOR_AGE -> {
                legendPanel.atlasText(uiFont, "Oceanic crust age · Myr", 0.0, 0.0, 18.0)
                repeat(100) { i ->
                    legendPanel.solidRect(3.6, 10.0, seafloorAgeColor(i * 180.0 / 99)).xy(i * 3.6, 36.0)
                }
                listOf("0", "90", "180+").forEachIndexed { i, label ->
                    legendPanel.atlasText(uiFont, label, i * 163.0, 56.0, 16.0, muted = true)
                }
                legendPanel.atlasText(uiFont, "Gray · land or continental crust", 0.0, 83.0, 14.0, muted = true)
                return
            }
            null -> Unit
        }
        val climate = (baseLayer as? GlobeLayer.Climate)?.field
        val legend = climate?.let(::weatherLegend)
        if (legend == null) {
            val swatches = listOf(
                "Open ocean" to LandscapeColors.deep, "Shelf waters" to LandscapeColors.shelf,
                "Grass cover" to LandscapeColors.grassland, "Tree cover" to LandscapeColors.forest,
                "Bare soil" to LandscapeColors.sand, "Exposed rock" to LandscapeColors.stone,
                "Snow" to LandscapeColors.snow, "Ice" to LandscapeColors.ice,
                "Lakes" to LandscapeColors.lake, "Rivers" to LandscapeColors.river
            )
            legendPanel.atlasText(uiFont, "Surface materials", 0.0, 0.0, 18.0)
            swatches.forEachIndexed { i, (label, color) ->
                val x = (i % 2) * 180.0
                val y = 34.0 + (i / 2) * 23.0
                legendPanel.solidRect(14.0, 12.0, color).xy(x, y + 3)
                legendPanel.atlasText(uiFont, label, x + 23, y, 14.0, muted = true)
            }
        } else {
            legendPanel.atlasText(uiFont, legend.title, 0.0, 0.0, 18.0)
            for (i in 0..99) {
                legendPanel.solidRect(3.6, 10.0, legend.colorAt(i / 99.0)).xy(i * 3.6, 36.0)
            }
            legendPanel.atlasText(uiFont, legend.low, 0.0, 56.0, 16.0, muted = true)
            legendPanel.atlasText(uiFont, legend.middle, 152.0, 56.0, 16.0, muted = true)
            legendPanel.atlasText(uiFont, legend.high, 296.0, 56.0, 16.0, muted = true)
            if (climate.landOnly)
                legendPanel.atlasText(uiFont, "Gray · ocean", 0.0, 83.0, 14.0, muted = true)
        }
    }

    private fun SContainer.drawWindLegend() {
        windLegendPanel = container {
            visible = false
            atlasCard(400.0, 96.0)
            atlasText(uiFont, "WIND SPEED · m/s", 16.0, 12.0, 16.0, muted = true)
            val samples = listOf(2.0, 5.0, 10.0, 20.0)
            graphics(renderer = GraphicsRenderer.SYSTEM) {
                samples.forEachIndexed { index, speed ->
                    WindGlyph.draw(this, 48.0 + index * 92, 50.0, 1.0, 0.0, speed, scale = 3.0)
                }
            }
            samples.forEachIndexed { index, speed ->
                atlasText(uiFont, if (speed == 20.0) "20+" else speed.toInt().toString(), 42.0 + index * 92, 69.0, 16.0)
            }
        }.xy(32.0, 816.0)
    }

    private fun SContainer.drawHelp() {
        helpPanel = container {
            visible = false
            helpShade = solidRect(WINDOW_WIDTH, WINDOW_HEIGHT, AtlasUi.background.withA(235))
            helpContent = container {
                atlasCard(960.0, 720.0)
                atlasText(uiFont, "Explore your world", 28.0, 28.0, 30.0)
                AtlasButton(this, uiFont, "Close", 836.0, 24.0, 96.0) { helpPanel.visible = false }
                atlasText(uiFont, "NAVIGATE", 28.0, 106.0, 17.0, muted = true)
                atlasText(uiFont, "Drag                Rotate the globe\nScroll              Descend / climb\nShift + drag    Change flight direction and tilt\nUp / Down      Tilt the camera\nN                     North-up and straight down\nF / Shift + F    Mountain / coastal flyover\nV                     Satellite view\nHome              Reset globe view\nClick                Inspect a tile\n\nSpace              Pause / resume\nLeft / Right     Change time speed\nSpeed slider    Realtime to Max (unlimited)\n1–9                  Weather and climate layers\nE                     Elevation\nP / O               Plates / seafloor age\nG                     Exact simulation cells\nTab                 Expand globe or show panels\nC / L               Clouds / sunlight\nEsc                  Close panels", 28.0, 148.0, 18.0)
                atlasText(uiFont, "CLIMATE & LANDSCAPE", 492.0, 106.0, 17.0, muted = true)
                atlasText(uiFont, "Latitude, oceans and elevation shape climate.\nMountains create rain shadows.\n\nSeasonal rain and snowmelt feed soil, rivers\nand lakes. Press 6 or 7 for annual normals.\n\nVegetation establishes over decades.\nUse Zoom to tile for a closer view.\n\nAerial terrain adds inferred detail. Tile details\nshow the simulated values.", 492.0, 148.0, 18.0)
                solidRect(904.0, 1.0, AtlasUi.line).xy(28.0, 598.0)
                atlasText(uiFont, "Landform edits rebuild the world.", 28.0, 616.0, 18.0, muted = true)
                lateinit var diagnostics: AtlasButton
                diagnostics = AtlasButton(this, uiFont, "Frame time", 692.0, 648.0, 240.0, 44.0) {
                    frameTimeLabel.visible = !frameTimeLabel.visible
                    diagnostics.selected = frameTimeLabel.visible
                }
                diagnostics.selected = frameTimeLabel.visible
            }
        }
    }

    private fun toggleHelp() {
        if (helpPanel.visible) helpPanel.visible = false else showHelp()
    }

    private fun showHelp() {
        settingsPanel.closeMenus()
        helpPanel.parent?.sendChildToFront(helpPanel)
        helpPanel.visible = true
    }

    private fun updateFrameTimeCounter(frameDeltaSeconds: Double) {
        if (frameDeltaSeconds <= 0.0) return
        smoothedFrameTimeSeconds = smoothedFrameTimeSeconds * 0.9 + frameDeltaSeconds * 0.1
        frameTimeDisplayElapsed += frameDeltaSeconds
        if (frameTimeDisplayElapsed < 0.25) return
        frameTimeDisplayElapsed %= 0.25
        val milliseconds = formatNumber(smoothedFrameTimeSeconds * 1_000.0, 1)
        frameTimeLabel.text = "Frame $milliseconds ms · ${(1.0 / smoothedFrameTimeSeconds).toInt()} FPS"
    }

    private fun updateTerrainSettings(settings: TerrainGenerationSettings) {
        terrainSettings = settings
        requestedGeneration++
        simulation.regenerate(WorldRequest(generation = requestedGeneration, terrain = settings,
            frequency = worldFrequency))
        simulation.updateControls(simulationSpeed, paused)
        selectedTile = null
        globeView?.selectTile(null)
        settingsPanel.updateCoverSummary("Rebuilding world…")
        updateSelectionInfo()
        updateSimulationStatus()
    }

    private fun acceptPresentation(snapshot: WorldPresentationSnapshot) {
        val previous = presentation
        presentation = snapshot
        val changedWorld = previous?.world !== snapshot.world
        val oldSurface = previous?.world?.surface
        val newSurface = snapshot.world.surface
        if (oldSurface != null && oldSurface.frequency != newSurface.frequency) {
            val departing = globeView
            if (departing?.hasFrame == true) {
                departing.stopRefinement()
                previousGlobe?.close()
                previousGlobe = departing
            } else departing?.close()
            globeView = null
        }
        if (globeView == null) {
            val globe = GlobeMapView(mapViewport, snapshot.world.surface, this) {
                previousGlobe?.close()
                previousGlobe = null
            }
            globeView = globe
            globe.resize(mapViewport.unscaledSize.width, mapViewport.unscaledSize.height, layoutPixelScale)
            globe.showTileGrid(tileGrid)
        }
        updateGlobe(snapshot)
        if (changedWorld) settingsPanel.updateCoverSummary(snapshot.world.landCoverSummary())
        updateSelectionInfo()
    }

    private fun selectSurfaceTile(tile: Int) {
        if (presentation?.progress?.generation != requestedGeneration) return
        selectedTile = tile
        showSidebar(true)
        globeView?.selectTile(tile)
        updateSelectionInfo()
    }

    private fun scenicView(coast: Boolean = false, satellite: Boolean = false) {
        val globe = globeView ?: return
        if (!(if (coast) globe.coastalFlyover() else globe.mountainFlyover(satellite))) return
        if (tileGrid) toggleTileGrid()
        if (baseLayer != GlobeLayer.Physical) selectLayer(GlobeLayer.Physical)
    }

    private fun homeView() {
        globeView?.home()
    }

    private fun toggleTileGrid() {
        tileGrid = !tileGrid
        gridButton.selected = tileGrid
        globeView?.showTileGrid(tileGrid)
        refreshLayerButtons()
    }

    private fun updateSelectionInfo() {
        tileInspector.update(presentation, requestedGeneration, selectedTile, showElevation)
    }

    private fun toggleLayer(layer: ClimateLayer) {
        if (layer == ClimateLayer.WIND) {
            showWind = !showWind
            refreshLayerButtons()
            refreshLegend()
            refreshOverlays()
        } else selectLayer(GlobeLayer.Climate(layer))
    }

    private fun toggleGeology(layer: GeologyLayer) = selectLayer(GlobeLayer.Geology(layer))

    private fun toggleElevation() = selectLayer(GlobeLayer.Elevation)

    private fun selectLayer(layer: GlobeLayer) {
        baseLayer = if (layer == baseLayer) GlobeLayer.Physical else layer
        refreshLayerButtons()
        refreshLegend()
        refreshOverlays()
        updateSelectionInfo()
    }

    private fun toggleViewingMode() {
        viewingMode = !viewingMode
        viewButton.selected = viewingMode
        viewButton.caption.text = if (viewingMode) "Show panels" else "Expand globe"
        layoutWidth = 0.0
        layoutWindow()
    }

    private fun toggleClouds() {
        cloudOverlay = !cloudOverlay
        refreshLayerButtons()
        refreshOverlays()
    }

    private fun toggleSunlight() {
        solarLighting = !solarLighting
        refreshLayerButtons()
        refreshOverlays()
    }

    private fun updateGlobe(snapshot: WorldPresentationSnapshot) {
        globeView?.atmosphere(cloudOverlay, solarLighting && liveSunlight)
        globeView?.update(snapshot, baseLayer, showWind)
    }

    private fun refreshOverlays() {
        val snapshot = presentation ?: return
        updateGlobe(snapshot)
    }

    private fun SContainer.drawControls() {
        container {
            headerBackground = atlasCard(1400.0, 62.0)
            atlasText(uiFont, "Terra", 17.0, 11.0, 29.0).color = AtlasUi.accent
        }.xy(20.0, 16.0)
        headerActions = container {
            pauseButton = AtlasButton(this, uiFont, "Pause", 0.0, 5.0, 86.0, 36.0) { togglePause() }
            pauseLabel = pauseButton.caption
            speedLabel = atlasText(uiFont, simulationSpeed.label, 102.0, 0.0, 14.0)
            speedSlider = uiSlider(value = simulationSpeed.sliderPosition, min = 0.0,
                max = SimulationSpeed.SLIDER_STEPS, step = 0.0001, decimalPlaces = 4,
                size = Size(190.0, 27.0)) { showTooltip = false }.xy(102.0, 18.0)
            speedSlider.onChange.add { if (!syncingSpeedSlider) selectSpeed(SimulationSpeed.fromSliderPosition(it)) }
            AtlasButton(this, uiFont, "Home", 304.0, 5.0, 64.0, 36.0) { homeView() }
            AtlasButton(this, uiFont, "Settings", 374.0, 5.0, 82.0, 36.0) { settingsPanel.toggle() }
            AtlasButton(this, uiFont, "Help", 462.0, 5.0, 55.0, 36.0) { toggleHelp() }
            AtlasButton(this, uiFont, "Flyover", 523.0, 5.0, 86.0, 36.0) { scenicView() }
            viewButton = AtlasButton(this, uiFont, "Expand globe", 616.0, 5.0, 110.0, 36.0) { toggleViewingMode() }
        }
        layerPanel = container {
            sidebarBackground = atlasCard(400.0, 768.0)
            listOf("Map layers", "Tile details").forEachIndexed { index, name ->
                sidebarTabs += AtlasButton(this, uiFont, name, 16 + index * 184.0, 16.0, 176.0) { showSidebar(index == 1) }
            }
            layerContent = container {
                atlasText(uiFont, "Terrain", 20.0, 4.0, 16.0, muted = true)
                AtlasButton(this, uiFont, "Physical globe", 252.0, -5.0, 128.0, 29.0) {
                    selectLayer(GlobeLayer.Physical)
                }
                elevationButton = AtlasButton(this, uiFont, "E  Elevation", 20.0, 31.0, 112.0, 37.0) {
                    toggleElevation()
                }
                geologyButtons[GeologyLayer.PLATES] =
                    AtlasButton(this, uiFont, "P  Plates", 144.0, 31.0, 112.0, 37.0) { toggleGeology(GeologyLayer.PLATES) }
                geologyButtons[GeologyLayer.SEAFLOOR_AGE] =
                    AtlasButton(this, uiFont, "O  Seafloor age", 268.0, 31.0, 112.0, 37.0) { toggleGeology(GeologyLayer.SEAFLOOR_AGE) }
                atlasText(uiFont, "Climate normals", 20.0, 83.0, 16.0, muted = true)
                listOf(ClimateLayer.ANNUAL_PRECIPITATION to "6  Annual precip.",
                    ClimateLayer.ANNUAL_TEMPERATURE to "7  Annual mean °C").forEachIndexed { index, (layer, label) ->
                    layerButtons[layer] = AtlasButton(this, uiFont, label, 20 + index * 184.0, 110.0, 176.0, 37.0) {
                        toggleLayer(layer)
                    }
                }
                atlasText(uiFont, "Current conditions", 20.0, 163.0, 16.0, muted = true)
                listOf(ClimateLayer.HUMIDITY to "1  Humidity", ClimateLayer.PRECIPITATION to "3  Rain rate",
                    ClimateLayer.PRESSURE to "4  Pressure", ClimateLayer.TEMPERATURE to "5  Temperature")
                    .forEachIndexed { index, (layer, label) ->
                        layerButtons[layer] = AtlasButton(this, uiFont, label, 20 + index % 2 * 184.0,
                            190 + index / 2 * 43.0, 176.0, 37.0) { toggleLayer(layer) }
                }
                listOf(ClimateLayer.CLOUDS to "2  Clouds", ClimateLayer.WIND to "9  Wind", ClimateLayer.DAY_NIGHT to "8  Light")
                    .forEachIndexed { index, (layer, label) ->
                        layerButtons[layer] = AtlasButton(this, uiFont, label, 20 + index * 124.0,
                            276.0, 112.0, 37.0) { toggleLayer(layer) }
                    }
                atlasText(uiFont, "Hydrology", 20.0, 324.0, 16.0, muted = true)
                listOf(ClimateLayer.SOIL_MOISTURE to "J  Soil moisture", ClimateLayer.ANNUAL_RUNOFF to "K  Annual runoff")
                    .forEachIndexed { index, (layer, label) ->
                        layerButtons[layer] = AtlasButton(this, uiFont, label, 20 + index * 184.0,
                            350.0, 176.0, 37.0) { toggleLayer(layer) }
                    }
            }.xy(0.0, 80.0)
            inspectorHost = container { visible = false }.xy(0.0, 80.0)
        }
        showSidebar(false)
        refreshLayerButtons(); refreshSpeedButtons()
    }

    private fun showSidebar(inspect: Boolean) {
        inspecting = inspect
        layerContent.visible = !inspect
        inspectorHost.visible = inspect
        if (::legendPanel.isInitialized) legendPanel.visible = !viewingMode && !inspect
        sidebarTabs.forEachIndexed { index, button -> button.selected = (index == 1) == inspect }
    }

    private fun refreshLayerButtons() {
        layerButtons.forEach { (layer, button) ->
            button.selected = if (layer == ClimateLayer.WIND) showWind else baseLayer == GlobeLayer.Climate(layer)
        }
        geologyButtons.forEach { (layer, button) -> button.selected = geologyLayer == layer }
        elevationButton.selected = showElevation
        val physical = baseLayer == GlobeLayer.Physical && !tileGrid
        cloudButton.enabled = physical
        sunlightButton.enabled = physical
        cloudButton.selected = cloudOverlay
        sunlightButton.selected = solarLighting
    }

    private fun selectSpeed(speed: SimulationSpeed) {
        simulationSpeed = speed
        simulation.updateControls(speed, paused)
        refreshSpeedButtons()
        refreshOverlays()
    }

    private fun cycleSpeed(direction: Int) {
        val speeds = SimulationSpeed.entries
        val current = speeds.indices.minBy {
            kotlin.math.abs(speeds[it].sliderPosition - simulationSpeed.sliderPosition)
        }
        selectSpeed(speeds[(current + direction).coerceIn(0, speeds.size - 1)])
    }

    private fun refreshSpeedButtons() {
        if (::speedLabel.isInitialized) speedLabel.text = simulationSpeed.label
        if (::speedSlider.isInitialized) {
            syncingSpeedSlider = true
            speedSlider.value = simulationSpeed.sliderPosition
            syncingSpeedSlider = false
        }
    }

    private fun togglePause() {
        paused = !paused
        simulation.updateControls(simulationSpeed, paused)
        pauseLabel.text = if (paused) "Resume" else "Pause"
        pauseButton.selected = paused
        refreshOverlays()
    }

}
