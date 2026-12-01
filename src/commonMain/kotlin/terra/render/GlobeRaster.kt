package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot
import terra.hydrology.SurfaceWaterSnapshot
import terra.simulation.WorldPresentationSnapshot
import terra.world.PlateBoundary
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.ln
import kotlin.math.sqrt

/** The physical globe blends continuous color within each surface type. The grid exposes exact cells. */
internal class GlobeRaster(private val surface: IcosphereSurface) {
    private val colors = IntArray(surface.tileCount)
    private val grid = Colors["#253b46"].value
    private val selection = Colors["#ffe5a3"].value
    private var width = 0
    private var height = 0
    private var primary = IntArray(0)
    private var patchWeights = IntArray(0)
    private var pixelLight = ByteArray(0)
    private val waterType = IntArray(surface.tileCount)
    private val vertexColors = IntArray(surface.vertexCount * 3)
    private val vertexRed = IntArray(vertexColors.size)
    private val vertexGreen = IntArray(vertexColors.size)
    private val vertexBlue = IntArray(vertexColors.size)
    private val vertexCounts = IntArray(vertexColors.size)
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
        patchWeights = IntArray(primary.size)
        pixelLight = ByteArray(primary.size)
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
        val physical = !showElevation && geologyLayer == null && weatherLayer == null
        val smooth = !tileGrid && !showElevation && geologyLayer == null
        for (tile in colors.indices) {
            colors[tile] = when {
                showElevation -> ElevationPalette.color(world.heightMetres(tile).toFloat()).value
                plateMap != null -> plateColor(plateMap.plateId(tile), world.isOcean(tile)).value
                geologyLayer == GeologyLayer.SEAFLOOR_AGE && tectonics != null ->
                    if (tectonics.continentalFraction(tile) >= 0.48) CONTINENTAL_CRUST
                    else seafloorAgeColor(tectonics.crustAgeMyr(tile)).value
                weatherLayer != null -> tileColorAtSurfaceTile(weatherLayer, presentation.weather, tile).value
                else -> landscapeColor(world, presentation.drainage, presentation.weather, tile).value
            }
        }
        if (smooth) prepareVertexColors(presentation, physical)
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
                    smooth -> smoothColor(pixel, tile, physical)
                    else -> colors[tile]
                }
            }
            if (smooth && physical) drawRivers(camera, presentation.drainage, pixelsPerUnit)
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
        val corners = DoubleArray(3)
        for (row in 0 until height) {
            val y = (centerY - row) / radius
            for (column in 0 until width) {
                val x = (column - centerX) / radius
                val depthSquared = 1 - x * x - y * y
                primary[row * width + column] = if (depthSquared < 0) -1 else {
                    val depth = sqrt(depthSquared)
                    pixelLight[row * width + column] = (255 * (0.87 + 0.13 * depth)).toInt().toByte()
                    val tile = surface.landscapePatch(right.x * x + up.x * y + forward.x * depth,
                        right.y * x + up.y * y + forward.y * depth,
                        right.z * x + up.z * y + forward.z * depth, corners)
                    patchWeights[row * width + column] = (255 * corners[0]).toInt() or
                        ((255 * corners[1]).toInt() shl 8) or ((255 * corners[2]).toInt() shl 16)
                    tile
                }
            }
        }
        projectedFor = camera
    }

    private fun prepareVertexColors(presentation: WorldPresentationSnapshot, preserveCoasts: Boolean) {
        vertexRed.fill(0)
        vertexGreen.fill(0)
        vertexBlue.fill(0)
        vertexCounts.fill(0)
        for (tile in colors.indices) {
            val type = when {
                !preserveCoasts -> 0
                presentation.world.isOcean(tile) -> 1
                presentation.drainage.isLakeSurfaceTileWet(tile) -> 2
                else -> 0
            }
            waterType[tile] = type
            val color = RGBA(colors[tile])
            for (corner in 0..2) {
                val index = surface.vertexIndex(tile, corner) * 3 + type
                vertexRed[index] += color.r
                vertexGreen[index] += color.g
                vertexBlue[index] += color.b
                vertexCounts[index]++
            }
        }
        for (i in vertexColors.indices) if (vertexCounts[i] > 0) {
            val count = vertexCounts[i]
            vertexColors[i] = RGBA(vertexRed[i] / count, vertexGreen[i] / count, vertexBlue[i] / count, 255).value
        }
    }

    private fun smoothColor(pixel: Int, tile: Int, shaded: Boolean): Int {
        val packed = patchWeights[pixel]
        val a = packed and 255
        val b = (packed ushr 8) and 255
        val c = packed ushr 16
        val center = 255 - a - b - c
        val type = waterType[tile]
        val first = RGBA(vertexColors[surface.vertexIndex(tile, 0) * 3 + type])
        val second = RGBA(vertexColors[surface.vertexIndex(tile, 1) * 3 + type])
        val third = RGBA(vertexColors[surface.vertexIndex(tile, 2) * 3 + type])
        val base = RGBA(colors[tile])
        val light = if (shaded) pixelLight[pixel].toInt() and 255 else 255
        return RGBA(
            (a * first.r + b * second.r + c * third.r + center * base.r) * light / (255 * 255),
            (a * first.g + b * second.g + c * third.g + center * base.g) * light / (255 * 255),
            (a * first.b + b * second.b + c * third.b + center * base.b) * light / (255 * 255), 255
        ).value
    }

    private fun drawRivers(camera: GlobeProjection, water: SurfaceWaterSnapshot, scale: Double) {
        for (tile in colors.indices) {
            if (!water.isLandSurfaceTile(tile) || water.isLakeSurfaceTileWet(tile) ||
                water.contributingAreaSquareKilometres(tile) < 50_000) continue
            val next = water.downstreamSurfaceTile(tile)
            val flow = water.dischargeCubicMetresPerSecond(tile)
            if (next < 0 || flow < 40) continue
            val upstream = camera.project(surface.unitPosition(tile))
            val downstream = camera.project(surface.unitPosition(next))
            if (upstream.z <= 0 || downstream.z <= 0) continue
            val stroke = (0.25 + 0.14 * ln(flow)).coerceAtMost(1.8) * scale
            segment(centerX + upstream.x * radiusPixels, centerY + upstream.y * radiusPixels,
                centerX + downstream.x * radiusPixels, centerY + downstream.y * radiusPixels,
                LandscapeColors.river.value, stroke, water)
        }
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

    private fun segment(x0: Double, y0: Double, x1: Double, y1: Double, color: Int, stroke: Double,
                        river: SurfaceWaterSnapshot? = null) {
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
            val tile = primary[pixel]
            if (tile < 0 || (river != null && (!river.isLandSurfaceTile(tile) || river.isLakeSurfaceTileWet(tile)))) continue
            val t = if (lengthSquared == 0.0) 0.0 else
                (((x - x0) * dx + (y - y0) * dy) / lengthSquared).coerceIn(0.0, 1.0)
            val offsetX = x - x0 - dx * t
            val offsetY = y - y0 - dy * t
            if (offsetX * offsetX + offsetY * offsetY <= reachSquared) bitmap.ints[pixel] = color
        }
    }
}

private val CONTINENTAL_CRUST = Colors["#434956"].value
