package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import terra.hydrology.HydrologyTopology
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

class PlateTectonicsTest {
    private val width = 60
    private val height = 12
    private val boundary = width / 2

    private fun twoPlates(
        west: Double,
        east: Double,
        direction: Double,
        erosion: Double = 0.0,
        tangent: Double = if (direction == 0.0) 1.0 else 0.0,
        elevation: (Int, Int) -> Double = { x, _ -> if (x < boundary) west else east }
    ): Pair<World, PlateTectonics> {
        val world = World(31742, width, height,
            TerrainGenerationSettings(continentScale = 1.0, erosionStrength = erosion))
        world.applyGeography(DoubleArray(width * height) { elevation(it % width, it / width) },
            IntArray(width * height) { it })
        val sites = listOf(
            CrustPlate(REFERENCE_WIDTH / 4, REFERENCE_HEIGHT / 2, 0.0, direction, tangent),
            CrustPlate(REFERENCE_WIDTH * 3 / 4, REFERENCE_HEIGHT / 2, 0.0, -direction, -tangent)
        )
        return world to PlateTectonics(world, sites)
    }

    private fun PlateTectonics.advanceMyr(myr: Int, rain: Double = 0.0) =
        advance(myr.toDouble(), DoubleArray(width * height) { rain }, speedMultiplier = 1_000_000.0)

    @Test fun continentalCollisionRaisesBothSidesOfTheBoundary() {
        val initial = 0.40
        val (world, model) = twoPlates(initial, initial, direction = 1.0)
        model.advanceMyr(6)
        val y = height / 2
        assertEquals(PlateBoundary.COLLISION, world.snapshot(0).plateBoundary(boundary, y))
        assertTrue(world[boundary - 1, y].elevation > initial + 0.05)
        assertTrue(world[boundary, y].elevation > initial + 0.05)
        assertEquals(initial, world[boundary - 5, y].elevation)
    }

    @Test fun continentalOverlapAddsUpliftOnceInsideTheSurvivingPlate() {
        val (world, model) = twoPlates(0.40, 0.46, direction = 1.0)
        val y = height / 2
        model.advanceMyr(22)
        val arriving = world[boundary + 1, y].elevation
        model.advanceMyr(1)
        val scene = world.snapshot(0)
        assertEquals(0, scene.plateId(boundary - 2, y))
        assertEquals(1, scene.plateId(boundary - 1, y))
        assertEquals(PlateBoundary.NONE, scene.plateBoundary(boundary, y))
        val contact = scene[boundary, y].elevation
        assertTrue(contact - arriving > 0.015, "The overlap should raise the surface inside the plate")
        model.advanceMyr(1)
        val ongoing = world[boundary, y].elevation - contact
        assertTrue(ongoing in 0.0..(contact - arriving) * 0.5,
            "Only continuous boundary deformation should remain after the overlap step, observed $ongoing")
    }

    @Test fun sustainedContinentalContactSlowsApproachAndPreservesAlongBoundaryDrift() {
        val marker = 0.87
        val (land, collision) = twoPlates(0.40, 0.40, direction = 1.0, tangent = 0.75) { x, y ->
            if (x == 14 && y == 2) marker else 0.40
        }
        val (ocean, subduction) = twoPlates(0.40, 0.14, direction = 1.0, tangent = 0.75) { x, y ->
            when {
                x == 14 && y == 2 -> marker
                x < boundary -> 0.40
                else -> 0.14
            }
        }
        collision.advanceMyr(60)
        subduction.advanceMyr(60)
        assertEquals(marker, land[15, 3].elevation)
        assertEquals(marker, ocean[17, 3].elevation)
        assertTrue(land[boundary - 1, height / 2].elevation > 0.50)
    }

    @Test fun opposingContinentalFrontsDoNotPushTheMiddlePlateSideways() {
        val world = World(31742, width, height,
            TerrainGenerationSettings(continentScale = 1.0, erosionStrength = 0.0))
        val marker = 0.87
        val terrain = DoubleArray(width * height) { if (it == 2 * width + boundary) marker else 0.40 }
        world.applyGeography(terrain, IntArray(terrain.size) { it })
        val model = PlateTectonics(world, List(3) { plate ->
            CrustPlate(REFERENCE_WIDTH * (plate + 0.5) / 3, REFERENCE_HEIGHT / 2, 0.0, 1.0 - plate, 0.0)
        })
        model.advanceMyr(60)
        assertEquals(marker, world[boundary, 2].elevation)
        assertTrue(world[width / 3, height / 2].elevation > 0.48)
        assertTrue(world[width * 2 / 3, height / 2].elevation > 0.48)
    }

    @Test fun oceanicCrustDivesUnderTheContinentAndDeepensAOneSidedTrench() {
        val ocean = 0.14
        val land = 0.39
        val (world, model) = twoPlates(ocean, land, direction = 1.0)
        val y = height / 2
        model.advanceMyr(6)
        assertEquals(PlateBoundary.SUBDUCTION, world.snapshot(0).plateBoundary(boundary, y))
        assertTrue(world[boundary - 1, y].elevation < ocean - 0.04)
        assertTrue(world[boundary, y].elevation > land + 0.04)
        model.advanceMyr(3)
        val arriving = world[boundary + 1, y].elevation
        model.advanceMyr(1)
        assertEquals(1, world.snapshot(0).plateId(boundary - 1, y))
        assertTrue(world[boundary, y].elevation > arriving + 0.02)
        assertTrue(world[boundary - 2, y].elevation < ocean)
    }

    @Test fun sustainedOceanicSubductionCanBuildAVolcanicIsland() {
        val ocean = 0.14
        val (world, model) = twoPlates(ocean, ocean, direction = 1.0)
        model.advanceMyr(3)
        assertTrue((boundary - 3..boundary + 2).all { x -> (0 until height).all { y -> !world.isLand(x, y) } })
        model.advanceMyr(60)
        val scene = world.snapshot(0)
        assertTrue((boundary - 6..boundary + 5).any { x ->
            (0 until height).any { y -> scene.plateId(x, y) == 0 && world.isLand(x, y) }
        })
        assertTrue((boundary - 6..boundary + 5).none { x ->
            (0 until height).any { y -> scene.plateId(x, y) == 1 && world.isLand(x, y) }
        })
    }

    @Test fun oceanSpreadingBuildsASubmergedRidgeAndContinentalRiftingLowersLand() {
        val deep = 0.09
        val land = 0.40
        val (oceanWorld, ocean) = twoPlates(deep, deep, direction = -1.0)
        val (riftWorld, rift) = twoPlates(land, land, direction = -1.0)
        val y = height / 2
        ocean.advanceMyr(6)
        rift.advanceMyr(6)
        assertEquals(PlateBoundary.SPREADING, oceanWorld.snapshot(0).plateBoundary(boundary, y))
        assertTrue(oceanWorld[boundary, y].elevation in deep + 0.02..<oceanWorld.seaLevel)
        assertEquals(PlateBoundary.RIFT, riftWorld.snapshot(0).plateBoundary(boundary, y))
        assertTrue(riftWorld[boundary, y].elevation < land - 0.03)
        assertEquals(PlateBoundary.COLLISION, riftWorld.snapshot(0).plateBoundary(0, y))
        ocean.advanceMyr(10)
        assertTrue(oceanWorld[boundary, y].elevation > deep)
        assertTrue(!oceanWorld.isLand(boundary, y))
    }

    @Test fun aTwoTileOpeningCreatesCrustBetweenTheSeparatingRims() {
        val y = height / 2
        val (ocean, spreading) = twoPlates(0.18, 0.18, direction = -1.0)
        val (land, rifting) = twoPlates(0.55, 0.55, direction = -1.0)
        spreading.advanceMyr(9)
        // On this wrapped fixture the continents also converge at the opposite seam.
        rifting.advanceMyr(22)
        val oldOcean = ocean[boundary, y].elevation
        val oldLand = land[boundary, y].elevation
        spreading.advanceMyr(1)
        rifting.advanceMyr(1)
        for (x in boundary - 1..boundary) {
            assertTrue(ocean[x, y].elevation in 0.0..<oldOcean - 0.01)
            assertTrue(land[x, y].elevation in land.seaLevel - 0.025..<oldLand - 0.005)
        }
    }

    @Test fun transformMotionLeavesTheElevationAlone() {
        val initial = 0.4
        val (world, model) = twoPlates(initial, initial, direction = 0.0)
        model.advanceMyr(30)
        assertEquals(PlateBoundary.TRANSFORM, world.snapshot(0).plateBoundary(boundary, height / 2))
        for (y in 0 until height) for (x in 0 until width) assertEquals(initial, world[x, y].elevation)
    }

    @Test fun diagonalTransformDoesNotCreateAlternatingRidgesAndRifts() {
        val world = World(31742, 283, 212, TerrainGenerationSettings(
            baseElevation = 0.4, continentScale = 1.0, continentStrength = 0.0,
            regionalStrength = 0.0, detailStrength = 0.0, erosionStrength = 0.0
        ))
        val model = PlateTectonics(world, listOf(
            CrustPlate(111.5, 76.2, 0.0, 1.0, -1.0),
            CrustPlate(171.5, 136.2, 0.0, -1.0, 1.0)
        ))
        model.advance(1.0, DoubleArray(world.width * world.height), speedMultiplier = 1_000_000.0)
        val scene = world.snapshot(0)
        for (x in 136..146) {
            assertEquals(PlateBoundary.TRANSFORM, scene.plateBoundary(x, 247 - x))
            assertEquals(0.4, scene[x, 247 - x].elevation)
        }
    }

    @Test fun roundedDiagonalTransformLeavesItsRasterOverlapAndHoleUndeformed() {
        for (direction in listOf(-1, 1)) {
            val world = World(31742, 283, 212, TerrainGenerationSettings(
                baseElevation = 0.4, continentScale = 1.0, continentStrength = 0.0,
                regionalStrength = 0.0, detailStrength = 0.0, erosionStrength = 0.0
            ))
            val elevation = DoubleArray(world.width * world.height) { 0.4 }
            elevation[100 * world.width + 100] = 0.5
            world.applyGeography(elevation, IntArray(elevation.size) { it })
            // The two velocities have the same normal component along x + y = 247.7.
            // Only the western plate rounds to a move at 2 Myr.
            val model = PlateTectonics(world, listOf(
                CrustPlate(111.5, 76.2, 0.0, 1.25 * direction, -0.75 * direction),
                CrustPlate(171.5, 136.2, 0.0, -0.25 * direction, 0.75 * direction)
            ))
            val before = world.snapshot(0)
            val x = 141
            val eastX = if (direction == 1) x else x + 1
            val y = 247 - eastX
            assertEquals(0, before.plateId(eastX - 1, y))
            assertEquals(1, before.plateId(eastX, y))
            model.advance(2.0, DoubleArray(elevation.size), speedMultiplier = 1_000_000.0)
            assertEquals(0.5, world[100 + direction, 100].elevation)
            assertEquals(0.4, world[x, y].elevation)
        }
    }

    @Test fun rainLowersAPeakAndDepositsDownhill() {
        val peak = 0.70
        val valley = 0.32
        val (world, model) = twoPlates(0.4, 0.4, direction = 0.0, erosion = 1.0) { x, y ->
            when {
                x == 8 && y == 5 -> peak
                x == 9 && y == 5 -> valley
                else -> 0.45
            }
        }
        val before = (0 until width * height).sumOf { world[it % width, it / width].elevation }
        model.advanceMyr(1, rain = 1500.0)
        assertTrue(world[8, 5].elevation < peak)
        assertTrue(world[9, 5].elevation > valley)
        assertEquals(before, (0 until width * height).sumOf { world[it % width, it / width].elevation }, 1e-10)
    }

    @Test fun aBatchedAdvanceKeepsTimeAndPublishesOneGeographyUpdate() {
        val world = World(31742, 60, 44)
        val repeated = World(31742, 60, 44)
        val model = PlateTectonics(world)
        val other = PlateTectonics(repeated)
        val rain = DoubleArray(60 * 44) { 1000.0 }
        val initial = world.snapshot(0)

        model.advance(2_500.0, rain, speedMultiplier = 10_000.0)
        repeat(25) { other.advance(100.0, rain, speedMultiplier = 10_000.0) }

        assertEquals(25_000_000.0, model.effectiveYears)
        assertEquals(1L, world.geographyRevision)
        val updated = world.snapshot(0)
        val expected = repeated.snapshot(0)
        val changed = (0 until 60 * 44).count {
            val x = it % 60
            val y = it / 60
            assertEquals(expected[x, y], updated[x, y])
            assertEquals(expected.plateId(x, y), updated.plateId(x, y))
            initial[x, y].elevation != updated[x, y].elevation
        }
        assertTrue(changed > 60)
        assertTrue((0 until 60 * 44).any { initial.plateId(it % 60, it / 60) != updated.plateId(it % 60, it / 60) })
        assertEquals(0L, initial.geographyRevision)
        assertEquals(8, updated.plateCount)
    }

    @Test fun agedWorldRetainsLandOceanAndActiveBoundaries() {
        val world = World(31742, 60, 44)
        val model = PlateTectonics(world)
        model.advance(30_000.0, DoubleArray(60 * 44) { 1000.0 }, speedMultiplier = 10_000.0)
        val snapshot = world.snapshot(0)
        val land = (0 until 60 * 44).count { i ->
            val elevation = snapshot[i % 60, i / 60].elevation
            assertTrue(elevation.isFinite())
            elevation >= world.seaLevel
        }
        val boundaries = (0 until 60 * 44).map { snapshot.plateBoundary(it % 60, it / 60) }.toSet()
        assertTrue(land in 132..1_980)
        assertTrue(PlateBoundary.COLLISION in boundaries || PlateBoundary.SUBDUCTION in boundaries)
        assertTrue(PlateBoundary.RIFT in boundaries || PlateBoundary.SPREADING in boundaries)
    }

    @Test fun bothSeamsAndCornersWrapForTerrainNoiseAndDrainage() {
        val world = World(42, 24, 18)
        assertEquals(world[23, 17], world[-1, -1])
        assertEquals(world[0, 0], world.snapshot(0)[24, 18])
        val noise = TerrainNoise(TerrainGenerationSettings())
        assertEquals(noise.periodic(3.0, 7.0, 42, 3, 20.0), noise.periodic(286.0, -205.0, 42, 3, 20.0), 1e-12)
        val heights = DoubleArray(25) { 0.8 }.apply { this[24] = 0.1; this[0] = 0.2 }
        val topology = HydrologyTopology(5, 5, heights, BooleanArray(25) { it == 24 })
        assertEquals(24, topology.downstreamIndex[0])
    }
}
