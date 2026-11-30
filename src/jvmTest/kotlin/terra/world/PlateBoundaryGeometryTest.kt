package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class PlateBoundaryGeometryTest {
    @Test fun newbornCrustJoinsTheFlanksOfSinkingSlabs() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        val tiles = 0 until model.snapshot().tileCount
        var launches = 0
        var slabId = 0
        var started = 0
        repeat(1800) {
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
        assertTrue(launches > 0)
    }

    @Test fun oldOceanicSlabsRenewSeafloorWithoutChangingCrustArea() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        val tiles = 0 until model.snapshot().tileCount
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
        var spreadingTiles = 0
        for (tile in 0 until snapshot.tileCount) {
            val age = snapshot.crustAgeAt(tile)
            if (snapshot.continentalAt(tile) || age !in 1..179) continue
            val plate = snapshot.plateAt(tile)
            val hasSpreadingPath = SurfaceDirection.entries.take(4).any { direction ->
                val neighbor = snapshot.surface.neighbor(tile, direction)
                snapshot.plateAt(neighbor) == plate && !snapshot.continentalAt(neighbor) &&
                    age > snapshot.crustAgeAt(neighbor)
            }
            assertTrue(hasSpreadingPath, "Seafloor tile $tile has no younger path to its ridge on plate $plate")
            spreadingTiles++
        }
        assertTrue(spreadingTiles > 100)
    }

    @Test fun startingPlatesStayConnectedAndExtendOffshore() {
        val width = 96
        val height = 72
        val snapshot = seededModel(width, height).snapshot()
        val visited = BooleanArray(snapshot.tileCount)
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
                for (direction in SurfaceDirection.entries.take(4)) {
                    val next = snapshot.surface.neighbor(current, direction)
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
        assertTrue(contacts > 0 && shelfContacts < contacts)
    }

    @Test fun aNewContinentalRiftShowsOpposingDriftAndARealBoundaryImmediately() {
        val width = 96
        val height = 72
        val model = seededModel(width, height)
        while (model.continentalRifts == 0 && model.millionYears < 1200) model.step()
        assertTrue(model.continentalRifts > 0)

        val snapshot = model.snapshot()
        val tiles = 0 until snapshot.tileCount
        val newPlate = tiles.maxOf(snapshot::plateAt)
        val rift = tiles.first { snapshot.plateAt(it) == newPlate && snapshot.boundaryAt(it) == PlateBoundary.RIFT }
        val drift = snapshot.driftAt(rift)
        val neighbors = SurfaceDirection.entries.take(4).map { snapshot.surface.neighbor(rift, it) }
        assertTrue(neighbors.any {
            val otherDrift = snapshot.driftAt(it)
            snapshot.plateAt(it) != newPlate && snapshot.continentalAt(it) &&
                drift.east * otherDrift.east + drift.south * otherDrift.south < 0.0
        })
    }

    @Test fun plateBoundariesStayLocalizedOnTheSphericalSurface() {
        val width = 283
        val height = 212
        val model = seededModel(width, height)
        repeat(500) { model.step() }
        val snapshot = model.snapshot()
        val boundaryTiles = (0 until snapshot.tileCount).count { tile ->
            SurfaceDirection.entries.take(4).any { snapshot.plateAt(snapshot.surface.neighbor(tile, it)) != snapshot.plateAt(tile) }
        }
        assertTrue(boundaryTiles in 1 until snapshot.tileCount / 2)
    }

    private fun seededModel(width: Int, height: Int): Tectonics {
        val seed = 31742
        val settings = TerrainGenerationSettings()
        val surface = CubedSphereSurface.forMapDimensions(width, height)
        val terrain = TerrainGenerator(seed, settings, surface).generate()
        return Tectonics(seed, FloatArray(terrain.size) { ((terrain[it] - settings.seaLevel) * 10_000).toFloat() }, surface)
    }
}
