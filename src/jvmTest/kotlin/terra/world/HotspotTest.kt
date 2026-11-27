package terra.world

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class HotspotTest {
    @Test fun hotspotsRaiseIslandsAndLeaveSeamountsOnMovingOceanicCrust() {
        val width = 96
        val height = 72
        val tiles = 0 until width * height
        val model = Tectonics(width, height, 31742, FloatArray(tiles.count()) { -4500f })
        val vents = BooleanArray(tiles.count())
        val islands = BooleanArray(tiles.count())
        repeat(135) {
            model.step()
            val snapshot = model.snapshot()
            for (tile in tiles) {
                val age = snapshot.hotspotAgeAt(tile) ?: continue
                assertFalse(snapshot.continentalAt(tile))
                if (age == 0) vents[tile] = true
                if (snapshot.elevationAt(tile) > 0f) islands[tile] = true
            }
        }
        val snapshot = model.snapshot()
        assertTrue(islands.any { it })
        assertTrue(tiles.any { !vents[it] && (snapshot.hotspotAgeAt(it) ?: 0) > 24 &&
            snapshot.elevationAt(it) in -3000f..-1f })
    }
}
