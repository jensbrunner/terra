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
import kotlin.math.PI

private const val HOME_LONGITUDE = 0.72
private const val HOME_LATITUDE = 0.25

/** Fits the globe into the map viewport and keeps rasterization and picking on the same camera. */
internal class GlobeMapView(parent: Container, private val surface: IcosphereSurface, private val scope: CoroutineScope) {
    private val raster = GlobeRaster(surface)
    private var texture = Bitmap32(1, 1, premultiplied = true)
    private val image = parent.image(texture) { smoothing = false; visible = false }

    private data class RenderRequest(
        val camera: GlobeProjection, val viewport: GlobeViewport, val snapshot: WorldPresentationSnapshot,
        val elevation: Boolean, val overlays: Set<ClimateLayer>, val selection: Int?,
        val tileGrid: Boolean, val geology: GeologyLayer?
    )

    private var pending: RenderRequest? = null
    private var displayed: RenderRequest? = null
    private var renderJob: Job? = null
    private var presentation: WorldPresentationSnapshot? = null
    private var showElevation = false
    private var geologyLayer: GeologyLayer? = null
    private var overlays: Set<ClimateLayer> = emptySet()
    private var selection: Int? = null
    private var tileGrid = false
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

    fun update(snapshot: WorldPresentationSnapshot, showElevation: Boolean, activeLayers: Set<ClimateLayer>,
               geologyLayer: GeologyLayer? = null) {
        val previous = presentation
        val selectedLayers = if (!showElevation && geologyLayer == null) activeLayers.toSet() else emptySet()
        val weatherChanged = selectedLayers.any {
            if (it.usesClimateNormals) previous?.weather?.normals !== snapshot.weather.normals
            else previous?.weather !== snapshot.weather
        }
        val landscapeChanged = if (geologyLayer != null) previous?.tectonics !== snapshot.tectonics
        else if (showElevation) previous?.world?.geography !== snapshot.world.geography
            else previous?.world !== snapshot.world || previous.drainage !== snapshot.drainage ||
                previous.weather.landscapeWeatherKey != snapshot.weather.landscapeWeatherKey
        if (this.showElevation == showElevation && this.geologyLayer == geologyLayer && overlays == selectedLayers &&
            !weatherChanged && !landscapeChanged) return
        presentation = snapshot
        this.showElevation = showElevation
        this.geologyLayer = geologyLayer
        overlays = selectedLayers
        render()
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

    fun rotateBy(dx: Double, dy: Double) {
        if (dx == 0.0 && dy == 0.0) return
        longitude = (longitude - dx * 0.006 / zoom) % (2 * PI)
        latitude = (latitude + dy * 0.006 / zoom).coerceIn(-PI / 2, PI / 2)
        updateCamera()
        render()
    }

    fun zoomBy(factor: Double) {
        val next = (zoom * factor).coerceIn(0.45, 6.0)
        if (next == zoom) return
        zoom = next
        render()
    }

    fun setInteracting(value: Boolean) {
        if (interacting == value) return
        interacting = value
        render()
    }

    fun tileAt(screenX: Double, screenY: Double): Int? {
        val frame = displayed ?: return null
        val point = frame.viewport.pointAt(frame.camera, screenX, screenY) ?: return null
        return surface.tileAtVector(point.x, point.y, point.z)
    }

    fun close() {
        pending = null
        renderJob?.cancel()
    }

    private fun updateCamera() {
        camera = GlobeProjection(longitude, latitude)
    }

    private fun render() {
        val snapshot = presentation ?: return
        if (viewportWidth <= 0 || viewportHeight <= 0) return
        val viewport = GlobeViewport.fit(viewportWidth, viewportHeight, zoom, pixelsPerUnit, interacting)
        pending = RenderRequest(camera, viewport, snapshot, showElevation, overlays, selection, tileGrid, geologyLayer)
        if (renderJob?.isActive == true) return
        renderJob = scope.launch {
            while (true) {
                val frame = pending ?: break
                pending = null
                val view = frame.viewport
                val source = withContext(Dispatchers.Default) {
                    raster.resize(view.pixelWidth, view.pixelHeight, view.radiusPixels)
                    raster.draw(frame.camera, frame.snapshot, frame.elevation, frame.overlays, frame.selection,
                        frame.tileGrid, frame.geology, view.scale)
                    raster.bitmap
                }
                // Only the latest request is queued during a drag. The displayed
                // texture stays on the scene thread, separate from the raster buffer.
                publish(source, frame)
            }
        }
    }

    private fun publish(source: Bitmap32, frame: RenderRequest) {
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
        displayed = frame
    }
}
