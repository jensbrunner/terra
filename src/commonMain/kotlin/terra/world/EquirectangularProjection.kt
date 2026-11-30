package terra.world

import kotlin.math.PI
import kotlin.math.floor

/** Rectangular map-view sampling for a spherical surface; simulation data stays on the sphere. */
class EquirectangularProjection(
    private val surface: SphericalSurface,
    val width: Int,
    val height: Int
) {
    private val pixelsByTile by lazy {
        val counts = IntArray(surface.tileCount)
        for (y in 0 until height) for (x in 0 until width) counts[tileAtPixel(x, y)]++
        val pixels = Array(surface.tileCount) { IntArray(counts[it]) }
        val next = IntArray(surface.tileCount)
        for (y in 0 until height) for (x in 0 until width) {
            val tile = tileAtPixel(x, y)
            pixels[tile][next[tile]++] = y * width + x
        }
        pixels
    }

    init {
        require(width > 0 && height > 0)
    }

    fun tileAtPixel(x: Int, y: Int): Int {
        val poleCrossings = floor(y.toDouble() / height).toLong()
        val offset = (y.toLong() - poleCrossings * height).toInt()
        val reflected = poleCrossings % 2L != 0L
        val row = if (reflected) height - offset - 1 else offset
        val longitudeShift = if (reflected) PI else 0.0
        val longitude = 2 * PI * (x.mod(width) + 0.5) / width - PI + longitudeShift
        val latitude = PI / 2 - PI * (row + 0.5) / height
        return surface.tileAt(longitude, latitude)
    }

    fun pixelAt(coordinate: SphericalCoordinate): Pair<Int, Int> {
        val x = floor((coordinate.longitudeRadians + PI) / (2 * PI) * width).toInt().mod(width)
        val y = floor((PI / 2 - coordinate.latitudeRadians) / PI * height).toInt().coerceIn(0, height - 1)
        return x to y
    }

    /** All raster pixels sampled from a surface tile, useful for incremental map updates. */
    fun pixelsForTile(tile: Int): IntArray = pixelsByTile[tile]
}
