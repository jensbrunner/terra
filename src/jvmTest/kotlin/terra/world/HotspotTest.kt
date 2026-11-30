package terra.world

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class HotspotTest {
    @Test fun hotspotsRaiseIslandsAndKeepTheirAgeOnOceanicCrust() {
        val width = terra.MAP_WIDTH_TILES
        val height = terra.MAP_HEIGHT_TILES
        val surface = CubedSphereSurface.forMapDimensions(width, height)
        val tiles = 0 until surface.tileCount
        val model = Tectonics(31742, FloatArray(surface.tileCount) { -4500f }, surface)
        val islands = BooleanArray(tiles.count())
        repeat(135) {
            model.step()
            val snapshot = model.snapshot()
            for (tile in tiles) {
                val age = snapshot.hotspotAgeAt(tile) ?: continue
                assertFalse(snapshot.continentalAt(tile))
                if (snapshot.elevationAt(tile) > 0f) islands[tile] = true
            }
        }
        val snapshot = model.snapshot()
        assertTrue(islands.any { it })
        assertTrue(tiles.any { snapshot.hotspotAgeAt(it) != null })
    }
}
