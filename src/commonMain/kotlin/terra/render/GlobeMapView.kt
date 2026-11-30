package terra.render

import korlibs.image.bitmap.*
import korlibs.image.color.RGBA
import korlibs.image.color.Colors
import korlibs.korge.view.*
import terra.climate.EnvironmentSnapshot
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.SphericalSurface
import terra.world.Terrain
import terra.world.TectonicSnapshot
import terra.world.WorldSnapshot
import kotlin.math.abs
import kotlin.math.PI
import kotlin.math.asin
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.ln
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.math.roundToInt

/** Orthographic globe raster sampled directly from the spherical surface tiles. */
internal class GlobeMapView(
    parent: Container,
    private val surface: SphericalSurface,
    private val width: Int,
    private val height: Int,
    private val terrainTextures: Map<Terrain, Bitmap32>
) {
    private data class TextureMip(val width: Int, val height: Int, val pixels: IntArray)
    private data class OverlayTint(val colors: IntArray, val opacity: FloatArray)

    private var resolution = 512
    private var bitmap = Bitmap32(resolution, resolution)
    private var projectedTile = IntArray(resolution * resolution) { -1 }
    private var lighting = FloatArray(resolution * resolution)
    private var textureX = ShortArray(resolution * resolution)
    private var textureY = ShortArray(resolution * resolution)
    private val terrainMipmaps = Terrain.entries.map { terrain -> buildMipmaps(terrainTextures.getValue(terrain)) }
    private var textureLod = 0
    private val tectonicPalette = TectonicPalette()
    private val image: Image = parent.image(bitmap) { smoothing = true; visible = false }
    private var snapshot: TectonicSnapshot? = null
    private var worldSnapshot: WorldSnapshot? = null
    private var layer = TectonicLayer.ELEVATION
    private var geologyLayer: TectonicLayer? = null
    private var selectedTile: Int? = null
    private var weatherSnapshot: EnvironmentSnapshot? = null
    private var waterSnapshot: SurfaceWaterSnapshot? = null
    private var activeWeatherLayers: Set<ClimateLayer> = emptySet()
    private var viewportWidth = 0.0
    private var viewportHeight = 0.0
    private var zoom = 1.0
    private var longitude = 0.0
    private var latitude = 0.15
    private var radius = 0.0
    private var projectionDirty = true
    private var interacting = false

    val visible: Boolean get() = image.visible
    fun show(value: Boolean) { image.visible = value }

    fun selectTile(tile: Int?) {
        if (selectedTile == tile) return
        selectedTile = tile
        render()
    }

    fun update(
        snapshot: TectonicSnapshot,
        world: WorldSnapshot,
        layer: TectonicLayer?,
        weather: EnvironmentSnapshot,
        activeLayers: Set<ClimateLayer>,
        water: SurfaceWaterSnapshot
    ) {
        val selectedLayer = layer ?: TectonicLayer.ELEVATION
        val selectedWeather = if (layer == null) activeLayers.toSet() else emptySet()
        val weatherChanged = selectedWeather.any {
            if (it.usesClimateNormals) weatherSnapshot?.normals !== weather.normals else weatherSnapshot !== weather
        }
        val waterChanged = layer == null && waterSnapshot !== water
        if (this.snapshot === snapshot && worldSnapshot === world && this.layer == selectedLayer && geologyLayer == layer &&
            !weatherChanged && !waterChanged && activeWeatherLayers == selectedWeather) return
        this.snapshot = snapshot
        worldSnapshot = world
        this.layer = selectedLayer
        geologyLayer = layer
        weatherSnapshot = weather
        waterSnapshot = water
        activeWeatherLayers = selectedWeather
        tectonicPalette.update(snapshot, selectedLayer)
        render()
    }

    fun resize(width: Double, height: Double) {
        viewportWidth = width
        viewportHeight = height
        layoutImage()
    }

    fun home() {
        longitude = 0.0
        latitude = 0.15
        zoom = 1.0
        projectionDirty = true
        layoutImage()
        render()
    }

    fun rotateBy(dx: Double, dy: Double) {
        longitude = (longitude - dx * 0.006) % (2 * PI)
        latitude = (latitude + dy * 0.006).coerceIn(-1.35, 1.35)
        projectionDirty = true
        render()
    }

    fun zoomBy(factor: Double) {
        zoom = (zoom * factor).coerceIn(0.45, 6.0)
        layoutImage()
    }

    fun setInteracting(value: Boolean) {
        if (interacting == value) return
        interacting = value
        layoutImage()
    }

    /** Returns the spherical tile under a viewport-local point, or null outside the globe. */
    fun tileAt(screenX: Double, screenY: Double): Int? {
        if (radius <= 0.0) return null
        val x = (screenX - viewportWidth / 2) / radius
        val y = (viewportHeight / 2 - screenY) / radius
        val depthSquared = 1.0 - x * x - y * y
        if (depthSquared < 0.0) return null
        val depth = sqrt(depthSquared)
        val cp = cos(latitude)
        val sp = sin(latitude)
        val cy = cos(longitude)
        val sy = sin(longitude)
        val wx = x * -sy + y * -sp * cy + depth * cp * cy
        val wy = x * cy + y * -sp * sy + depth * cp * sy
        val wz = y * cp + depth * sp
        return surface.tileAt(atan2(wy, wx), asin(wz.coerceIn(-1.0, 1.0)))
    }

    private fun layoutImage() {
        if (viewportWidth <= 0.0 || viewportHeight <= 0.0) return
        radius = min(viewportWidth, viewportHeight) * 0.49 * zoom
        val diameter = radius * 2
        val quality = if (interacting) 0.48 else 1.2
        // Zooming is a GPU image transform. Keep raster resolution tied to the viewport
        // so wheel events never allocate buffers or rebuild the spherical projection.
        val targetResolution = ((min(viewportWidth, viewportHeight) * quality).toInt()
            .coerceIn(512, 2048) + 31) / 32 * 32
        val resolutionChanged = targetResolution != resolution
        if (resolutionChanged) {
            resolution = targetResolution
            bitmap = Bitmap32(resolution, resolution)
            projectedTile = IntArray(resolution * resolution) { -1 }
            lighting = FloatArray(resolution * resolution)
            textureX = ShortArray(resolution * resolution)
            textureY = ShortArray(resolution * resolution)
            image.bitmap = bitmap.slice()
            projectionDirty = true
        }
        val textureFootprint = 64.0 * width / (2.0 * resolution)
        textureLod = (ln(textureFootprint.coerceAtLeast(1.0)) / ln(2.0)).roundToInt()
            .coerceIn(0, terrainMipmaps.first().lastIndex)
        image.scaleX = diameter / resolution
        image.scaleY = diameter / resolution
        image.xy(viewportWidth / 2 - radius, viewportHeight / 2 - radius)
        if (resolutionChanged) render()
    }

    private fun render() {
        if (snapshot == null) return
        if (projectionDirty) prepareProjection()
        val weather = weatherSnapshot
        val water = waterSnapshot
        val world = worldSnapshot
        val overlays = if (weather == null) emptyList() else ClimateLayer.entries
            .filter { it in activeWeatherLayers && it != ClimateLayer.WIND }
            .map { overlay ->
                OverlayTint(
                    IntArray(surface.tileCount) { tile -> tileColorAtSurfaceTile(overlay, weather, tile).value },
                    FloatArray(surface.tileCount) { tile ->
                        when (overlay) {
                            ClimateLayer.DAY_NIGHT -> weather.nightOpacityAtSurfaceTile(tile)
                            ClimateLayer.CLOUDS -> weather.cloudCoverAtSurfaceTile(tile) * 0.91
                            ClimateLayer.PRECIPITATION -> precipitationOpacity(weather.precipitationAtSurfaceTile(tile))
                            else -> 0.68
                        }.toFloat()
                    }
                )
            }
        bitmap.lock {
            for (index in projectedTile.indices) {
                val tile = projectedTile[index]
                if (tile < 0) {
                    bitmap.ints[index] = 0
                    continue
                }
                val color = if (geologyLayer == null && world != null) {
                    val texture = terrainMipmaps[world.cellAtSurfaceTile(tile).terrain.ordinal][textureLod]
                    val scale = 1 shl textureLod
                    val x = ((textureX[index].toInt() and 0xffff) / scale).coerceIn(0, texture.width - 1)
                    val y = ((textureY[index].toInt() and 0xffff) / scale).coerceIn(0, texture.height - 1)
                    RGBA(texture.pixels[y * texture.width + x])
                } else tectonicPalette.colorAtSurfaceTile(tile)
                val shade = lighting[index].toDouble()
                var red = color.r * shade
                var green = color.g * shade
                var blue = color.b * shade
                for (overlayIndex in overlays.indices) {
                    val overlay = overlays[overlayIndex]
                    val tint = RGBA(overlay.colors[tile])
                    val alpha = overlay.opacity[tile]
                    red = red * (1 - alpha) + tint.r * alpha
                    green = green * (1 - alpha) + tint.g * alpha
                    blue = blue * (1 - alpha) + tint.b * alpha
                }
                if (water != null && geologyLayer == null) {
                    val waterTint = when {
                        water.isLakeSurfaceTileWet(tile) -> RGBA(33, 185, 202)
                        water.isStreamSurfaceTile(tile) -> RGBA(45, 178, 213)
                        else -> null
                    }
                    if (waterTint != null) {
                        val alpha = if (water.isLakeSurfaceTileWet(tile)) 0.83 else 0.72
                        red = red * (1 - alpha) + waterTint.r * alpha
                        green = green * (1 - alpha) + waterTint.g * alpha
                        blue = blue * (1 - alpha) + waterTint.b * alpha
                    }
                }
                if (selectedTile == tile) {
                    red = red * 0.38 + 255 * 0.62
                    green = green * 0.38 + 225 * 0.62
                    blue = blue * 0.38 + 120 * 0.62
                }
                bitmap.ints[index] = RGBA(red.toInt().coerceIn(0, 255),
                    green.toInt().coerceIn(0, 255), blue.toInt().coerceIn(0, 255)).value
            }
        }
        if (weather != null && ClimateLayer.WIND in activeWeatherLayers) drawWindGlyphs(weather)
    }

    private fun prepareProjection() {
        val pixelRadius = resolution / 2.0 - 1.0
        val cp = cos(latitude); val sp = sin(latitude)
        val cy = cos(longitude); val sy = sin(longitude)
        val lx = -0.42; val ly = 0.48; val lz = 0.77
        for (py in 0 until resolution) for (px in 0 until resolution) {
            val index = py * resolution + px
            val x = (px + 0.5 - resolution / 2.0) / pixelRadius
            val y = (resolution / 2.0 - py - 0.5) / pixelRadius
            val depthSquared = 1.0 - x * x - y * y
            if (depthSquared < 0.0) {
                projectedTile[index] = -1
                lighting[index] = ((sqrt(x * x + y * y) - 0.94).coerceIn(0.0, 0.06) / 0.06).toFloat()
                continue
            }
            val depth = sqrt(depthSquared)
            val wx = x * -sy + y * -sp * cy + depth * cp * cy
            val wy = x * cy + y * -sp * sy + depth * cp * sy
            val wz = y * cp + depth * sp
            projectedTile[index] = surface.tileAtVector(wx, wy, wz)
            val longitude = (atan2(wy, wx) + PI) / (2 * PI) * width
            val latitude = (PI / 2 - asin(wz.coerceIn(-1.0, 1.0))) / PI * height
            textureX[index] = ((longitude - floor(longitude)) * terrainTextures.getValue(Terrain.PLAINS).width).toInt().toShort()
            textureY[index] = ((latitude - floor(latitude)) * terrainTextures.getValue(Terrain.PLAINS).height).toInt().toShort()
            val diffuse = max(0.0, x * lx + y * ly + depth * lz)
            lighting[index] = ((0.62 + 0.38 * diffuse) * (0.88 + 0.12 * depth)).toFloat()
        }
        projectionDirty = false
    }

    private fun buildMipmaps(source: Bitmap32): List<TextureMip> {
        val levels = ArrayList<TextureMip>()
        var width = source.width
        var height = source.height
        var pixels = source.ints.copyOf()
        levels += TextureMip(width, height, pixels)
        while (width > 1 || height > 1) {
            val nextWidth = (width / 2).coerceAtLeast(1)
            val nextHeight = (height / 2).coerceAtLeast(1)
            val nextPixels = IntArray(nextWidth * nextHeight)
            for (y in 0 until nextHeight) for (x in 0 until nextWidth) {
                val x0 = x * 2
                val y0 = y * 2
                val a = pixels[y0 * width + x0]
                val b = pixels[y0 * width + min(x0 + 1, width - 1)]
                val c = pixels[min(y0 + 1, height - 1) * width + x0]
                val d = pixels[min(y0 + 1, height - 1) * width + min(x0 + 1, width - 1)]
                var average = 0
                for (shift in 0..24 step 8) {
                    val channel = ((a ushr shift and 255) + (b ushr shift and 255) +
                        (c ushr shift and 255) + (d ushr shift and 255)) / 4
                    average = average or (channel shl shift)
                }
                nextPixels[y * nextWidth + x] = average
            }
            width = nextWidth
            height = nextHeight
            pixels = nextPixels
            levels += TextureMip(width, height, pixels)
        }
        return levels
    }

    private fun drawWindGlyphs(weather: EnvironmentSnapshot) {
        val cp = cos(latitude); val sp = sin(latitude)
        val cy = cos(longitude); val sy = sin(longitude)
        val rightX = -sy; val rightY = cy
        val upX = -sp * cy; val upY = -sp * sy; val upZ = cp
        val glyphColor = Colors["#f3f1d4"].value
        bitmap.lock {
            for (py in 14 until resolution step 28) for (px in 14 until resolution step 28) {
                val x = (px + 0.5 - resolution / 2.0) / (resolution / 2.0 - 1.0)
                val y = (resolution / 2.0 - py - 0.5) / (resolution / 2.0 - 1.0)
                val depthSquared = 1 - x * x - y * y
                if (depthSquared <= 0) continue
                val depth = sqrt(depthSquared)
                val wx = x * rightX + y * upX + depth * cp * cy
                val wy = x * rightY + y * upY + depth * cp * sy
                val wz = y * upZ + depth * sp
                val lon = atan2(wy, wx)
                val lat = asin(wz.coerceIn(-1.0, 1.0))
                val tile = surface.tileAt(lon, lat)
                val east = weather.windEastAtSurfaceTile(tile)
                val south = weather.windSouthAtSurfaceTile(tile)
                val eastX = -sin(lon); val eastY = cos(lon)
                val southX = sin(lat) * cos(lon); val southY = sin(lat) * sin(lon); val southZ = -cos(lat)
                val dx = east * (eastX * rightX + eastY * rightY) +
                    south * (southX * rightX + southY * rightY)
                val dy = -(east * (eastX * upX + eastY * upY) +
                    south * (southX * upX + southY * upY + southZ * upZ))
                val magnitude = hypot(dx, dy)
                if (magnitude < 0.1) continue
                val ux = dx / magnitude; val uy = dy / magnitude
                val length = (5.0 + magnitude * 0.3).coerceIn(6.0, 12.0)
                val tipX = px + (ux * length).toInt()
                val tipY = py + (uy * length).toInt()
                drawLine(px, py, tipX, tipY, glyphColor)
                val backX = tipX - ux * 3.5; val backY = tipY - uy * 3.5
                drawLine(tipX, tipY, (backX - uy * 2.0).toInt(), (backY + ux * 2.0).toInt(), glyphColor)
                drawLine(tipX, tipY, (backX + uy * 2.0).toInt(), (backY - ux * 2.0).toInt(), glyphColor)
            }
        }
    }

    private fun drawLine(x0: Int, y0: Int, x1: Int, y1: Int, color: Int) {
        var x = x0; var y = y0
        val dx = abs(x1 - x0); val sx = if (x0 < x1) 1 else -1
        val dy = -abs(y1 - y0); val sy = if (y0 < y1) 1 else -1
        var error = dx + dy
        while (true) {
            if (x in 0 until resolution && y in 0 until resolution &&
                (x - resolution / 2) * (x - resolution / 2) + (y - resolution / 2) * (y - resolution / 2) <
                resolution * resolution / 4) bitmap.ints[y * resolution + x] = color
            if (x == x1 && y == y1) break
            val twice = 2 * error
            if (twice >= dy) { error += dy; x += sx }
            if (twice <= dx) { error += dx; y += sy }
        }
    }
}
