package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class PlateBoundaryGeometryTest {
    @Test fun newbornCrustJoinsTheFlanksOfSinkingSlabs() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        val tiles = 0 until width * height
        var launches = 0
        var slabId = 0
        var started = 0
        repeat(300) {
            model.step()
            val snapshot = model.snapshot()
            if (model.oceanicSlabInitiations > launches) {
                launches = model.oceanicSlabInitiations
                slabId = tiles.maxOf(snapshot::plateAt)
                started = model.millionYears
            }
            if (slabId > 0 && model.millionYears - started < 18) {
                assertTrue(tiles.none { snapshot.plateAt(it) == slabId && snapshot.crustAgeAt(it) == 0 })
            }
        }
        assertTrue(launches > 3)
    }

    @Test fun oldOceanicSlabsRenewSeafloorWithoutChangingCrustArea() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        val tiles = 0 until width * height
        val original = model.snapshot()
        repeat(1800) { model.step() }
        val evolved = model.snapshot()
        assertTrue(model.oceanicSlabInitiations > 0)
        assertEquals(tiles.count(original::continentalAt), tiles.count(evolved::continentalAt))
        assertEquals(model.oceanCreated, model.oceanRecycled)
        assertTrue(tiles.filterNot(evolved::continentalAt).maxOf(evolved::crustAgeAt) < 1200)
    }

    @Test fun initialSeafloorAgesFollowRidgesWithinEachPlate() {
        val width = 283
        val height = 212
        val snapshot = seededModel(width, height).snapshot()
        var diagonalSteps = 0
        for (tile in 0 until width * height) {
            val age = snapshot.crustAgeAt(tile)
            if (snapshot.continentalAt(tile) || age !in 1..179) continue
            val x = tile % width
            val y = tile / width
            val plate = snapshot.plateAt(tile)
            var cardinal = false
            var diagonal = false
            for (dy in -1..1) for (dx in -1..1) {
                val neighbor = worldIndex(x + dx, y + dy, width, height)
                if (snapshot.plateAt(neighbor) != plate || snapshot.continentalAt(neighbor)) continue
                val difference = age - snapshot.crustAgeAt(neighbor)
                if (dx * dy == 0 && difference == 4) cardinal = true
                if (dx * dy != 0 && difference in 5..6) diagonal = true
            }
            assertTrue(cardinal || diagonal, "Seafloor at $x, $y has no spreading path on plate $plate")
            if (!cardinal && diagonal) diagonalSteps++
        }
        assertTrue(diagonalSteps > 100)
    }

    @Test fun startingPlatesStayConnectedAndExtendOffshore() {
        val width = 96
        val height = 72
        val snapshot = seededModel(width, height).snapshot()
        val visited = BooleanArray(width * height)
        val plateIds = mutableSetOf<Int>()
        val queue = ArrayDeque<Int>()
        var contacts = 0
        var shelfContacts = 0
        for (tile in visited.indices) {
            if (visited[tile]) continue
            val plate = snapshot.plateAt(tile)
            assertTrue(plateIds.add(plate), "Plate $plate starts in disconnected pieces")
            queue.addLast(tile)
            visited[tile] = true
            while (queue.isNotEmpty()) {
                val current = queue.removeFirst()
                for (direction in 0..3) {
                    val offset = if (direction < 2) 1 else -1
                    val next = if (direction % 2 == 0) worldIndex(current % width + offset, current / width, width, height)
                        else worldIndex(current % width, current / width + offset, width, height)
                    if (snapshot.plateAt(next) != plate) {
                        contacts++
                        if (snapshot.continentalAt(next) != snapshot.continentalAt(current)) shelfContacts++
                    } else if (!visited[next]) {
                        visited[next] = true
                        queue.addLast(next)
                    }
                }
            }
        }
        assertEquals(snapshot.plateCount, plateIds.size)
        assertTrue(contacts > 0 && shelfContacts * 20 < contacts)
    }

    @Test fun aNewContinentalRiftShowsOpposingDriftAndARealBoundaryImmediately() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        while (model.continentalRifts == 0 && model.millionYears < 1200) model.step()
        assertTrue(model.continentalRifts > 0)

        val snapshot = model.snapshot()
        val tiles = 0 until width * height
        val newPlate = tiles.maxOf(snapshot::plateAt)
        val rift = tiles.first { snapshot.plateAt(it) == newPlate && snapshot.boundaryAt(it) == PlateBoundary.RIFT }
        val drift = snapshot.driftAt(rift)
        val neighbors = listOf(worldIndex(rift % width + 1, rift / width, width, height),
            worldIndex(rift % width - 1, rift / width, width, height),
            worldIndex(rift % width, rift / width + 1, width, height),
            worldIndex(rift % width, rift / width - 1, width, height))
        assertTrue(neighbors.any {
            val otherDrift = snapshot.driftAt(it)
            snapshot.plateAt(it) != newPlate && snapshot.continentalAt(it) &&
                drift.east * otherDrift.east + drift.south * otherDrift.south < 0.0
        })
    }

    @Test fun plateDriftDoesNotCreateLongGridAlignedSeams() {
        val width = 283
        val height = 212
        val model = seededModel(width, height)
        repeat(500) { model.step() }
        val snapshot = model.snapshot()
        for (y in 0 until height) for (x in 0 until width) for (axis in 0..1) {
            val a = snapshot.plateAt(worldIndex(x, y, width, height))
            val b = snapshot.plateAt(worldIndex(x + 1 - axis, y + axis, width, height))
            if (a == b) continue
            val hasStraightSeam = (1 until 24).all { offset ->
                val nextX = x + axis * offset
                val nextY = y + (1 - axis) * offset
                snapshot.plateAt(worldIndex(nextX, nextY, width, height)) == a &&
                    snapshot.plateAt(worldIndex(nextX + 1 - axis, nextY + axis, width, height)) == b
            }
            assertTrue(!hasStraightSeam, "Long grid-aligned border between plates $a and $b")
        }
    }

    @Test fun bothFacesOfADiagonalMarginHaveTheSameNormal() {
        val width = 12
        val adjacent = IntArray(width * width * 4) { index ->
            val x = index / 4 % width
            val y = index / 4 / width
            when (index % 4) {
                0 -> worldIndex(x + 1, y, width, width)
                1 -> worldIndex(x, y + 1, width, width)
                2 -> worldIndex(x - 1, y, width, width)
                else -> worldIndex(x, y - 1, width, width)
            }
        }
        val owners = IntArray(width * width) { if (it % width + it / width < width) 0 else 1 }
        val first = worldIndex(5, 6, width, width)
        val east = adjacent[first * 4]
        val south = adjacent[first * 4 + 1]

        val eastX = plateBoundaryGradient(owners, adjacent, first, east, 0)
        val eastY = plateBoundaryGradient(owners, adjacent, first, east, 1)
        val southX = plateBoundaryGradient(owners, adjacent, first, south, 0)
        val southY = plateBoundaryGradient(owners, adjacent, first, south, 1)
        assertTrue(eastX > 0)
        assertEquals(eastX, eastY)
        assertEquals(eastX, southX)
        assertEquals(eastY, southY)
    }

    private fun seededModel(width: Int, height: Int): Tectonics {
        val seed = 31742
        val settings = TerrainGenerationSettings()
        val terrain = TerrainGenerator(seed, width, height, settings).generate()
        return Tectonics(width, height, seed,
            FloatArray(terrain.size) { ((terrain[it] - settings.seaLevel) * 10_000).toFloat() })
    }
}
