package terra.world

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import terra.climate.ClimateSimulation
import terra.climate.YEAR_SECONDS
import terra.world.PlateTectonics.Drift

class PlateTectonicsTest {
    @Test fun aCompressedSutureMaturesWhileTheFrontStaysConnected() {
        val suture = PlateTectonics.Collision()
        val broken = PlateTectonics.Collision()
        repeat(50) {
            suture.recordFront(0.36)
            broken.recordFront(0.36)
        }
        assertFalse(suture.canWeld)
        repeat(35) {
            suture.recordFront(0.0)
            broken.recordFront(null)
        }
        assertTrue(suture.canWeld)
        assertFalse(broken.canWeld)
        assertEquals(18.0, suture.shortening, 1e-10)
    }

    @Test fun crustAndCoverMoveAcrossTheWorldSeam() {
        val world = landscape(32, 24) { x, y -> if (x == 31 && y == 23) 0.57 else 0.08 }
        val count = world.width * world.height
        world.applyGeography(elevations(world), DoubleArray(count) { if (it == count - 1) 0.75 else 0.0 }, DoubleArray(count))
        val model = PlateTectonics(world, IntArray(count), listOf(Drift(283.0 / 32, 212.0 / 24)))
        val before = world.snapshot(0)
        val parcel = before.crustId(31, 23)
        advance(world, model, 1)
        val after = world.snapshot(0)
        assertEquals(0.57, after[0, 0].elevation)
        assertEquals(0.75, after.treeCover(0, 0))
        assertEquals(0 to 0, after.locateCrust(parcel))
        assertEquals(31 to 23, before.locateCrust(parcel))
    }

    @Test fun sustainedCollisionBuildsAContinuousBeltBeforeWelding() {
        val world = landscape(96, 64) { _, y -> if (y in 16..47) 0.40 else 0.1 }
        val owners = IntArray(96 * 64) { it % 96 / 16 }
        val model = PlateTectonics(world, owners, List(6) { when (it) {
            2 -> Drift(0.21, 0.0)
            3 -> Drift(-0.21, 0.0)
            else -> Drift(0.0, 0.0)
        } })
        advance(world, model, 20)
        assertEquals(0, model.welds)
        assertTrue(world.plateLines.any { it.kind == PlateBoundary.COLLISION })
        assertTrue((16..47).count { y -> (43..52).any { x -> world[x, y].elevation > 0.55 } } >= 24)
        advance(world, model, 50)
        assertEquals(0, model.welds)
        assertTrue(world.plateLines.any { it.kind == PlateBoundary.COLLISION })
        advance(world, model, 70)
        assertTrue(model.welds > 0)
        assertTrue((16..47).count { y -> (43..52).count { x -> world[x, y].elevation > 0.6 } >= 2 } >= 24)

        val welded = world.snapshot(0)
        val crest = welded.crustId(46, 32)
        val foothill = welded.crustId(42, 32)
        advance(world, model, 100)
        val relaxed = world.snapshot(0)
        val (cx, cy) = assertNotNull(relaxed.locateCrust(crest))
        val (fx, fy) = assertNotNull(relaxed.locateCrust(foothill))
        assertTrue(relaxed[cx, cy].elevation < welded[46, 32].elevation)
        assertTrue(relaxed[fx, fy].elevation > welded[42, 32].elevation)
        assertTrue(relaxed[cx, cy].elevation > 0.6)
    }

    @Test fun scatteredContinentalContactsDoNotWeldThePlates() {
        val width = 96
        val height = 64
        val world = landscape(width, height) { x, y ->
            if (x in 33..62 && y in 8..56 && y % 10 < 4) 0.4 else 0.1
        }
        val owners = IntArray(width * height) { it % width / 16 }
        val model = PlateTectonics(world, owners, List(6) { id ->
            Drift(if (id == 2) 0.21 else if (id == 3) -0.21 else 0.0, 0.0)
        })
        assertTrue(world.plateLines.any { it.kind == PlateBoundary.COLLISION })
        advance(world, model, 150)
        assertEquals(0, model.welds)
    }

    @Test fun separateObliqueFrontsDoNotCancelAContinentalWeld() {
        val width = 283
        val height = 212
        val world = landscape(width, height) { x, y ->
            if (x in 77..206 && (y in 7..43 || y in 57..93)) 0.40 else 0.12
        }
        val owners = IntArray(width * height) { i ->
            val x = i % width
            val y = i / width
            val front = 92 + 2 * if (y <= 50) y else (100 - y).coerceAtLeast(0)
            when {
                x < 31 -> 0
                x < 62 -> 1
                x < front -> 2
                x < 221 -> 3
                x < 252 -> 4
                else -> 5
            }
        }
        val model = PlateTectonics(world, owners, List(6) { id ->
            Drift(if (id == 2) 0.30 else if (id == 3) -0.30 else 0.0, 0.0)
        })
        advance(world, model, 100)
        assertEquals(0, model.welds)
        advance(world, model, 75)
        assertEquals(1, model.welds)
        assertTrue(3 !in world.plateIds)
    }

    @Test fun aSmallerPlateYieldsToTheLargerPlateAtAContinentalCollision() {
        val width = 283
        val height = 64
        val boundary = 237
        val world = landscape(width, height) { _, _ -> 0.40 }
        val owners = IntArray(width * height) { if (it % width < boundary) 0 else 1 }
        val model = PlateTectonics(world, owners, listOf(Drift(0.25, 0.0), Drift(-0.25, 0.0)))
        val before = world.snapshot(0)
        val large = before.crustId(boundary - 12, 20)
        val small = before.crustId(boundary + 12, 20)
        advance(world, model, 80)
        val after = world.snapshot(0)
        assertTrue(assertNotNull(after.locateCrust(large)).first > boundary - 12)
        assertTrue(assertNotNull(after.locateCrust(small)).first > boundary + 12)
        assertEquals(0, model.welds)
    }

    @Test fun diagonalBordersRoundTheirCornersAndJoinAcrossTheMapSeam() {
        val world = landscape(48, 24) { _, _ -> 0.1 }
        val count = world.width * world.height
        PlateTectonics(world, IntArray(count) { (it % 48 + it / 48 * 2) % 48 / 8 },
            List(6) { Drift(0.0, 0.0) })
        assertTrue(world.plateLines.any { it.x1 * 4 % 1 != 0.0 && it.x1 != it.x2 && it.y1 != it.y2 })
        val endpoints = world.plateLines.flatMap {
            listOf(wrapPosition(it.x1, 48.0) to wrapPosition(it.y1, 24.0),
                wrapPosition(it.x2, 48.0) to wrapPosition(it.y2, 24.0))
        }
        assertTrue(endpoints.groupingBy { it }.eachCount().values.all { it == 2 })
    }

    @Test fun diagonalShearDoesNotCreateInterlockingCrustStrips() {
        val size = 72
        val count = size * size
        val world = landscape(size, size) { _, _ -> 0.10 }
        val owners = IntArray(count) { (it % size + it / size) % size / (size / 2) }
        val velocities = listOf(1, -1).map { sign ->
            Drift(sign * 283.0 / (4 * size), -sign * 212.0 / (4 * size))
        }
        val model = PlateTectonics(world, owners, velocities)
        advance(world, model, 80)
        assertContentEquals(owners, world.plateIds)
        assertEquals((0 until count).map { it.toLong() }.toSet(), world.crustIds.toSet())
    }

    @Test fun obliqueTransformAdvectsCrustWithoutCreatingGaps() {
        val size = 72
        val count = size * size
        val world = landscape(size, size) { _, _ -> 0.10 }
        val owners = IntArray(count) { (it % size + 2 * (it / size)) % size / (size / 2) }
        val velocities = listOf(1, -1).map { sign ->
            Drift(sign * 0.38 * 283 / size, -sign * 0.19 * 212 / size)
        }
        val model = PlateTectonics(world, owners, velocities)
        val rain = DoubleArray(count)
        repeat(40) {
            model.advance(1_000_000.0, rain)
            assertTrue(world.seafloorAges.all { age -> age >= OceanFloor.OLD_AGE })
        }
        assertContentEquals(owners, world.plateIds)
        assertTrue(world.crustIds.indices.any { world.crustIds[it] != it.toLong() })
        assertEquals((0 until count).map { it.toLong() }.toSet(), world.crustIds.toSet())
    }

    @Test fun transformMotionDoesNotBuildCollisionRelief() {
        val world = landscape(48, 24) { _, _ -> 0.40 }
        val count = world.width * world.height
        val model = PlateTectonics(world, IntArray(count) { it % 48 / 8 },
            List(6) { Drift(0.0, if (it % 2 == 0) 0.6 else -0.6) })
        advance(world, model, 25)
        assertEquals(0, model.welds)
        assertTrue(world.plateLines.all { it.kind == PlateBoundary.TRANSFORM })
        assertTrue(elevations(world).all { it == 0.40 })
    }

    @Test fun blockedContinentalGroundKeepsItsIdentityWhenItCanStayPut() {
        val width = 283
        val height = 40
        val world = landscape(width, height) { x, y ->
            if (y == 5 && x in 4..14 || x == 5 && y == 9) 0.4 else 0.1
        }
        val owners = IntArray(width * height)
        for (x in 4..13) owners[5 * width + x] = 1
        owners[9 * width + 5] = 1
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(283.0 / width, 0.0)))
        val before = world.snapshot(0)
        advance(world, model, 1)
        val after = world.snapshot(0)
        for (x in 4..14) assertEquals(x to 5, after.locateCrust(before.crustId(x, 5)))
        assertEquals(6 to 9, after.locateCrust(before.crustId(5, 9)))
    }

    @Test fun convergenceConsumesOceanCrustAndSpreadingCreatesNewGround() {
        val width = 48
        val height = 24
        val world = landscape(width, height) { x, _ -> if (x in 16..23) 0.37 else 0.10 }
        val owners = IntArray(width * height) { it % width / 8 }
        val model = PlateTectonics(world, owners, List(6) { if (it == 2) Drift(283.0 / width, 0.0) else Drift(0.0, 0.0) })
        val before = world.snapshot(0)
        val submerged = before.crustId(24, 5)
        val continental = before.crustId(23, 5)
        advance(world, model, 1)
        val after = world.snapshot(0)
        assertNull(after.locateCrust(submerged))
        assertEquals(24 to 5, after.locateCrust(continental))
        assertTrue(after.crustId(16, 5) >= width * height)
        assertNotNull(after.locateCrust(after.crustId(16, 5)))
        assertEquals(0, after.seafloorAgeMyr(16, 5))
        assertNull(after.seafloorAgeMyr(24, 5))
        val newCrust = after.crustId(16, 5)
        val originalDepth = after[16, 5].elevation
        advance(world, model, 3)
        val later = world.snapshot(0)
        val position = assertNotNull(later.locateCrust(newCrust))
        assertEquals(3, later.seafloorAgeMyr(position.first, position.second))
        assertTrue(later[position.first, position.second].elevation < originalDepth)
    }

    @Test fun preservingTheLastPlateRemnantDoesNotStopDistantPlateMotion() {
        val width = 283
        val height = 40
        val world = landscape(width, height) { x, y -> if (x == 20 && y == 10) 0.40 else 0.10 }
        val owners = IntArray(width * height) {
            when (it % width) {
                in 0..69 -> 0
                in 70..151 -> 2
                else -> 3
            }
        }
        owners[10 * width + 21] = 1
        val model = PlateTectonics(world, owners, listOf(
            Drift(1.0, 0.0), Drift(0.0, 0.0), Drift(0.0, 0.0), Drift(0.0, 212.0 / height)
        ))
        val before = world.snapshot(0)
        advance(world, model, 1)
        val after = world.snapshot(0)
        assertEquals(4, after.plateCount)
        assertEquals(21 to 10, after.locateCrust(before.crustId(21, 10)))
        assertEquals(20 to 10, after.locateCrust(before.crustId(20, 10)))
        assertEquals(210 to 21, after.locateCrust(before.crustId(210, 20)))
    }

    @Test fun initialRidgesCarryYoungerFloorWithoutChangingCoastlines() {
        val world = World(31742)
        val initial = elevations(world)
        PlateTectonics(world)
        val geology = world.snapshot(0)
        val ocean = initial.indices.filter { initial[it] < world.seaLevel - 0.065 }
        assertTrue(ocean.any { geology.seafloorAgeMyr(it % world.width, it / world.width) == 12 })
        assertTrue(ocean.any { geology.seafloorAgeMyr(it % world.width, it / world.width) == OceanFloor.OLD_AGE })
        assertEquals(initial.map { it >= world.seaLevel }, elevations(world).map { it >= world.seaLevel })
    }

    @Test fun anOceanicArcBuildsIslandsWithSubmergedGaps() {
        val width = 283
        val height = 48
        val world = landscape(width, height) { _, _ -> 0.15 }
        val owners = IntArray(width * height) { if (it % width < width / 2) 1 else 0 }
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(0.24, 0.0)))
        val marker = world.snapshot(0).crustId(160, 24)
        advance(world, model, 80)
        val (interior, row) = assertNotNull(world.snapshot(0).locateCrust(marker))
        val rowsWithIslands = (0 until height).count { y ->
            (interior - 19..interior - 13).any { x -> world.isLand(x, y) }
        }
        assertTrue(rowsWithIslands in 8..38, "Arc islands occupy ${rowsWithIslands} rows")
        assertEquals(0.15, world[interior, row].elevation)
    }

    @Test fun aHotspotKeepsBuildingAsAnOlderVolcanoDriftsAwayAndSettles() {
        val world = World(123)
        val model = PlateTectonics(world)
        val x = 57
        val y = 168
        val rain = DoubleArray(world.width * world.height) { 1000.0 }
        assertFalse(world.isLand(x, y))
        model.advance(60_000_000.0, rain)
        val active = world.snapshot(0)
        assertTrue(world.isLand(x, y))
        val volcano = active.crustId(x, y)

        model.advance(120_000_000.0, rain)
        val later = world.snapshot(0)
        val (oldX, oldY) = assertNotNull(later.locateCrust(volcano))
        assertTrue(oldX - x > 4)
        assertTrue(later[oldX, oldY].elevation < active[x, y].elevation)
        assertTrue(later[x, y].elevation > later[oldX, oldY].elevation)
        assertTrue(world.isLand(x, y))
    }

    @Test fun thickVolcanicIslandsCanDockWithContinentalCrust() {
        val width = 283
        val height = 48
        val world = landscape(width, height) { x, _ -> if (x in 155..225) 0.40 else 0.14 }
        val owners = IntArray(width * height) {
            when (it % width) {
                in 0..119 -> 2
                in 120..154 -> 1
                else -> 0
            }
        }
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(0.13, 0.0), Drift(0.46, 0.0)))
        advance(world, model, 65)
        val before = world.snapshot(0)
        val islands = owners.indices.mapNotNull { i ->
            val x = i % width
            val y = i / width
            before.crustId(x, y).takeIf {
                before.plateId(x, y) == 1 && world.isLand(x, y) && before.seafloorAgeMyr(x, y) != null
            }
        }
        advance(world, model, 85)
        val after = world.snapshot(0)
        assertTrue(islands.any { id ->
            val (x, y) = after.locateCrust(id) ?: return@any false
            after.plateId(x, y) == 0 && after.seafloorAgeMyr(x, y) == null
        })
        assertEquals(0, model.welds)
    }

    @Test fun subductionShapesABroadTrenchAndAnOuterRise() {
        val width = 283
        val height = 40
        val world = landscape(width, height) { _, _ -> 0.10 }
        val owners = IntArray(width * height) { if (it % width < width / 2) 1 else 0 }
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(0.22, 0.0)))
        advance(world, model, 35)
        val axis = world[140, 20].elevation
        val slope = world[138, 20].elevation
        assertTrue(axis < slope && slope < 0.10)
        assertTrue(world[135, 20].elevation > 0.10)
        assertEquals(0.10, world[125, 20].elevation)
    }

    @Test fun trenchBendingRelaxesWhenConvergenceEnds() {
        val width = 16
        val floor = TrenchRelief(width, 16, 1.0, 1.0)
        val tile = 8 * width + 8
        floor.bend(tile, -1.0, 0.0, 0.25, IntArray(width * 16), BooleanArray(width * 16))
        var depth = floor.deflection(tile, 0.0, 0.10, 0.305)
        assertTrue(depth < -0.01)
        floor.clear()
        repeat(50) { depth = floor.deflection(tile, depth, 0.10, 0.305) }
        assertTrue(kotlin.math.abs(depth) < 0.001)
    }

    @Test fun subductionPullsTheSlabWhileTheRidgePushesTheOverridingPlateAway() {
        val width = 96
        val height = 64
        val world = landscape(width, height) { _, _ -> 0.1 }
        val owners = IntArray(width * height) { if (it % width < width / 2) 1 else 0 }
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(0.16, 0.0)))
        val before = world.snapshot(0)
        advance(world, model, 100)
        val after = world.snapshot(0)
        val slab = assertNotNull(after.locateCrust(before.crustId(10, 20)))
        assertTrue(slab.first > 10 + (100 * 0.16 * width / 283).toInt())
        val overriding = assertNotNull(after.locateCrust(before.crustId(65, 20)))
        assertTrue(overriding.first < 65, "Ridge moved the overriding plate to ${overriding.first}")
        assertEquals(20, overriding.second)
        val newCrust = world.seafloorAges.indices.filter { world.seafloorAges[it] < 100 }
        val upperShare = newCrust.count { world.plateIds[it] == 0 }
        val lowerShare = newCrust.size - upperShare
        assertTrue(upperShare > 0 && kotlin.math.abs(upperShare - lowerShare) <= height)
        assertTrue(world.plateIds.count { it == 1 } < width * height / 2 - height)
    }

    @Test fun anEstablishedOceanicTrenchRetreatsAndOpensSeafloorBehindTheArc() {
        val width = 283
        val height = 48
        val world = landscape(width, height) { _, _ -> 0.10 }
        val owners = IntArray(width * height) {
            when (it % width) {
                in 0..109 -> 2
                in 110..212 -> 1
                else -> 0
            }
        }
        val model = PlateTectonics(world, owners, listOf(Drift(0.07, 0.0), Drift(0.0, 0.0), Drift(0.25, 0.0)))
        val marker = world.snapshot(0).crustId(170, 24)
        advance(world, model, 200)
        val after = world.snapshot(0)
        val (x, y) = assertNotNull(after.locateCrust(marker))
        assertTrue(x < 168)
        assertEquals(24, y)
        assertTrue((190..235).count { assertNotNull(after.seafloorAgeMyr(it, 24)) < 150 } >= 3)
    }

    @Test fun aTrenchPullsOpenARiftInTheMovingPlate() {
        val width = 283
        val height = 64
        val world = landscape(width, height) { x, y ->
            if (x in 28..125 && y in 16..47) 0.40 else 0.10
        }
        val owners = IntArray(width * height) { i -> if (i % width < 200) 1 else 0 }
        val model = PlateTectonics(world, owners, listOf(Drift(0.0, 0.0), Drift(0.16, 0.0)))
        val rain = DoubleArray(width * height)
        var checked = false
        for (age in 10..280 step 10) {
            model.advance(10_000_000.0, rain)
            val before = world.snapshot(0)
            val rift = owners.indices.filter { i ->
                before.plateId(i % width, i / width) == 1 &&
                    before.plateBoundary(i % width, i / width) == PlateBoundary.RIFT &&
                    before.seafloorAgeMyr(i % width, i / width) == null
            }.minByOrNull { before[it % width, it / width].elevation } ?: continue
            val x = rift % width
            val y = rift / width
            model.advance(20_000_000.0, rain)
            val after = world.snapshot(0)
            val moved = assertNotNull(after.locateCrust(before.crustId(x, y)))
            assertTrue(moved.first != x)
            assertTrue(after[moved.first, moved.second].elevation < before[x, y].elevation)
            advance(world, model, 300 - age - 20)
            assertEquals(0, model.fractures)
            advance(world, model, 100)
            assertEquals(1, model.fractures)
            checked = true
            break
        }
        assertTrue(checked, "Expected a visible rift before plate separation")
    }

    @Test fun platesDriftingTogetherDoNotRift() {
        val width = 96
        val height = 64
        val world = landscape(width, height) { x, y ->
            if (x in 24..71 && y in 16..47) 0.40 else 0.10
        }
        val owners = IntArray(width * height) { i -> if (i % width in 24..71 && i / width in 16..47) 0 else 1 }
        val model = PlateTectonics(world, owners, List(2) { Drift(0.28, 0.0) })
        advance(world, model, 800)
        assertEquals(0, model.fractures)
        assertEquals(48 * 32, elevations(world).count { it == 0.40 })
    }

    @Test fun aRiftAtThePlateLimitCanSplitAfterOceanicRemnantsAreCaptured() {
        val width = 283
        val height = 64
        val world = landscape(width, height) { x, y ->
            if (x in 28..125 && y in 16..47) 0.40 else 0.10
        }
        val owners = IntArray(width * height) { i ->
            val x = i % width
            val y = i / width
            when {
                x < 200 -> 7
                x in 220..267 && y in 10..55 -> 1 + (x - 220) / 16 + 3 * ((y - 10) / 23)
                else -> 0
            }
        }
        val model = PlateTectonics(world, owners, List(8) { Drift(if (it == 7) 0.16 else 0.0, 0.0) })
        advance(world, model, 175)
        val rifting = world.snapshot(0)
        assertEquals(8, rifting.plateCount)
        assertEquals(0, model.fractures)
        assertTrue(owners.indices.any { i ->
            val x = i % width
            val y = i / width
            rifting.plateId(x, y) == 7 && rifting.plateBoundary(x, y) == PlateBoundary.RIFT &&
                rifting.seafloorAgeMyr(x, y) == null && rifting[x, y].elevation < 0.397
        })
        advance(world, model, 25)
        val afterCapture = world.snapshot(0)
        val remainingPlates = world.plateIds.toSet()
        assertTrue(model.ridgeCaptures > 0)
        assertEquals(0, model.welds)
        assertTrue(owners.indices.any { i ->
            val x = i % width
            val y = i / width
            rifting.plateId(x, y) !in remainingPlates &&
                afterCapture.locateCrust(rifting.crustId(x, y)) != null
        })
        advance(world, model, 275)
        assertEquals(1, model.fractures)
        assertTrue(world.plateCount in 4..8)
    }

    @Test fun riftShouldersKeepSubsidingAfterTheNewBasinAges() {
        val width = 283
        val height = 40
        val world = landscape(width, height) { _, _ -> 0.40 }
        val owners = IntArray(width * height) { if (it % width < 141) 0 else 1 }
        val model = PlateTectonics(world, owners, listOf(Drift(-0.16, 0.0), Drift(0.16, 0.0)))
        val original = world.snapshot(0)
        val coast = original.crustId(140, 20)
        val shoulder = original.crustId(138, 20)
        val interior = original.crustId(134, 20)
        fun WorldSnapshot.heightOf(parcel: Long): Double {
            val (x, y) = assertNotNull(locateCrust(parcel))
            return this[x, y].elevation
        }

        advance(world, model, 50)
        val beforeCooling = world.snapshot(0)
        assertTrue(assertNotNull(beforeCooling.seafloorAgeMyr(140, 20)) >= 35)
        assertTrue(beforeCooling.heightOf(coast) < beforeCooling.heightOf(shoulder))
        assertTrue(beforeCooling.heightOf(shoulder) < beforeCooling.heightOf(interior))

        advance(world, model, 30)
        val cooled = world.snapshot(0)
        assertTrue(cooled.heightOf(shoulder) < beforeCooling.heightOf(shoulder))
        assertEquals(0.40, cooled.heightOf(interior))
    }

    @Test fun deterministicCrustAcrossUpdateIntervals() {
        val a = World(42, 36, 26)
        val b = World(42, 36, 26)
        val first = PlateTectonics(a)
        val second = PlateTectonics(b)
        val rain = DoubleArray(36 * 26) { 400.0 + it % 36 * 30.0 }
        first.advance(100_000_000.0, rain)
        repeat(500) { second.advance(200_000.0, rain) }
        assertEquals(first.effectiveYears, second.effectiveYears)
        assertContentEquals(a.plateIds, b.plateIds)
        assertContentEquals(a.crustIds, b.crustIds)
        assertContentEquals(elevations(a), elevations(b))
        assertEquals(a.plateLines, b.plateLines)
        assertTrue(a.crustIds.toSet().size == a.crustIds.size)
    }

    @Test fun tinyWorldsStillAdvanceOnTheLiveClimatePath() {
        for (height in 1..2) {
            val world = World(42, 8, height)
            val climate = ClimateSimulation(world)
            climate.advance(10 * YEAR_SECONDS)
            assertEquals(1_000_000.0, climate.geologyStatus.effectiveYears)
            assertEquals(1L, world.geographyRevision)
            assertTrue(elevations(world).all { it.isFinite() })
        }
    }

    private fun landscape(width: Int, height: Int, elevation: (Int, Int) -> Double): World {
        val world = World(20, width, height, TerrainGenerationSettings(erosionStrength = 0.0))
        val count = width * height
        world.applyGeography(DoubleArray(count) { elevation(it % width, it / width) }, DoubleArray(count), DoubleArray(count))
        return world
    }

    private fun elevations(world: World) =
        DoubleArray(world.width * world.height) { world[it % world.width, it / world.width].elevation }

    private fun advance(world: World, model: PlateTectonics, myr: Int) =
        model.advance(myr * 1_000_000.0, DoubleArray(world.width * world.height))
}
