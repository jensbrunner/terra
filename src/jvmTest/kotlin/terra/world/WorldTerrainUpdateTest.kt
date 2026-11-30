package terra.world

import kotlin.test.Test
import kotlin.test.assertTrue

class WorldTerrainUpdateTest {
    @Test fun terrainChangesStayInSphericalTileIndexSpace() {
        val width = 96
        val height = 72
        val world = World(31742, width, height)
        val before = world.snapshot(0)
        world.evolveWeatherCover(100.0, DoubleArray(world.surface.tileCount) { 20.0 },
            DoubleArray(world.surface.tileCount) { 0.8 })
        val after = world.snapshot(0)
        var changed = 0

        after.forEachChangedTerrainTile(before) { tile ->
            assertTrue(tile in 0 until world.surface.tileCount)
            val pixels = after.mapPixelsForSurfaceTile(tile)
            assertTrue(pixels.all { it in 0 until width * height })
            changed++
        }

        assertTrue(changed > 0, "The climate update should change terrain cover")
    }
}
