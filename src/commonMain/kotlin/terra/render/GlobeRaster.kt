package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.Colors
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.PlateBoundary
import kotlin.math.sqrt

/** Exact simulation-cell presentation for the grid and categorical plate data. */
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
    private var radiusPixels = 0.0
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

    fun draw(camera: GlobeProjection, presentation: WorldPresentationSnapshot, layer: GlobeLayer,
             selectedTile: Int?, tileGrid: Boolean) {
        if (projectedFor !== camera) prepareProjection(camera)
        val world = presentation.world
        val tectonics = presentation.tectonics
        val plateMap = tectonics?.takeIf { layer == GlobeLayer.Geology(GeologyLayer.PLATES) }
        for (tile in colors.indices) {
            colors[tile] = when (layer) {
                GlobeLayer.Physical -> landscapeColor(world, presentation.drainage, presentation.weather, tile).value
                GlobeLayer.Elevation -> ElevationPalette.color(world.heightMetres(tile).toFloat()).value
                is GlobeLayer.Climate -> if (layer.field.landOnly && world.isOcean(tile)) unavailableFieldColor.value
                    else tileColorAtSurfaceTile(layer.field, presentation.weather, tile).value
                is GlobeLayer.Geology -> when (layer.field) {
                    GeologyLayer.PLATES -> if (plateMap == null) missingGeology
                        else plateColor(plateMap.plateId(tile), world.isOcean(tile)).value
                    GeologyLayer.SEAFLOOR_AGE ->
                        if (tectonics == null || !world.isOcean(tile) || tectonics.continentalFraction(tile) >= 0.48)
                            missingGeology
                        else seafloorAgeColor(tectonics.crustAgeMyr(tile)).value
                }
            }
        }
        bitmap.lock {
            for (row in 0 until height) for (column in 0 until width) {
                val pixel = row * width + column
                val tile = primary[pixel]
                if (tile < 0) {
                    bitmap.ints[pixel] = 0
                    continue
                }
                val right = if (column + 1 < width) primary[pixel + 1] else -1
                val below = if (row + 1 < height) primary[pixel + width] else -1
                val contact = if (plateMap == null) -1 else when {
                    right >= 0 && plateMap.plateId(right) != plateMap.plateId(tile) -> right
                    below >= 0 && plateMap.plateId(below) != plateMap.plateId(tile) -> below
                    else -> -1
                }
                bitmap.ints[pixel] = when {
                    tile == selectedTile && touchesOtherTile(pixel, tile, column, row) -> selection
                    contact >= 0 && plateMap != null -> {
                        val boundary = plateMap.boundary(tile)
                        boundaryColor(if (boundary == PlateBoundary.INTERIOR) plateMap.boundary(contact) else boundary).value
                    }
                    tileGrid && ((right >= 0 && right != tile) || (below >= 0 && below != tile)) -> grid
                    else -> colors[tile]
                }
            }
        }
    }

    private fun touchesOtherTile(pixel: Int, tile: Int, column: Int, row: Int): Boolean =
        (column > 0 && primary[pixel - 1] != tile) ||
            (column < width - 1 && primary[pixel + 1] != tile) ||
            (row > 0 && primary[pixel - width] != tile) ||
            (row < height - 1 && primary[pixel + width] != tile)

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
                        right.y * x + up.y * y + forward.y * depth, right.z * x + up.z * y + forward.z * depth)
                }
            }
        }
        projectedFor = camera
    }
}
