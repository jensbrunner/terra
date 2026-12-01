package terra.world

import kotlin.math.abs
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class IcosphereSurfaceTest {
    @Test fun defaultMeshIsClosedAndCoversTheSphere() {
        val surface = IcosphereSurface(IcosphereSurface.DEFAULT_FREQUENCY)
        assertEquals(24_500, surface.tileCount)
        var area = 0.0
        for (tile in 0 until surface.tileCount) {
            val center = surface.unitPosition(tile)
            assertEquals(tile, surface.tileAtVector(center.x, center.y, center.z))
            assertTrue(surface.areaFraction(tile) > 0.0)
            area += surface.areaFraction(tile)

            val neighbors = (0 until surface.neighborCount(tile)).map { surface.neighbor(tile, it) }
            assertEquals(neighbors.size, neighbors.toSet().size)
            assertTrue(tile !in neighbors)
            val edgeNeighbors = neighbors.take(surface.edgeNeighborCount)
            assertEquals(3, edgeNeighbors.size)
            for (other in edgeNeighbors)
                assertTrue((0 until surface.edgeNeighborCount).any { surface.neighbor(other, it) == tile })
        }
        assertEquals(1.0, area, 1e-11)

        val random = Random(3721)
        repeat(10_000) {
            val point = Vector3(random.nextDouble(-1.0, 1.0), random.nextDouble(-1.0, 1.0),
                random.nextDouble(-1.0, 1.0)).normalized()
            val tile = surface.tileAtVector(point.x, point.y, point.z)
            for (edge in 0..2) {
                val first = surface.edgeVertex(tile, edge)
                val second = surface.edgeVertex(tile, (edge + 1) % 3)
                assertTrue(first.cross(second).dot(point) >= -1e-12)
            }
        }
    }

    @Test fun interpolationUsesTheSameValuesAcrossBothSidesOfEveryEdge() {
        val surface = IcosphereSurface(7)
        val tiles = IntArray(IcosphereSurface.MAX_SAMPLES)
        val weights = DoubleArray(tiles.size)
        val data = Random(17).let { seed -> DoubleArray(surface.tileCount) { seed.nextDouble() } }
        fun sample(point: Vector3): Double {
            val size = surface.sample(point, tiles, weights)
            assertEquals(1.0, (0 until size).sumOf { weights[it] }, 1e-12)
            assertTrue((0 until size).all { weights[it] >= 0 })
            return (0 until size).sumOf { weights[it] * data[tiles[it]] }
        }
        for (tile in 0 until surface.tileCount) {
            assertEquals(data[tile], sample(surface.unitPosition(tile)), 1e-12)
            for (edge in 0..2) {
                val other = surface.neighbor(tile, edge)
                if (other < tile) continue
                val a = surface.edgeVertex(tile, edge)
                val b = surface.edgeVertex(tile, (edge + 1) % 3)
                val point = (a * 0.32 + b * 0.68).normalized()
                val left = point + surface.unitPosition(tile) * 1e-7
                val right = point + surface.unitPosition(other) * 1e-7
                assertTrue(abs(sample(left) - sample(right)) < 1e-5, "Discontinuity at edge $tile/$other")
            }
        }
    }
}
