package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class RiftGeometryTest {
    @Test fun aLongInheritedSutureCanSupplyAViableCutAwayFromThePlateCenter() {
        val width = 128
        val height = 32
        val geometry = RiftGeometry(PlateTopology(width, height), 3.0)
        val owners = IntArray(width * height) { if (it % width in 14..111) 1 else 0 }
        val plate = owners.indices.filter { owners[it] == 1 }
        val weakness = DoubleArray(owners.size) { i ->
            when {
                i % width == 34 -> 0.75
                i % width == 84 && i / width in 0..2 -> 1.0
                else -> 0.0
            }
        }
        val offsets = plate.map { (it % width - 64).toDouble() }.toDoubleArray()
        val cut = geometry.inheritedCuts(plate, offsets, weakness).first()
        assertEquals(-30.0, cut)
        val distance = DoubleArray(owners.size) { it % width - 64 - cut }
        val daughter = assertNotNull(geometry.daughter(plate, owners, distance))
        assertEquals((35..111).count() * height, daughter.size)
    }

    @Test fun detachedFragmentsDoNotBecomePartOfTheDaughterCore() {
        val width = 16
        val height = 8
        val geometry = RiftGeometry(PlateTopology(width, height), 3.0)
        val block = (0 until width * height).filter { i ->
            i / width in 2..5 && i % width in 2..13 || i == width * height - 1
        }
        val owners = IntArray(width * height) { if (it in block) 1 else 0 }
        val offsets = DoubleArray(width * height) { it % width - 7.5 }
        val daughter = assertNotNull(geometry.daughter(block, owners, offsets))
        assertEquals(block.filter { it % width in 8..13 }.toSet(), daughter.toSet())
    }

    @Test fun aCutCannotUseTheOppositeWrapSeamAsASecondFault() {
        val width = 16
        val height = 8
        val geometry = RiftGeometry(PlateTopology(width, height), 3.0)
        val block = (2 * width until 6 * width).toList()
        val owners = IntArray(width * height) { if (it in block) 1 else 0 }
        val offsets = DoubleArray(width * height) { it % width - 7.5 }
        assertNull(geometry.daughter(block, owners, offsets))
    }
}
