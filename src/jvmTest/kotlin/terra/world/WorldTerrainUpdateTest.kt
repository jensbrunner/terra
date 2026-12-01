package terra.world

import kotlin.test.Test
import kotlin.test.assertTrue

class WorldTerrainUpdateTest {
    @Test fun terrainChangesStayInSphericalTileIndexSpace() {
        val width = 96
        val height = 72
        val world = World(31742, width, height)
        val before = world.snapshot(0)
        val count = world.surface.tileCount
        world.evolveCover(100.0, DoubleArray(count) { 2000.0 }, DoubleArray(count) { 5.0 },
            DoubleArray(count) { 0.8 }, DoubleArray(count), DoubleArray(count) { 1.0 })
        val after = world.snapshot(0)
        var changed = 0

        for (tile in 0 until world.surface.tileCount) {
            if (after.treeCoverAtSurfaceTile(tile) == before.treeCoverAtSurfaceTile(tile)) continue
            assertTrue(!after.isOcean(tile))
            val pixels = after.mapPixelsForSurfaceTile(tile)
            assertTrue(pixels.all { it in 0 until width * height })
            changed++
        }

        assertTrue(changed > 0, "The climate update should change terrain cover")
    }
}
