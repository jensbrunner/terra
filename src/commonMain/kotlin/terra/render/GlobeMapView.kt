package terra.render

import korlibs.image.bitmap.slice
import korlibs.korge.view.Container
import korlibs.korge.view.image
import korlibs.korge.view.xy
import terra.simulation.WorldPresentationSnapshot
import terra.world.SphericalSurface
import kotlin.math.PI
import kotlin.math.min

private const val HOME_LONGITUDE = 0.72
private const val HOME_LATITUDE = 0.25

/** Fits the globe into the map viewport and keeps rasterization and picking on the same camera. */
internal class GlobeMapView(parent: Container, private val surface: SphericalSurface) {
    private val raster = GlobeRaster(surface).apply { resize(512) }
    private val image = parent.image(raster.bitmap) { smoothing = true; visible = false }
    private var presentation: WorldPresentationSnapshot? = null
    private var showElevation = false
    private var overlays: Set<ClimateLayer> = emptySet()
    private var selection: Int? = null
    private var graticule = false
    private var viewportWidth = 0.0
    private var viewportHeight = 0.0
    private var interacting = false
    private var zoom = 1.0
    private var longitude = HOME_LONGITUDE
    private var latitude = HOME_LATITUDE
    private var camera = GlobeProjection(longitude, latitude)
    private var radius = 0.0

    fun selectTile(tile: Int?) {
        if (selection == tile) return
        selection = tile
        render()
    }

    fun showGraticule(value: Boolean) {
        if (graticule == value) return
        graticule = value
        render()
    }

    fun update(snapshot: WorldPresentationSnapshot, showElevation: Boolean, activeLayers: Set<ClimateLayer>) {
        val previous = presentation
        val selectedLayers = if (!showElevation) activeLayers.toSet() else emptySet()
        val weatherChanged = selectedLayers.any {
            if (it.usesClimateNormals) previous?.weather?.normals !== snapshot.weather.normals
            else previous?.weather !== snapshot.weather
        }
        val landscapeChanged = if (showElevation) previous?.world?.geography !== snapshot.world.geography
            else previous?.world !== snapshot.world || previous.drainage !== snapshot.drainage
        if (this.showElevation == showElevation && overlays == selectedLayers &&
            !weatherChanged && !landscapeChanged) return
        presentation = snapshot
        this.showElevation = showElevation
        overlays = selectedLayers
        image.visible = true
        render()
    }

    fun resize(width: Double, height: Double) {
        viewportWidth = width
        viewportHeight = height
        layout()
    }

    fun home() {
        zoom = 1.0
        longitude = HOME_LONGITUDE
        latitude = HOME_LATITUDE
        updateCamera()
        layout()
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
        layout()
        render()
    }

    fun setInteracting(value: Boolean) {
        if (interacting == value) return
        interacting = value
        layout()
    }

    fun tileAt(screenX: Double, screenY: Double): Int? {
        if (radius <= 0.0) return null
        val point = camera.pointAt((screenX - viewportWidth / 2) / radius, (screenY - viewportHeight / 2) / radius)
            ?: return null
        return surface.tileAtVector(point.x, point.y, point.z)
    }

    private fun updateCamera() {
        camera = GlobeProjection(longitude, latitude)
    }

    private fun layout() {
        val diameter = min(viewportWidth, viewportHeight)
        if (diameter <= 0.0) return
        radius = diameter * 0.444 * zoom
        val quality = if (interacting) 0.60 else 1.27
        val resolution = ((diameter * quality).toInt().coerceIn(384, 1536) + 31) / 32 * 32
        val resized = raster.bitmap.width != resolution
        if (resized) {
            raster.resize(resolution)
            image.bitmap = raster.bitmap.slice()
        }
        val scale = radius / raster.radiusPixels
        image.scaleX = scale
        image.scaleY = scale
        val inset = resolution * scale / 2
        image.xy(viewportWidth / 2 - inset, viewportHeight / 2 - inset)
        if (resized) render()
    }

    private fun render() {
        val snapshot = presentation ?: return
        raster.draw(camera, snapshot, showElevation, overlays, selection, graticule, zoom)
    }
}
