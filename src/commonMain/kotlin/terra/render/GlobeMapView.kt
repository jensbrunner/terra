package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.bitmap.slice
import korlibs.korge.view.Container
import korlibs.korge.view.image
import korlibs.korge.view.xy
import kotlinx.coroutines.CloseableCoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.DelicateCoroutinesApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.newSingleThreadContext
import kotlinx.coroutines.withContext
import terra.climate.YEAR_SECONDS
import terra.simulation.PlanetTime
import terra.simulation.SimulationSpeed
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.PlanetScale
import terra.world.PhysicalGeography
import terra.world.Vector3
import terra.world.coordinate
import kotlin.math.*
import kotlin.time.TimeSource

private const val HOME_LONGITUDE = 0.72
private const val HOME_LATITUDE = 0.25

/** Camera changes are immediate on the globe shader. Preparation only observes committed snapshots. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class GlobeMapView(
    parent: Container, private val surface: IcosphereSurface, private val scope: CoroutineScope,
    private val onFirstFrame: () -> Unit
) {
    private val planet = PlanetSurfaceView(surface).also { parent.addChild(it); it.visible = false }
    private val globe = GlobeSurfaceView(surface).also { parent.addChild(it); it.visible = false }
    private val raster = GlobeRaster(surface)
    private val fields by lazy { GlobeFields(surface) }
    private var texture = Bitmap32(1, 1, premultiplied = true)
    private val image = parent.image(texture) { smoothing = false; visible = false }

    private val windView = GlobeWindView(surface).also { parent.addChild(it.view); it.view.visible = false }

    private data class FieldRequest(val layer: GlobeLayer, val snapshot: WorldPresentationSnapshot) {
        fun matches(other: FieldRequest): Boolean {
            if (layer != other.layer) return false
            val a = snapshot
            val b = other.snapshot
            return when (layer) {
                GlobeLayer.Physical -> a.world === b.world && a.drainage === b.drainage &&
                    a.weather.landscapeWeatherKey == b.weather.landscapeWeatherKey
                GlobeLayer.Elevation -> a.world.geography === b.world.geography
                is GlobeLayer.Climate -> when (layer.field) {
                    ClimateLayer.ANNUAL_RUNOFF, ClimateLayer.SOIL_MOISTURE ->
                        a.weather === b.weather && a.world.geography === b.world.geography
                    else -> if (layer.field.usesClimateNormals) a.weather.normals === b.weather.normals
                        else a.weather === b.weather
                }
                is GlobeLayer.Geology -> a.tectonics === b.tectonics && a.world.geography === b.world.geography
            }
        }
    }

    private sealed class Atlas(val request: FieldRequest) {
        class Planet(request: FieldRequest, val fields: PhysicalGlobeFields) : Atlas(request)
        class Map(request: FieldRequest, val bitmap: Bitmap32) : Atlas(request)
    }
    private data class Frame(
        val fields: FieldRequest, val camera: GlobeProjection, val viewport: GlobeViewport,
        val selection: Int?, val grid: Boolean, val wind: Boolean, val range: Double, val tilt: Double, val heading: Double, val lens: Double,
        val flight: PlanetCamera? = null
    )

    private var pending: Frame? = null
    private var active: Frame? = null
    private var displayed: Frame? = null
    val hasFrame get() = displayed != null
    private var renderJob: Job? = null
    private data class RegionKey(val generation: Long, val geography: PhysicalGeography, val centre: Vector3)
    private var regionalWorker: CloseableCoroutineDispatcher? = null
    private var regionalJob: Job? = null
    private var regionalRequest: RegionKey? = null
    private var regionalResult: Pair<RegionKey, RegionalLandscape>? = null
    private var regionalOpacity = 0.0
    private var regionalBuildSeconds = 0.45
    private var regionalCheckSeconds = 0.15
    private val geographyStepYears = IcosphereSurface.stepYears(surface.frequency)
    private var physicalAtlas: Atlas.Planet? = null
    private var analyticalAtlas: Atlas.Map? = null
    private var onGlobe: Atlas.Map? = null
    private var presentation: WorldPresentationSnapshot? = null
    private var layer: GlobeLayer = GlobeLayer.Physical
    private var wind = false
    private var selection: Int? = null
    private var tileGrid = false
    private var clouds = false
    private var solar = false
    private var viewportWidth = 0.0
    private var viewportHeight = 0.0
    private var pixelsPerUnit = 1.0
    private var interacting = false
    private var zoom = 1.0
    private var range = PlanetCamera.homeRange
    private var tilt = 0.0
    private var heading = 0.0
    private var lens = 1.0
    private var desiredRange = range
    private data class ZoomAnchor(val point: Vector3, val x: Double, val y: Double)
    private var zoomAnchor: ZoomAnchor? = null
    private var mountainSite: Pair<PhysicalGeography, MountainFlyover>? = null
    private var longitude = HOME_LONGITUDE
    private var latitude = HOME_LATITUDE
    private var camera = GlobeProjection(longitude, latitude)

    fun selectTile(tile: Int?) {
        if (selection == tile) return
        selection = tile
        render()
    }

    fun showTileGrid(value: Boolean) {
        if (tileGrid == value) return
        tileGrid = value
        render()
    }

    fun atmosphere(clouds: Boolean, solar: Boolean) {
        if (this.clouds == clouds && this.solar == solar) return
        this.clouds = clouds
        this.solar = solar
        render()
    }

    fun update(snapshot: WorldPresentationSnapshot, layer: GlobeLayer, wind: Boolean) {
        val previous = presentation
        val changed = previous == null || !FieldRequest(this.layer, previous).matches(FieldRequest(layer, snapshot)) ||
            this.wind != wind || (wind && previous.weather !== snapshot.weather) ||
            (solar && (previous.weather !== snapshot.weather || previous.progress.deepTime != snapshot.progress.deepTime))
        if (previous != null && previous.progress.generation != snapshot.progress.generation) {
            cancelRegionalWork()
            regionalResult = null
            regionalOpacity = 0.0
        }
        presentation = snapshot
        this.layer = layer
        this.wind = wind
        if (changed || (clouds && previous.progress.deepTime != snapshot.progress.deepTime)) render()
    }

    fun resize(width: Double, height: Double, pixelScale: Double) {
        if (viewportWidth == width && viewportHeight == height && pixelsPerUnit == pixelScale) return
        viewportWidth = width
        viewportHeight = height
        pixelsPerUnit = pixelScale.coerceAtLeast(0.25)
        render()
    }

    fun home() {
        zoom = 1.0
        setRange(PlanetCamera.homeRange)
        tilt = 0.0
        heading = 0.0
        lens = 1.0
        longitude = HOME_LONGITUDE
        latitude = HOME_LATITUDE
        updateCamera()
        render()
    }

    fun coastalFlyover(): Boolean {
        val snapshot = presentation ?: return false
        val view = CoastalFlyover.find(snapshot.world) ?: return false
        showScenicView(ScenicView(view.projection, CoastalFlyover.ALTITUDE, CoastalFlyover.TILT, view.heading))
        return true
    }

    fun mountainFlyover(satellite: Boolean): Boolean {
        val snapshot = presentation ?: return false
        val geography = snapshot.world.geography
        val geometry = physicalAtlas?.takeIf { it.request.snapshot.world.geography === geography }?.fields
        val view = mountainSite?.takeIf { it.first === geography }?.second
            ?: MountainFlyover.find(snapshot, geometry) ?: return false
        if (geometry != null) mountainSite = geography to view
        showScenicView(if (satellite) view.satellite() else view.aircraft())
        return true
    }

    private fun showScenicView(view: ScenicView) {
        val coordinate = view.projection.forward.coordinate()
        longitude = coordinate.longitudeRadians
        latitude = coordinate.latitudeRadians
        setRange(view.range)
        tilt = view.tilt
        heading = view.heading
        lens = view.lens
        updateCamera()
        render()
    }

    fun focus(tile: Int) {
        val coordinate = surface.coordinate(tile)
        longitude = coordinate.longitudeRadians
        latitude = coordinate.latitudeRadians
        zoom = maxOf(zoom, 3.2)
        setRange(minOf(range, 710.0))
        tilt = 0.0
        heading = 0.0
        lens = 1.0
        updateCamera()
        render()
    }

    fun lookAround(tiltDegrees: Double, headingDegrees: Double = 0.0) {
        if (!physicalView) return
        zoomAnchor = null
        tilt = (tilt + tiltDegrees * PI / 180).coerceIn(0.0, 85 * PI / 180)
        heading = (heading + headingDegrees * PI / 180) % (2 * PI)
        render()
    }

    fun level() {
        if (tilt == 0.0 && heading == 0.0) return
        zoomAnchor = null
        tilt = 0.0
        heading = 0.0
        render()
    }

    fun rotateBy(dx: Double, dy: Double) {
        if (dx == 0.0 && dy == 0.0) return
        if (physicalView) {
            zoomAnchor = null
            val pose = displayed?.flight
            val correction = if (pose != null) {
                val from = pose.pointAt(pose.width / 2, pose.height / 2)
                val to = pose.pointAt(pose.width / 2 - dx, pose.height / 2 - dy)
                if (from != null && to != null) from.cross(to).cross(camera.forward) else null
            } else null
            val scale = minOf(0.008, range / (PlanetCamera.focalLength(viewportWidth, viewportHeight)
                .coerceAtLeast(1.0) * PLANET_RADIUS_KM))
            val fallback = camera.right * (-dx * scale) + camera.up * (dy * scale)
            target((camera.forward + (correction ?: fallback)).normalized())
        } else {
            longitude = (longitude - dx * 0.006 / zoom) % (2 * PI)
            latitude = (latitude + dy * 0.006 / zoom).coerceIn(-PI / 2, PI / 2)
            updateCamera()
        }
        render()
    }

    fun zoomBy(factor: Double, screenX: Double, screenY: Double) {
        if (physicalView) {
            val next = (desiredRange / factor).coerceIn(FLIGHT_CLEARANCE_KM, PlanetCamera.homeRange * 2.8)
            if (next == desiredRange) return
            if (zoomAnchor?.let { abs(it.x - screenX) < 2 && abs(it.y - screenY) < 2 } != true)
                zoomAnchor = displayed?.flight?.pointAt(screenX, screenY)?.let { ZoomAnchor(it, screenX, screenY) }
            desiredRange = next
            return
        }
        val next = (zoom * factor).coerceIn(0.45, 8.0)
        if (next == zoom) return
        val frame = displayed
        val anchor = frame?.viewport?.pointAt(frame.camera, screenX, screenY)
        val radius = GlobeViewport.fit(viewportWidth, viewportHeight, next, pixelsPerUnit, interacting).radius
        if (anchor != null) {
            val x = (screenX - viewportWidth * 0.5) / radius
            val y = (viewportHeight * 0.5 - screenY) / radius
            val squaredDepth = 1 - x * x - y * y
            if (squaredDepth > 0) {
                val depth = sqrt(squaredDepth)
                val polarAngle = asin((anchor.z / hypot(y, depth)).coerceIn(-1.0, 1.0))
                val inclination = atan2(y, depth)
                val primaryLatitude = polarAngle - inclination
                val reflectedLatitude = (if (polarAngle >= 0) PI - polarAngle else -PI - polarAngle) - inclination
                // Close to a pole there can be two north-up solutions. Keep the current branch.
                latitude = if (reflectedLatitude in -PI / 2..PI / 2 &&
                    abs(reflectedLatitude - latitude) < abs(primaryLatitude - latitude)) reflectedLatitude
                else primaryLatitude.coerceIn(-PI / 2, PI / 2)
                longitude = atan2(anchor.y, anchor.x) - atan2(x, depth * cos(latitude) - y * sin(latitude))
                updateCamera()
            }
        }
        zoom = next
        render()
    }

    fun advanceCamera(seconds: Double, speed: SimulationSpeed, paused: Boolean) {
        val yearsPerSecond = if (paused) 0.0 else
            (speed.simulatedSecondsPerRealSecond?.div(YEAR_SECONDS) ?: Double.POSITIVE_INFINITY)
        advanceRegion(seconds, yearsPerSecond)
        if (!physicalView || range == desiredRange) return
        val delta = ln(desiredRange / range)
        range = if (abs(delta) <= 0.002) desiredRange else range * exp(delta * (1 - exp(-17 * seconds)))
        val anchor = zoomAnchor
        val atlas = physicalAtlas
        if (anchor != null && atlas != null) {
            // Correct the geographic target against the displayed terrain during the descent.
            for (iteration in 0..1) {
                val pose = flightCamera(camera, viewportWidth, viewportHeight, range, tilt, atlas, heading, lens)
                val hit = pose.pointAt(anchor.x, anchor.y) ?: break
                val correction = hit.cross(anchor.point).cross(camera.forward)
                if (correction.length() < 1e-9) break
                target((camera.forward + correction).normalized())
            }
        }
        if (range == desiredRange) zoomAnchor = null
        render()
    }

    @OptIn(DelicateCoroutinesApi::class)
    private fun advanceRegion(seconds: Double, yearsPerSecond: Double) {
        val geographyLifetime = geographyStepYears / yearsPerSecond
        val atlas = physicalAtlas
        val current = presentation
        val eligible = physicalView && range < 170.0 && geographyLifetime >= maxOf(1.8, 4 * regionalBuildSeconds)
        val result = regionalResult
        val resultMatches = result != null && current?.progress?.generation == result.first.generation &&
            current.world.geography === result.first.geography
        val targetOpacity = if (eligible && resultMatches) 1.0 else 0.0
        val nextOpacity = regionalOpacity + (targetOpacity - regionalOpacity).coerceIn(-seconds * 3.6, seconds * 3.6)
        if (nextOpacity != regionalOpacity) {
            regionalOpacity = nextOpacity
            render()
        }
        if (!eligible || atlas == null || current == null) {
            cancelRegionalWork()
            return
        }
        regionalCheckSeconds += seconds
        if (interacting || range != desiredRange || regionalCheckSeconds < 0.15) return
        regionalCheckSeconds = 0.0
        val input = atlas.request.snapshot
        if (input.progress.generation != current.progress.generation || input.world.geography !== current.world.geography) {
            cancelRegionalWork()
            return
        }
        val frame = displayed ?: return
        if (frame.flight == null) return
        val pose = PlanetCamera(frame.camera, frame.flight.width, frame.flight.height, frame.range, frame.tilt,
            atlas.fields, frame.heading, frame.lens)
        val point = pose.pointAt(pose.width * 0.5, pose.height * 0.5) ?: pose.zenith
        val existing = regionalRequest
        val centre = Vector3(round(point.x * 65), round(point.y * 65), round(point.z * 65)).normalized()
        val request = RegionKey(input.progress.generation, input.world.geography, centre)
        if (existing == request) return
        if (regionalResult?.first == request) {
            regionalRequest = request
            regionalJob?.cancel()
            return
        }
        if (regionalJob?.isCompleted == false) {
            cancelRegionalWork()
            return
        }
        val time = current.progress.time
        val yearsUntilStep = geographyStepYears - time.years % geographyStepYears -
            time.millisOfYear.toDouble() / PlanetTime.MILLIS_PER_YEAR
        if (yearsUntilStep / yearsPerSecond < 2 * regionalBuildSeconds) return
        val coordinate = centre.coordinate()
        val projection = GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
        val anchor = surface.tileAtVector(centre.x, centre.y, centre.z)
        val dispatcher = regionalWorker ?: newSingleThreadContext("Terra landscape").also { regionalWorker = it }
        regionalRequest = request
        regionalJob = scope.launch {
            val start = TimeSource.Monotonic.markNow()
            val landscape = withContext(dispatcher) {
                buildRegionalLandscape(projection, atlas.fields, input, anchor) { ensureActive() }
            }
            regionalBuildSeconds = start.elapsedNow().inWholeNanoseconds / 1e9
            if (regionalRequest == request && presentation?.progress?.generation == request.generation &&
                presentation?.world?.geography === request.geography) {
                regionalResult = request to landscape
                regionalOpacity = 0.0
            }
        }
    }

    private fun matchingRegion(atlas: Atlas.Planet): RegionalLandscape? {
        if (regionalOpacity <= 0.0 || range >= 205.0) return null
        val (key, landscape) = regionalResult ?: return null
        val input = atlas.request.snapshot
        return landscape.takeIf { key.generation == input.progress.generation && key.geography === input.world.geography }
    }

    private fun flightCamera(
        projection: GlobeProjection, width: Double, height: Double, range: Double, tilt: Double,
        atlas: Atlas.Planet, heading: Double, lens: Double
    ) = PlanetCamera(projection, width, height, range, tilt, atlas.fields, heading, lens, matchingRegion(atlas), regionalOpacity)

    private fun setRange(value: Double) {
        range = value
        desiredRange = value
        zoomAnchor = null
    }

    fun setInteracting(value: Boolean) {
        if (interacting == value) return
        interacting = value
        if (needsExactRaster || physicalView) render()
    }

    fun tileAt(screenX: Double, screenY: Double): Int? {
        val frame = displayed ?: return null
        if (frame.fields.snapshot.progress.generation != presentation?.progress?.generation) return null
        val point = (if (frame.flight != null) frame.flight.pointAt(screenX, screenY)
            else frame.viewport.pointAt(frame.camera, screenX, screenY)) ?: return null
        return surface.tileAtVector(point.x, point.y, point.z)
    }

    fun scaleAtCenterKm(screenWidth: Double): Double? {
        val frame = displayed ?: return null
        val flight = frame.flight
        if (flight != null) {
            val y = flight.height / 2
            val a = flight.pointAt((flight.width - screenWidth) / 2, y) ?: return null
            val b = flight.pointAt((flight.width + screenWidth) / 2, y) ?: return null
            return atan2(a.cross(b).length(), a.dot(b)) * PLANET_RADIUS_KM
        }
        val view = frame.viewport
        return 2 * asin((screenWidth / (2 * view.radius)).coerceAtMost(1.0)) * PlanetScale.RADIUS_METRES / 1000
    }

    val clearanceKm get() = displayed?.flight?.clearance

    private fun cancelRegionalWork() {
        regionalRequest = null
        regionalJob?.cancel()
    }

    fun stopRefinement() {
        cancelRegionalWork()
        regionalWorker?.close()
        regionalWorker = null
    }

    fun close() {
        pending = null
        renderJob?.cancel()
        stopRefinement()
        planet.removeFromParent()
        globe.removeFromParent()
        image.removeFromParent()
        windView.view.removeFromParent()
    }

    private val physicalView get() = !tileGrid && layer == GlobeLayer.Physical
    private val needsExactRaster get() = tileGrid || layer is GlobeLayer.Geology

    private fun target(point: Vector3) {
        val coordinate = point.coordinate()
        longitude = coordinate.longitudeRadians
        latitude = coordinate.latitudeRadians
        updateCamera()
    }

    private fun updateCamera() {
        camera = GlobeProjection(longitude, latitude)
    }

    private fun currentFrame(): Frame? {
        val snapshot = presentation ?: return null
        if (viewportWidth <= 0 || viewportHeight <= 0) return null
        val viewport = GlobeViewport.fit(viewportWidth, viewportHeight, zoom, pixelsPerUnit, interacting)
        return Frame(FieldRequest(layer, snapshot), camera, viewport, selection, tileGrid, wind, range, tilt, heading, lens)
    }

    private fun render() {
        val frame = currentFrame() ?: return
        if (!needsExactRaster) {
            val cached = if (layer == GlobeLayer.Physical) physicalAtlas else analyticalAtlas
            if (cached?.request?.layer == layer) {
                publishAtlas(cached, frame)
                if (cached.request.matches(frame.fields)) {
                    pending = null
                    return
                }
            }
            if (active?.let { !it.grid && it.fields.matches(frame.fields) } == true) {
                pending = null
                return
            }
        }
        pending = frame
        if (renderJob?.isActive == true) return
        renderJob = scope.launch {
            while (true) {
                val request = pending ?: break
                pending = null
                active = request
                if (request.grid || request.fields.layer is GlobeLayer.Geology) {
                    val source = withContext(Dispatchers.Default) { drawExact(request) }
                    if (needsExactRaster && layer == request.fields.layer &&
                        presentation?.progress?.generation == request.fields.snapshot.progress.generation)
                        publishExact(source, request)
                } else {
                    val atlas = withContext(Dispatchers.Default) {
                        val field = request.fields
                        if (field.layer == GlobeLayer.Physical) Atlas.Planet(field, fields.physical(field.snapshot))
                        else Atlas.Map(field, fields.analytical(field.snapshot, field.layer))
                    }
                    when (atlas) {
                        is Atlas.Planet -> physicalAtlas = atlas
                        is Atlas.Map -> analyticalAtlas = atlas
                    }
                    if (!needsExactRaster && layer == request.fields.layer &&
                        presentation?.progress?.generation == request.fields.snapshot.progress.generation)
                        currentFrame()?.let { publishAtlas(atlas, it) }
                }
                active = null
            }
        }
    }

    private fun publishAtlas(atlas: Atlas, frame: Frame) {
        val snapshot = if (atlas.request.matches(frame.fields)) frame.fields.snapshot else atlas.request.snapshot
        val flight = when (atlas) {
            is Atlas.Planet -> flightCamera(frame.camera, frame.viewport.viewWidth, frame.viewport.viewHeight,
                frame.range, frame.tilt, atlas, frame.heading, frame.lens).also { pose ->
                planet.present(atlas.fields, pose, frame.selection, clouds && !snapshot.progress.deepTime,
                    if (solar && !snapshot.progress.deepTime) snapshot.weather.sunDirection() else null,
                    pixelsPerUnit, interacting || range != desiredRange, matchingRegion(atlas), regionalOpacity)
            }
            is Atlas.Map -> {
                if (onGlobe !== atlas) {
                    globe.present(atlas.bitmap)
                    onGlobe = atlas
                }
                globe.point(frame.camera, frame.viewport, frame.selection)
                null
            }
        }
        planet.visible = flight != null
        globe.visible = flight == null
        image.visible = false
        val published = frame.copy(fields = FieldRequest(atlas.request.layer, snapshot), flight = flight)
        updateWind(published)
        showFrame(published)
    }

    private fun updateWind(frame: Frame) {
        windView.view.visible = frame.wind
        if (frame.wind) windView.point(frame.camera, frame.viewport, frame.fields.snapshot.weather, frame.flight)
    }

    private fun drawExact(frame: Frame): Bitmap32 {
        val view = frame.viewport
        val field = frame.fields
        raster.resize(view.pixelWidth, view.pixelHeight, view.radiusPixels)
        raster.draw(frame.camera, field.snapshot, field.layer, frame.selection, frame.grid)
        return raster.bitmap
    }

    private fun publishExact(source: Bitmap32, frame: Frame) {
        val view = frame.viewport
        val resized = source.width != texture.width || source.height != texture.height
        if (resized) texture = Bitmap32(source.width, source.height, premultiplied = true)
        texture.lock { source.ints.copyInto(texture.ints) }
        if (resized) image.bitmap = texture.slice()
        image.xy(view.left, view.top)
        image.scaleX = 1 / view.scale
        image.scaleY = 1 / view.scale
        image.visible = true
        image.invalidateRender()
        globe.visible = false
        planet.visible = false
        updateWind(frame)
        showFrame(frame)
    }

    private fun showFrame(frame: Frame) {
        val first = displayed == null
        displayed = frame
        if (first) onFirstFrame()
    }
}
