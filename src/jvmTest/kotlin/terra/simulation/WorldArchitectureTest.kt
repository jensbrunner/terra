package terra.simulation

import java.nio.ByteBuffer
import java.nio.file.Files
import kotlin.test.assertNotNull
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlin.test.assertFailsWith
import terra.climate.DAY_SECONDS
import terra.climate.SEASON_SECONDS
import terra.climate.YEAR_SECONDS
import terra.world.IcosphereSurface
import terra.world.TerrainGenerationSettings

class WorldArchitectureTest {
    private val request = WorldRequest(width = 48, height = 36, frequency = 5,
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

    @Test fun surfaceAddressesAndTerrainDoNotDependOnMapDimensions() {
        val first = snapshot(WorldSimulation(request))
        val second = snapshot(WorldSimulation(request.copy(width = 144, height = 72)))
        assertEquivalent(first, second)
        assertEquals(first.world.surface.tileAt(0.54, 0.18), second.world.surface.tileAt(0.54, 0.18))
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

    @Test fun priorIcosphereSavesKeepTheirShorelineAndFiles() {
        val directory = Files.createTempDirectory("terra-prior-save")
        try {
            val current = directory.resolve("world-v6.terra")
            val previous = directory.resolve("world-v5.terra")
            val oldest = directory.resolve("world-v4.terra")
            val slot = WorldSaveFile(current, previous, oldest)
            val live = WorldSimulation(request)
            live.advance(5e6 * YEAR_SECONDS)
            val checkpoint = live.checkpoint()
            slot.write(checkpoint)
            val currentBytes = legacyV6(Files.readAllBytes(current), checkpoint)
            Files.write(current, currentBytes)
            assertEquivalent(snapshot(live), snapshot(WorldSimulation.restore(slot.read(4))))
            Files.delete(current)

            // Version 5 has no ocean volume. Its geography uses the solid elevation datum.
            val gridOffset = 5 * Int.SIZE_BYTES
            val terrainBytes = 13 * Double.SIZE_BYTES + 3 * Int.SIZE_BYTES
            val epochOffset = 6 * Int.SIZE_BYTES + terrainBytes + 3 * Long.SIZE_BYTES
            val v5 = ByteBuffer.allocate(currentBytes.size - Double.SIZE_BYTES)
            v5.put(currentBytes, 0, epochOffset)
            v5.putInt(Int.SIZE_BYTES, 5)
            val afterVolume = epochOffset + Double.SIZE_BYTES
            v5.put(currentBytes, afterVolume, currentBytes.size - afterVolume)
            Files.write(previous, v5.array())
            val restoredV5 = snapshot(WorldSimulation.restore(slot.read(4)))
            val present = snapshot(live)
            val seaLevel = assertNotNull(present.tectonics).seaLevelMetres
            assertEquals(0.0, assertNotNull(restoredV5.tectonics).seaLevelMetres)
            for (tile in 0 until present.world.surface.tileCount) {
                assertEquals(present.world.heightMetres(tile) + seaLevel, restoredV5.world.heightMetres(tile), 1e-8)
            }
            // Version 4 also had a grid ID and a geological epoch.
            val v4Slot = WorldSaveFile(current, oldest)
            val old = ByteBuffer.allocate(v5.capacity() + Int.SIZE_BYTES + Long.SIZE_BYTES)
            old.put(v5.array(), 0, gridOffset)
            old.putInt(Int.SIZE_BYTES, 4)
            old.putInt(1)
            old.put(v5.array(), gridOffset, epochOffset - gridOffset)
            old.putLong(0L)
            old.put(v5.array(), epochOffset, v5.capacity() - epochOffset)
            Files.write(oldest, old.array())

            val restored = WorldSimulation.restore(v4Slot.read(4))
            assertEquivalent(restoredV5, snapshot(restored))
            old.putInt(gridOffset, 0)
            Files.write(oldest, old.array())
            assertFailsWith<IllegalArgumentException> { v4Slot.read(4) }

            slot.write(restored.checkpoint())
            assertTrue(Files.exists(previous))
            assertTrue(Files.exists(oldest))
            assertEquivalent(snapshot(restored), snapshot(WorldSimulation.restore(slot.read(5))))
        } finally {
            directory.toFile().deleteRecursively()
        }
    }

    @Test fun maxSpeedRunsGeologicalStepsAndHandlesSaveAndPause() {
        val directory = Files.createTempDirectory("terra-max-speed")
        val slot = WorldSaveFile(directory.resolve("world.terra"))
        val worker = SimulationWorker(request, slot)
        try {
            worker.updateControls(SimulationSpeed.MAX, false)
            await { (worker.latestSnapshot()?.progress?.time?.years ?: 0L) >= 2_000_000L }
            val progress = assertNotNull(worker.latestSnapshot()).progress
            assertTrue(progress.deepTime && !progress.rateLimited)
            assertEquals(0.0, progress.pendingSeconds)
            assertEquals(IcosphereSurface.stepYears(request.frequency) * YEAR_SECONDS, progress.quantumSeconds)

            worker.saveWorld()
            await { worker.worldFileStatus?.message == "Saved world" }
            val savedTime = slot.read(request.generation).time
            assertTrue(savedTime.years >= progress.time.years)
            worker.updateControls(SimulationSpeed.MAX, true)
            await { worker.latestSnapshot()?.progress?.paused == true }
            val paused = assertNotNull(worker.latestSnapshot()).progress
            assertTrue(paused.time.years >= savedTime.years)
            assertEquals(0.0, paused.achievedSecondsPerWallSecond)
        } finally {
            worker.close()
            directory.toFile().deleteRecursively()
        }
    }

    private fun legacyV6(current: ByteArray, state: WorldCheckpoint): ByteArray {
        val terrainEnd = 6 * Int.SIZE_BYTES + 12 * Double.SIZE_BYTES + 3 * Int.SIZE_BYTES
        val mountainCutoff = terrainEnd - 2 * Double.SIZE_BYTES
        val geologyBytes = 2 * Long.SIZE_BYTES + 2 * Int.SIZE_BYTES + state.tectonics.plates.sumOf { plate ->
            2 * Int.SIZE_BYTES + 8 * Double.SIZE_BYTES +
                plate.columns.count { it != null } * (Int.SIZE_BYTES + 7 * Double.SIZE_BYTES)
        }
        val count = IcosphereSurface.tileCount(state.request.frequency)
        val plantsEnd = terrainEnd + 2 * Long.SIZE_BYTES + geologyBytes + 1 + Long.SIZE_BYTES + 4 * count * Double.SIZE_BYTES
        val waterEnd = plantsEnd + 10 * count * Double.SIZE_BYTES +
            Int.SIZE_BYTES + (state.climate.water.surfaceWater.lakes.size + 1) * Double.SIZE_BYTES
        return ByteBuffer.allocate(waterEnd + Double.SIZE_BYTES + 2 * count)
            .put(current, 0, mountainCutoff)
            .putInt(Int.SIZE_BYTES, 6)
            .putDouble(0.6)
            .put(current, mountainCutoff, plantsEnd - mountainCutoff)
            .put(ByteArray(2 * count))
            .put(current, plantsEnd, waterEnd - plantsEnd)
            .array()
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
