package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals

class EquirectangularProjectionTest {
    @Test fun inverseProjectionContainsEveryPixelUnderItsSampledTile() {
        val surface = CubedSphereSurface(4)
        val projection = EquirectangularProjection(surface, 48, 32)
        val seen = BooleanArray(projection.width * projection.height)

        for (tile in 0 until surface.tileCount) for (pixel in projection.pixelsForTile(tile)) {
            assertEquals(tile, projection.tileAtPixel(pixel % projection.width, pixel / projection.width))
            check(!seen[pixel]) { "Pixel $pixel is assigned to more than one tile" }
            seen[pixel] = true
        }

        assertEquals(seen.size, seen.count { it })
    }

    @Test fun mapNeighborsWrapAcrossTheSeamAndReflectAcrossThePoles() {
        val projection = EquirectangularProjection(CubedSphereSurface(8), 96, 48)
        for (y in 0 until projection.height) {
            assertEquals(projection.tileAtPixel(projection.width - 1, y), projection.tileAtPixel(-1, y))
        }
        for (x in 0 until projection.width) {
            assertEquals(projection.tileAtPixel(x + projection.width / 2, 0), projection.tileAtPixel(x, -1))
            assertEquals(projection.tileAtPixel(x + projection.width / 2, projection.height - 1),
                projection.tileAtPixel(x, projection.height))
        }
    }

    @Test fun polarReflectionHandlesExtremeRowsInConstantTime() {
        val projection = EquirectangularProjection(CubedSphereSurface(8), 96, 48)
        for (y in listOf(Int.MIN_VALUE, Int.MAX_VALUE)) {
            val band = kotlin.math.floor(y.toDouble() / projection.height).toLong()
            val offset = (y.toLong() - band * projection.height).toInt()
            val reflected = band % 2L != 0L
            val row = if (reflected) projection.height - offset - 1 else offset
            for (x in listOf(0, 17, projection.width - 1)) {
                val expectedX = if (reflected) x + projection.width / 2 else x
                assertEquals(projection.tileAtPixel(expectedX, row), projection.tileAtPixel(x, y))
            }
        }
    }
}
