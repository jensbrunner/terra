package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.Colors
import terra.climate.EnvironmentSnapshot
import terra.simulation.WorldPresentationSnapshot
import terra.world.PlateBoundary
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.sqrt

/** Each visible pixel takes its color from a single simulation tile. */
internal class GlobeRaster(private val surface: IcosphereSurface) {
    private val colors = IntArray(surface.tileCount)
    private val grid = Colors["#253b46"].value
    private val selection = Colors["#ffe5a3"].value
    private var width = 0
    private var height = 0
    private var primary = IntArray(0)
    private var projectedFor: GlobeProjection? = null
    lateinit var bitmap: Bitmap32
        private set
    var radiusPixels = 0.0
        private set
    private val centerX get() = (width - 1) * 0.5
    private val centerY get() = (height - 1) * 0.5

    fun resize(resolution: Int) = resize(resolution, resolution, resolution / 2.0 / 1.055)

    fun resize(pixelWidth: Int, pixelHeight: Int, radius: Double) {
        if (radiusPixels != radius) projectedFor = null
        radiusPixels = radius
        if (width == pixelWidth && height == pixelHeight) return
        width = pixelWidth
        height = pixelHeight
        bitmap = Bitmap32(width, height, premultiplied = true)
        primary = IntArray(width * height)
        projectedFor = null
    }

    fun draw(
        camera: GlobeProjection, presentation: WorldPresentationSnapshot, showElevation: Boolean,
        overlays: Set<ClimateLayer>, selectedTile: Int?, tileGrid: Boolean,
        geologyLayer: GeologyLayer? = null, pixelsPerUnit: Double = 1.0
    ) {
        if (projectedFor !== camera) prepareProjection(camera)
        val world = presentation.world
        val tectonics = presentation.tectonics
        val plateMap = tectonics?.takeIf { geologyLayer == GeologyLayer.PLATES }
        val weatherLayer = overlays.firstOrNull { it != ClimateLayer.WIND }
        for (tile in colors.indices) {
            colors[tile] = when {
                showElevation -> ElevationPalette.color(world.heightMetres(tile).toFloat()).value
                plateMap != null -> plateColor(plateMap.plateId(tile), world.isOcean(tile)).value
                geologyLayer == GeologyLayer.SEAFLOOR_AGE && tectonics != null ->
                    if (tectonics.continentalFraction(tile) >= 0.48) CONTINENTAL_CRUST
                    else seafloorAgeColor(tectonics.crustAgeMyr(tile)).value
                weatherLayer != null -> tileColorAtSurfaceTile(weatherLayer, presentation.weather, tile).value
                else -> landscapeColor(world, presentation.drainage, tile).value
            }
        }
        bitmap.lock {
            for (pixel in primary.indices) {
                val tile = primary[pixel]
                bitmap.ints[pixel] = when {
                    tile < 0 -> 0
                    selectedTile == tile && touchesOtherTile(pixel, tile) -> selection
                    plateMap != null || tileGrid -> {
                        val right = if (pixel % width < width - 1) primary[pixel + 1] else -1
                        val below = if (pixel + width < primary.size) primary[pixel + width] else -1
                        val contact = if (plateMap == null) -1 else when {
                            right >= 0 && plateMap.plateId(right) != plateMap.plateId(tile) -> right
                            below >= 0 && plateMap.plateId(below) != plateMap.plateId(tile) -> below
                            else -> -1
                        }
                        when {
                            contact >= 0 && plateMap != null -> {
                                val boundary = plateMap.boundary(tile)
                                boundaryColor(if (boundary == PlateBoundary.INTERIOR) plateMap.boundary(contact) else boundary).value
                            }
                            tileGrid && ((right >= 0 && right != tile) || (below >= 0 && below != tile)) -> grid
                            else -> colors[tile]
                        }
                    }
                    else -> colors[tile]
                }
            }
            if (!showElevation && geologyLayer == null && ClimateLayer.WIND in overlays)
                drawWind(camera, presentation.weather, pixelsPerUnit)
        }
    }

    private fun touchesOtherTile(pixel: Int, tile: Int): Boolean =
        (pixel % width > 0 && primary[pixel - 1] != tile) ||
            (pixel % width < width - 1 && primary[pixel + 1] != tile) ||
            (pixel >= width && primary[pixel - width] != tile) ||
            (pixel + width < primary.size && primary[pixel + width] != tile)

    private fun prepareProjection(camera: GlobeProjection) {
        val radius = radiusPixels
        val right = camera.right
        val up = camera.up
        val forward = camera.forward
        for (row in 0 until height) {
            val y = (centerY - row) / radius
            for (column in 0 until width) {
                val x = (column - centerX) / radius
                val depthSquared = 1 - x * x - y * y
                primary[row * width + column] = if (depthSquared < 0) -1 else {
                    val depth = sqrt(depthSquared)
                    surface.tileAtVector(right.x * x + up.x * y + forward.x * depth,
                        right.y * x + up.y * y + forward.y * depth,
                        right.z * x + up.z * y + forward.z * depth)
                }
            }
        }
        projectedFor = camera
    }

    private fun drawWind(camera: GlobeProjection, weather: EnvironmentSnapshot, scale: Double) {
        val spacing = (29 * scale).toInt().coerceAtLeast(8)
        for (row in spacing / 2 until height step spacing) for (column in spacing / 2 until width step spacing) {
            val point = camera.pointAt((column - centerX) / radiusPixels, (row - centerY) / radiusPixels) ?: continue
            val tile = surface.tileAtVector(point.x, point.y, point.z)
            val horizontal = hypot(point.x, point.y)
            if (horizontal < 0.00001) continue
            val east = Vector3(-point.y / horizontal, point.x / horizontal, 0.0)
            val south = east.cross(point)
            val eastSpeed = weather.windEastAtSurfaceTile(tile)
            val southSpeed = weather.windSouthAtSurfaceTile(tile)
            val speed = hypot(eastSpeed, southSpeed)
            val ink = WindGlyph.color(speed).value
            val velocity = camera.project(east * eastSpeed + south * southSpeed)
            val projectedSpeed = hypot(velocity.x, velocity.y)
            if (speed < 0.2 || projectedSpeed < 0.1) {
                segment(column.toDouble(), row.toDouble(), column.toDouble(), row.toDouble(), ink, 1.4 * scale)
                continue
            }
            val dx = velocity.x / projectedSpeed
            val dy = velocity.y / projectedSpeed
            val halfLength = 0.75 * WindGlyph.length(speed) * scale
            val head = 0.55 * halfLength
            val tipX = column + dx * halfLength
            val tipY = row + dy * halfLength
            val stroke = 1.05 * scale
            segment(column - dx * halfLength, row - dy * halfLength, tipX, tipY, ink, stroke)
            segment(tipX, tipY, tipX - (dx + dy * 0.65) * head, tipY - (dy - dx * 0.65) * head, ink, stroke)
            segment(tipX, tipY, tipX - (dx - dy * 0.65) * head, tipY - (dy + dx * 0.65) * head, ink, stroke)
        }
    }

    private fun segment(x0: Double, y0: Double, x1: Double, y1: Double, color: Int, stroke: Double) {
        val dx = x1 - x0
        val dy = y1 - y0
        val lengthSquared = dx * dx + dy * dy
        val reach = (stroke / 2).coerceAtLeast(0.5)
        val left = floor(minOf(x0, x1) - reach).toInt().coerceAtLeast(0)
        val right = ceil(maxOf(x0, x1) + reach).toInt().coerceAtMost(width - 1)
        val top = floor(minOf(y0, y1) - reach).toInt().coerceAtLeast(0)
        val bottom = ceil(maxOf(y0, y1) + reach).toInt().coerceAtMost(height - 1)
        val reachSquared = reach * reach
        for (y in top..bottom) for (x in left..right) {
            val pixel = y * width + x
            if (primary[pixel] < 0) continue
            val t = if (lengthSquared == 0.0) 0.0 else
                (((x - x0) * dx + (y - y0) * dy) / lengthSquared).coerceIn(0.0, 1.0)
            val offsetX = x - x0 - dx * t
            val offsetY = y - y0 - dy * t
            if (offsetX * offsetX + offsetY * offsetY <= reachSquared) bitmap.ints[pixel] = color
        }
    }
}

private val CONTINENTAL_CRUST = Colors["#434956"].value
