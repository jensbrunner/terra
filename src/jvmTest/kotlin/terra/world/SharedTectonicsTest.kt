package terra.world

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import terra.world.PlatePartition.Edge
import terra.world.PlatePartition.Point
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

class SharedTectonicsTest {
    @Test fun defaultClimateGeologyAdvancesOnOneAndTwoRowMaps() {
        for (h in 1..2) {
            val owners = IntArray(8 * h) { if (it % 8 < 4) 0 else 1 }
            val shape = PlatePartition.trace(8, h, owners, smooth = true)
            assertTrue(shape.valid())
            val raster = IntArray(owners.size)
            shape.rasterize(raster)
            assertContentEquals(owners, raster)

            val world = World(31742, 8, h)
            val climate = terra.climate.ClimateSimulation(world)
            climate.advance(100 * terra.climate.YEAR_SECONDS)
            assertEquals(1_000_000.0, climate.geologyStatus.effectiveYears)
            assertEquals(1L, world.geographyRevision)
            for (y in 0 until h) for (x in 0 until 8) assertTrue(world[x, y].elevation.isFinite())
        }
    }

    @Test fun rainLowersAPeakAndDepositsDownhill() {
        val world = landscape(24, 12, erosion = 1.0) { x, y ->
            when {
                x == 8 && y == 5 -> 0.70
                x == 9 && y == 5 -> 0.32
                else -> 0.45
            }
        }
        val model = SharedTectonics(world, listOf(site(24, 0.0)), IntArray(288))
        val before = (0 until 288).sumOf { world[it % 24, it / 24].elevation }
        model.advance(1.0, DoubleArray(288) { 1500.0 }, speedMultiplier = 1e6)
        assertTrue(world[8, 5].elevation < 0.70)
        assertTrue(world[9, 5].elevation > 0.32)
        assertEquals(before, (0 until 288).sumOf { world[it % 24, it / 24].elevation }, 1e-10)
    }

    @Test fun coastalWeatheringBreaksAThinLandStripAndKeepsTheInterior() {
        val world = landscape(40, 12, erosion = 1.0) { x, y ->
            if (x in 8..19 || x in 20..30 && y == 5) 0.37 else 0.26
        }
        val model = SharedTectonics(world, listOf(site(40, 0.0)), IntArray(480))
        model.advance(15.0, DoubleArray(480), speedMultiplier = 1e6)
        assertTrue((23..30).none { world.isLand(it, 5) })
        assertEquals(0.37, world[14, 5].elevation, 1e-10)
    }

    @Test fun seededPartitionAndMovingJunctionHaveOneOwnerPerTile() {
        val w = 14
        val h = 12
        val owners = IntArray(w * h) { i -> if (i % w < 7) 0 else if (i / w < 6) 1 else 2 }
        val mesh = PlatePartition.trace(w, h, owners, smooth = true)
        assertTrue(mesh.valid())
        val actual = IntArray(owners.size)
        mesh.rasterize(actual)
        assertContentEquals(owners, actual)
        val moved = mesh.points.map { mesh.wrap(it + Point(0.21, 0.19)) }
        val result = PlatePartition(w, h, moved, mesh.edges)
        assertTrue(result.valid(mesh))
        result.rasterize(actual)
        assertContentEquals(owners, actual)
        for (i in moved.indices) assertEquals(mesh.owner(mesh.points[i].x, mesh.points[i].y),
            result.owner(moved[i].x, moved[i].y))
    }

    @Test fun segmentCrossingsAreRejectedAcrossThePeriodicSeam() {
        val first = Point(11.8, 3.0)
        val second = Point(0.4, 3.0)
        val crossed = listOf(first, second, Point(0.1, 2.5), Point(0.1, 3.5))
        val edges = listOf(Edge(0, 1, 0, 1), Edge(2, 3, 2, 3))
        assertFalse(PlatePartition(12, 8, crossed, edges).valid())
    }

    @Test fun approachingEdgesCannotPinchIntoAnApparentCrossing() {
        val w = 12
        val h = 8
        val owners = IntArray(w * h) { i -> when {
            i % w < 5 -> 0
            i % w == 5 -> 2
            else -> 1
        } }
        val shape = PlatePartition.trace(w, h, owners)
        val narrow = shape.points.map { point -> when (point.x) {
            5.0 -> point.copy(x = 5.43)
            6.0 -> point.copy(x = 5.57)
            else -> point
        } }
        val candidate = PlatePartition(w, h, narrow, shape.edges)
        assertTrue(candidate.valid())
        assertFalse(candidate.valid(shape))
        assertTrue(shape.valid())
    }

    @Test fun aContactCannotFoldIntoAHairpin() {
        val points = listOf(Point(5.0, 4.0), Point(8.0, 3.3), Point(8.0, 4.7))
        val edges = listOf(Edge(0, 1, 0, 1), Edge(1, 2, 0, 1), Edge(2, 0, 0, 1))
        val shape = PlatePartition(18, 12, points, edges)
        val bent = PlatePartition(18, 12, listOf(Point(2.0, 4.0), points[1], points[2]), edges)
        assertTrue(shape.valid())
        assertTrue(bent.valid())
        assertFalse(bent.valid(shape))
    }

    @Test fun rigidTerrainPreservesMarkersThroughBothSeams() {
        val w = 24
        val h = 18
        val world = landscape(w, h) { x, y ->
            when {
                x >= w - 2 && y >= h - 2 -> 0.75
                x >= w - 3 -> 0.41
                else -> 0.13
            }
        }
        val driver = CrustPlate(100.0, 100.0, REFERENCE_WIDTH / (w * 0.24),
            REFERENCE_HEIGHT / (h * 0.24))
        val model = SharedTectonics(world, listOf(driver), IntArray(w * h))
        val original = model.inventory()
        model.advance(3.0, DoubleArray(w * h), speedMultiplier = 1e6)
        assertEquals(0.75, world[1, 1].elevation, 1e-10)
        assertEquals(0.41, world[0, 5].elevation, 1e-10)
        assertTrue(!world.isLand(4, 5))
        assertEquals(original, model.inventory(), 1e-10)
        assertEquals(0, model.heldSteps)
    }

    @Test fun subductionRecyclesOceanAndLeavesAnArcOffsetFromTheTrench() {
        val w = 24
        val h = 10
        val world = landscape(w, h) { x, _ -> if (x < 12) 0.13 else 0.41 }
        val model = twoPlates(world, 0.20, -0.20)
        val initial = model.inventory()
        model.advance(2.0, DoubleArray(w * h), speedMultiplier = 1e6)
        assertTrue(model.recycledRock > 0.0)
        assertTrue(model.addedRock > 0.0)
        assertTrue(world[10, 5].elevation < world[14, 5].elevation)
        assertTrue(world[14, 5].elevation > 0.41)
        assertEquals(initial + model.addedRock - model.recycledRock, model.inventory(), 1e-7)
    }

    @Test fun continentalMarginReachesTheTrenchAndShortensInPlace() {
        val world = landscape(24, 10) { x, _ -> if (x == 11) 0.13 else 0.41 }
        val model = twoPlates(world, 0.20, -0.20)
        val initial = model.inventory()
        model.advance(6.0, DoubleArray(240), speedMultiplier = 1e6)
        assertTrue(model.recycledRock > 0.0)
        assertTrue(model.shortenedRock > 0.0)
        assertTrue(model.geometryValid())
        assertEquals(2, model.plateCount)
        assertEquals(initial + model.addedRock - model.recycledRock, model.inventory(), 1e-7)
    }

    @Test fun thinningComesBeforeBasaltInAContinentalRift() {
        val world = landscape(24, 10) { _, _ -> 0.41 }
        val model = twoPlates(world, -0.20, 0.20)
        val initial = model.inventory()
        model.advance(4.0, DoubleArray(240), speedMultiplier = 1e6)
        assertTrue(model.riftedRock > 0.0)
        assertEquals(0.0, model.addedRock)
        model.advance(20.0, DoubleArray(240), speedMultiplier = 1e6)
        assertTrue(model.addedRock > 0.0, "The thinned rift should eventually form basalt")
        assertEquals(initial + model.addedRock - model.recycledRock, model.inventory(), 1e-7)
    }

    @Test fun transformSlipMovesTerrainWithoutAddingOrRecyclingRock() {
        val world = landscape(24, 12) { x, y -> if (x == 4 && y == 3) 0.72 else 0.41 }
        val velocity = REFERENCE_HEIGHT * 0.25 / (12 * 0.24)
        val model = SharedTectonics(world, listOf(
            CrustPlate(10.0, 10.0, 0.0, velocity), CrustPlate(20.0, 10.0, 0.0, -velocity)
        ), IntArray(288) { if (it % 24 < 12) 0 else 1 })
        val initial = model.inventory()
        model.advance(4.0, DoubleArray(288), speedMultiplier = 1e6)
        assertEquals(0.72, world[4, 4].elevation, 1e-10)
        assertEquals(0.0, model.recycledRock)
        assertEquals(0.0, model.addedRock)
        assertEquals(initial, model.inventory(), 1e-7)
    }

    @Test fun aNarrowOceanicBandClosesAndItsNeighborsShareTheSeam() {
        val w = 24
        val h = 10
        val world = landscape(w, h) { x, _ -> if (x == 12) 0.13 else 0.41 }
        val owners = IntArray(w * h) { i -> when {
            i % w < 12 -> 0
            i % w == 12 -> 2
            else -> 1
        } }
        val model = SharedTectonics(world, listOf(
            site(w, 0.20), site(w, -0.20), site(w, 0.0)
        ), owners)
        val initial = model.inventory()
        model.advance(3.0, DoubleArray(w * h), speedMultiplier = 1e6)
        assertEquals(2, model.plateCount)
        assertTrue(model.geometryValid())
        assertEquals(0, model.geometryOwner(11.5, 5.5))
        assertEquals(1, model.geometryOwner(13.5, 5.5))
        assertEquals(initial + model.addedRock - model.recycledRock, model.inventory(), 1e-7)
    }

    @Test fun anUnsupportedContinentalClosureKeepsTheCrustAndAdvancesTheClock() {
        val w = 24
        val h = 10
        val world = landscape(w, h) { _, _ -> 0.41 }
        val owners = IntArray(w * h) { i -> when {
            i % w < 12 -> 0
            i % w == 12 -> 2
            else -> 1
        } }
        val model = SharedTectonics(world, listOf(site(w, 0.20), site(w, -0.20), site(w, 0.0)), owners)
        val initial = model.inventory()
        model.advance(10.0, DoubleArray(w * h), speedMultiplier = 1e6)
        assertTrue(model.heldSteps > 0 || model.constrainedMoves > 0)
        assertEquals(10e6, model.effectiveYears)
        assertEquals(3, model.plateCount)
        assertEquals(0.0, model.recycledRock)
        // The opposite seam can keep spreading while the continental band is constrained.
        assertEquals(initial + model.addedRock, model.inventory(), 1e-7)
    }

    @Test fun anOceanicLensClosesBetweenTwoExistingJunctions() {
        val points = listOf(Point(6.0, 1.0), Point(5.8, 3.5), Point(6.2, 3.5), Point(6.0, 6.0),
            Point(6.0, 7.5), Point(0.0, 0.0), Point(0.0, 2.0), Point(0.0, 4.0), Point(0.0, 6.0))
        val edges = listOf(Edge(0, 1, 0, 2), Edge(1, 3, 0, 2), Edge(0, 2, 2, 1), Edge(2, 3, 2, 1),
            Edge(3, 4, 0, 1), Edge(4, 0, 0, 1), Edge(5, 6, 1, 0), Edge(6, 7, 1, 0),
            Edge(7, 8, 1, 0), Edge(8, 5, 1, 0))
        val shape = PlatePartition(12, 8, points, edges)
        assertTrue(shape.valid())
        assertEquals(2, shape.owner(5.9, 3.5))
        val closed = checkNotNull(shape.closeStrip(2, listOf(0, 1), listOf(2, 3)))
        assertEquals(0, closed.owner(5.9, 3.5))
        assertEquals(1, closed.owner(6.1, 3.5))
        assertTrue(closed.valid())
    }

    private fun twoPlates(world: World, ux: Double, vx: Double) = SharedTectonics(world, listOf(
        site(world.width, ux), site(world.width, vx)
    ), IntArray(world.width * world.height) { if (it % world.width < world.width / 2) 0 else 1 })

    private fun site(width: Int, velocity: Double) =
        CrustPlate(100.0, 100.0, velocity * REFERENCE_WIDTH / (width * 0.24), 0.0)

    private fun landscape(width: Int, height: Int, erosion: Double = 0.0, at: (Int, Int) -> Double): World {
        val world = World(31742, width, height, TerrainGenerationSettings(erosionStrength = erosion))
        val surface = DoubleArray(width * height) { at(it % width, it / width) }
        world.applyGeography(surface, DoubleArray(surface.size), DoubleArray(surface.size))
        return world
    }
}
