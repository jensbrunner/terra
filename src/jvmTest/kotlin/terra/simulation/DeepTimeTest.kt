package terra.simulation

import java.nio.file.Files
import kotlin.math.abs
import kotlin.math.max
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import terra.climate.DAY_SECONDS
import terra.climate.YEAR_SECONDS
import terra.world.PlateBoundary
import terra.world.PlanetScale
import terra.world.TectonicState
import terra.world.World
import terra.world.WorldSnapshot

class DeepTimeTest {
    @Test fun startingBasinDepthsPreserveTheGeneratedShorelineAndShallows() {
        val request = WorldRequest(width = 72, height = 36, frequency = 10)
        val initial = snapshot(WorldSimulation(request)).world
        val generated = World(request.seed, request.width, request.height, request.terrain, initial.surface).snapshot(0)

        for (tile in 0 until initial.surface.tileCount) {
            val height = generated.heightMetres(tile)
            assertEquals(generated.isOcean(tile), initial.isOcean(tile), "Shoreline changed at tile $tile")
            if (height >= -100.0) assertEquals(height, initial.heightMetres(tile), 1e-8)
        }
    }

    @Test fun icosphereHistoryPreservesMaterialAndResumesFromDisk() {
        val request = WorldRequest(width = 72, height = 36, frequency = 10)
        val live = WorldSimulation(request)
        val initial = snapshot(live)
        val initialCheckpoint = live.checkpoint()
        val initialCrust = initialCheckpoint.tectonics
        val initialMass = mass(initialCrust, initial.world)
        val water = assertNotNull(initialCrust.oceanWaterCubicMetres)
        assertEquals(water, waterVolume(initial.world), water * 1e-10)

        live.advance(1_021_500_000.0 * YEAR_SECONDS)
        live.advance(43 * DAY_SECONDS + 0.125, deepTime = false)
        val aged = snapshot(live)
        val agedCheckpoint = live.checkpoint()
        val crust = agedCheckpoint.tectonics
        assertEquals(initialCheckpoint.totalWaterCubicMetres, agedCheckpoint.totalWaterCubicMetres)
        val geology = assertNotNull(aged.tectonics)
        assertTrue(abs(geology.seaLevelMetres) > 1.0)
        val ocean = assertNotNull(crust.oceanWaterCubicMetres)
        assertEquals(ocean, waterVolume(aged.world), ocean * 1e-10)
        assertTrue(ocean in water * 0.55..water * 1.01)
        assertEquals(PlanetTime(1_021_500_000L, 3_715_200_125L), aged.progress.time)
        assertEquals(initialMass, mass(crust, aged.world), initialMass * 1e-10)
        assertTrue(crust.nextPlateId > initialCrust.nextPlateId, "No plate lifecycle events")
        assertTrue(crust.plates.all { plate -> plate.columns.all { it == null || it.thickness < 80_000 } })
        val tiles = 0 until aged.world.surface.tileCount
        val land = tiles.sumOf { if (aged.world.isOcean(it)) 0.0 else aged.world.surface.areaFraction(it) }
        assertTrue(land in 0.1..0.6, "Exposed land fraction was $land")
        val lowlands = tiles.sumOf {
            if (aged.world.heightMetres(it) in 0.0..1000.0) aged.world.surface.areaFraction(it) else 0.0
        }
        val mountains = tiles.sumOf {
            if (aged.world.heightMetres(it) > 2800) aged.world.surface.areaFraction(it) else 0.0
        }
        assertTrue(lowlands > mountains, "Lowlands covered ${lowlands / land} of land and mountains covered ${mountains / land}")
        assertTrue(geology.sampledAreaFraction >= 0.93)
        assertTrue(tiles.any { geology.boundary(it) == PlateBoundary.SUBDUCTION })
        assertTrue(tiles.any { geology.continentalFraction(it) < 0.15 && geology.crustAgeMyr(it) < 15 })
        assertTrue(tiles.all { aged.world.heightMetres(it).isFinite() })
        assertTrue(tiles.all { aged.world.isOcean(it) != aged.drainage.isLandSurfaceTile(it) })
        assertTrue(tiles.filter(aged.world::isOcean).all {
            aged.weather.soilWaterAtSurfaceTile(it) == 0.0 && aged.world.treeCoverAtSurfaceTile(it) == 0.0
        })

        val directory = Files.createTempDirectory("terra-deep-time")
        try {
            val file = WorldSaveFile(directory.resolve("world.terra"))
            file.write(live.checkpoint())
            val saved = file.read(1)
            assertEquals(ocean, saved.tectonics.oceanWaterCubicMetres)
            val restored = WorldSimulation.restore(saved)
            assertEquals(request.frequency, restored.request.frequency)
            assertEquivalent(aged, snapshot(restored))

            val interval = 2_172_345.0 * YEAR_SECONDS
            live.advance(interval)
            restored.advance(interval / 2)
            restored.advance(interval / 2)
            assertEquivalent(snapshot(live), snapshot(restored))

            live.advance(24 * DAY_SECONDS, deepTime = false)
            restored.advance(24 * DAY_SECONDS, deepTime = false)
            assertEquivalent(snapshot(live), snapshot(restored))
        } finally {
            directory.toFile().deleteRecursively()
        }
    }

    @Test fun ordinaryTimeRetainsMillisecondsAfterABillionYears() {
        val end = PlanetTime(1_300_000_000L, PlanetTime.MILLIS_PER_YEAR - 3)
        val next = end.advance(0.005)
        assertEquals(PlanetTime(1_300_000_001L, 2), next)
        assertEquals(0.005, next.secondsSince(end), 1e-8)
    }

    private fun mass(geology: TectonicState, world: WorldSnapshot) = geology.plates.sumOf { plate ->
        plate.columns.indices.sumOf { tile ->
            (plate.columns[tile]?.buoyantThickness ?: 0.0) * world.surface.areaFraction(tile)
        }
    }

    private fun waterVolume(world: WorldSnapshot) = (0 until world.surface.tileCount).sumOf {
        max(0.0, -world.heightMetres(it)) * world.surface.areaFraction(it)
    } * PlanetScale.SURFACE_SQUARE_METRES

    private fun snapshot(simulation: WorldSimulation) = simulation.snapshot(
        SimulationProgress(simulation.request.generation, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false)
    )

    private fun assertEquivalent(expected: WorldPresentationSnapshot, actual: WorldPresentationSnapshot) {
        assertEquals(expected.progress.time, actual.progress.time)
        val first = assertNotNull(expected.tectonics)
        val second = assertNotNull(actual.tectonics)
        assertEquals(first.seaLevelMetres, second.seaLevelMetres)
        for (tile in 0 until actual.world.surface.tileCount) {
            assertEquals(expected.world.heightMetres(tile), actual.world.heightMetres(tile))
            assertEquals(expected.world.treeCoverAtSurfaceTile(tile), actual.world.treeCoverAtSurfaceTile(tile))
            assertEquals(expected.weather.soilWaterAtSurfaceTile(tile), actual.weather.soilWaterAtSurfaceTile(tile))
            assertEquals(expected.weather.precipitationAtSurfaceTile(tile), actual.weather.precipitationAtSurfaceTile(tile))
            assertEquals(expected.drainage.dischargeCubicMetresPerSecond(tile), actual.drainage.dischargeCubicMetresPerSecond(tile))
            assertEquals(first.crustAgeMyr(tile), second.crustAgeMyr(tile))
            assertEquals(first.plateId(tile), second.plateId(tile))
        }
    }
}
