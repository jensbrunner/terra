package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.bitmap.slice
import korlibs.korge.view.Container
import korlibs.korge.view.image
import korlibs.korge.view.xy
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.PlanetScale
import kotlin.math.*

private const val HOME_LONGITUDE = 0.72
private const val HOME_LATITUDE = 0.25

/** Camera changes are immediate on the globe shader. Preparation only observes committed snapshots. */
internal class GlobeMapView(
    parent: Container, private val surface: IcosphereSurface, private val scope: CoroutineScope,
    private val onFirstFrame: () -> Unit
) {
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

    private data class Atlas(val request: FieldRequest, val bitmap: Bitmap32)
    private data class Frame(
        val fields: FieldRequest, val camera: GlobeProjection, val viewport: GlobeViewport,
        val selection: Int?, val grid: Boolean, val wind: Boolean
    )

    private var pending: Frame? = null
    private var active: Frame? = null
    private var displayed: Frame? = null
    val hasFrame get() = displayed != null
    private var renderJob: Job? = null
    private var physicalAtlas: Atlas? = null
    private var analyticalAtlas: Atlas? = null
    private var onGlobe: Atlas? = null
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
        longitude = HOME_LONGITUDE
        latitude = HOME_LATITUDE
        updateCamera()
        render()
    }

    fun focus(tile: Int) {
        val coordinate = surface.coordinate(tile)
        longitude = coordinate.longitudeRadians
        latitude = coordinate.latitudeRadians
        zoom = maxOf(zoom, 3.2)
        updateCamera()
        render()
    }

    fun rotateBy(dx: Double, dy: Double) {
        if (dx == 0.0 && dy == 0.0) return
        longitude = (longitude - dx * 0.006 / zoom) % (2 * PI)
        latitude = (latitude + dy * 0.006 / zoom).coerceIn(-PI / 2, PI / 2)
        updateCamera()
        render()
    }

    fun zoomBy(factor: Double, screenX: Double, screenY: Double) {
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

    fun setInteracting(value: Boolean) {
        if (interacting == value) return
        interacting = value
        if (needsExactRaster) render()
    }

    fun tileAt(screenX: Double, screenY: Double): Int? {
        val frame = displayed ?: return null
        if (frame.fields.snapshot.progress.generation != presentation?.progress?.generation) return null
        val point = frame.viewport.pointAt(frame.camera, screenX, screenY) ?: return null
        return surface.tileAtVector(point.x, point.y, point.z)
    }

    fun scaleAtCenterKm(screenWidth: Double): Double? {
        val view = displayed?.viewport ?: return null
        return 2 * asin((screenWidth / (2 * view.radius)).coerceAtMost(1.0)) * PlanetScale.RADIUS_METRES / 1000
    }

    fun close() {
        pending = null
        renderJob?.cancel()
        globe.removeFromParent()
        image.removeFromParent()
        windView.view.removeFromParent()
    }

    private val needsExactRaster get() = tileGrid || layer is GlobeLayer.Geology

    private fun updateCamera() {
        camera = GlobeProjection(longitude, latitude)
    }

    private fun currentFrame(): Frame? {
        val snapshot = presentation ?: return null
        if (viewportWidth <= 0 || viewportHeight <= 0) return null
        val viewport = GlobeViewport.fit(viewportWidth, viewportHeight, zoom, pixelsPerUnit, interacting)
        return Frame(FieldRequest(layer, snapshot), camera, viewport, selection, tileGrid, wind)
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
            } else if (globe.visible) {
                // Keep the last coherent atlas responsive while the requested layer is being prepared.
                pointGlobe(frame)
                updateWind(frame)
                displayed = displayed?.copy(camera = frame.camera, viewport = frame.viewport)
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
                    val bitmap = withContext(Dispatchers.Default) {
                        val field = request.fields
                        if (field.layer == GlobeLayer.Physical) fields.physical(field.snapshot)
                        else fields.analytical(field.snapshot, field.layer)
                    }
                    val atlas = Atlas(request.fields, bitmap)
                    if (atlas.request.layer == GlobeLayer.Physical) physicalAtlas = atlas else analyticalAtlas = atlas
                    if (!needsExactRaster && layer == request.fields.layer &&
                        presentation?.progress?.generation == request.fields.snapshot.progress.generation)
                        currentFrame()?.let { publishAtlas(atlas, it) }
                }
                active = null
            }
        }
    }

    private fun pointGlobe(frame: Frame) {
        val snapshot = frame.fields.snapshot
        globe.point(frame.camera, frame.viewport, frame.selection,
            clouds && !snapshot.progress.deepTime,
            if (solar && !snapshot.progress.deepTime) snapshot.weather.sunDirection() else null)
    }

    private fun publishAtlas(atlas: Atlas, frame: Frame) {
        if (onGlobe !== atlas) {
            globe.present(atlas.bitmap, atlas.request.layer == GlobeLayer.Physical)
            onGlobe = atlas
        }
        pointGlobe(frame)
        globe.visible = true
        image.visible = false
        updateWind(frame)
        showFrame(frame.copy(fields = atlas.request))
    }

    private fun updateWind(frame: Frame) {
        windView.view.visible = frame.wind
        if (frame.wind) windView.point(frame.camera, frame.viewport, frame.fields.snapshot.weather)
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
        updateWind(frame)
        showFrame(frame)
    }

    private fun showFrame(frame: Frame) {
        val first = displayed == null
        displayed = frame
        if (first) onFirstFrame()
    }
}
