package terra.simulation

import java.nio.file.Files
import kotlin.test.assertNotNull
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue
import terra.climate.DAY_SECONDS
import terra.climate.SEASON_SECONDS
import terra.world.CubedSphereSurface
import terra.world.RegionalTerrain
import terra.world.TerrainGenerationSettings

class WorldArchitectureTest {
    private val request = WorldRequest(width = 48, height = 36, faceSize = 8,
        terrain = TerrainGenerationSettings(seaLevel = 0.34, continentOctaves = 5))

    @Test fun publicationDoesNotChangeSimulationAndTerrainStaysFixed() {
        val observed = WorldSimulation(request)
        val headless = WorldSimulation(request)
        val initial = snapshot(observed)
        observed.advance(SEASON_SECONDS)
        snapshot(observed)
        observed.advance(14 * DAY_SECONDS)
        headless.advance(SEASON_SECONDS + 14 * DAY_SECONDS)
        val evolved = snapshot(observed)
        assertEquivalent(evolved, snapshot(headless))
        assertEquals(SEASON_SECONDS + 14 * DAY_SECONDS, evolved.weather.elapsedSeconds)
        for (tile in 0 until initial.world.surface.tileCount) {
            assertEquals(initial.world.heightMetres(tile), evolved.world.heightMetres(tile))
            assertEquals(initial.world.isOcean(tile), evolved.world.isOcean(tile))
        }
    }

    @Test fun fileRoundTripRestoresTheClockAndContinuesDeterministically() {
        val live = WorldSimulation(request)
        live.advance(29 * DAY_SECONDS)
        live.advance(3 * SEASON_SECONDS)
        live.advance(78 * DAY_SECONDS)
        live.advance(12 * DAY_SECONDS)
        val directory = Files.createTempDirectory("terra-save-test")
        try {
            val slot = WorldSaveFile(directory.resolve("world.terra"))
            slot.write(live.checkpoint())
            val saved = slot.read(6)
            assertEquals(request.copy(generation = 6), saved.request)
            val restored = WorldSimulation.restore(saved)
            assertEquivalent(snapshot(live), snapshot(restored))
            live.advance(SEASON_SECONDS)
            restored.advance(SEASON_SECONDS)
            assertEquivalent(snapshot(live), snapshot(restored))
        } finally {
            directory.toFile().deleteRecursively()
        }
    }

    @Test fun regionalAddressesAndTerrainDoNotDependOnMapDimensions() {
        val first = snapshot(WorldSimulation(request))
        val second = snapshot(WorldSimulation(request.copy(width = 144, height = 72)))
        assertEquivalent(first, second)
        val sphere = first.world.surface as CubedSphereSurface
        val tile = sphere.tileAt(0.54, 0.18)
        val id = sphere.idAt(tile)
        val children = List(4) { id.child(it % 2, it / 2) }
        assertTrue(children.all { it.parent() == id && sphere.baseIndex(it) == tile })
        assertEquals(sphere.cellAreaSquareMetres(id),
            children.sumOf(sphere::cellAreaSquareMetres), 0.01)
        val region = RegionalTerrain(first.world, tile)
        val otherRegion = RegionalTerrain(second.world, tile)
        assertEquals(region.cellAt(63, 63), otherRegion.cellAt(63, 63))
        assertEquals(region.heightMetres(63, 63), otherRegion.heightMetres(63, 63))
        assertNotEquals(region.heightMetres(0, 0), region.heightMetres(63, 63))
    }

    @Test fun desktopWorkerLoadsTheSavedGenerationPaused() {
        val directory = Files.createTempDirectory("terra-worker-save")
        val slot = WorldSaveFile(directory.resolve("world.terra"))
        val worker = SimulationWorker(request, slot)
        try {
            worker.updateControls(SimulationSpeed.ONE_YEAR, true)
            await { worker.latestSnapshot()?.progress?.paused == true }
            val saved = assertNotNull(worker.latestSnapshot())
            worker.saveWorld()
            await { worker.worldFileStatus?.message?.startsWith("Saved world") == true }
            worker.regenerate(request.copy(generation = 1, seed = 184))
            await { worker.latestSnapshot()?.progress?.generation == 1L }
            worker.loadWorld()
            await { worker.latestSnapshot()?.progress?.generation == 2L }
            assertEquals(request.copy(generation = 2), worker.worldFileStatus?.loaded)
            val restored = assertNotNull(worker.latestSnapshot())
            assertTrue(restored.progress.paused)
            assertEquivalent(saved, restored)
        } finally {
            worker.close()
            directory.toFile().deleteRecursively()
        }
    }

    private fun await(condition: () -> Boolean) {
        val deadline = System.nanoTime() + 5_000_000_000
        while (!condition()) {
            assertTrue(System.nanoTime() < deadline, "Worker did not publish the requested state")
            Thread.sleep(5)
        }
    }

    private fun snapshot(simulation: WorldSimulation) = simulation.snapshot(SimulationProgress(
        simulation.request.generation, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false))

    private fun assertEquivalent(a: WorldPresentationSnapshot, b: WorldPresentationSnapshot) {
        assertEquals(a.progress.completedSeconds, b.progress.completedSeconds)
        assertEquals(a.world.surface.tileCount, b.world.surface.tileCount)
        for (tile in 0 until a.world.surface.tileCount) {
            assertEquals(a.world.heightMetres(tile), b.world.heightMetres(tile))
            assertEquals(a.world.treeCoverAtSurfaceTile(tile), b.world.treeCoverAtSurfaceTile(tile))
            assertEquals(a.weather.precipitationBudgetAtSurfaceTile(tile), b.weather.precipitationBudgetAtSurfaceTile(tile))
            assertEquals(a.weather.soilWaterAtSurfaceTile(tile), b.weather.soilWaterAtSurfaceTile(tile))
            assertEquals(a.weather.snowWaterAtSurfaceTile(tile), b.weather.snowWaterAtSurfaceTile(tile))
            assertEquals(a.drainage.dischargeSurfaceTileMmTilesPerDay(tile), b.drainage.dischargeSurfaceTileMmTilesPerDay(tile))
        }
    }
}
