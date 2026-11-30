package terra.simulation

import kotlin.math.abs
import kotlin.math.max
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotSame
import kotlin.test.assertTrue
import terra.climate.DAY_SECONDS
import terra.climate.SEASON_SECONDS
import terra.world.SurfaceDirection

class TectonicStartupTest {
    private fun presentation(simulation: WorldSimulation) = simulation.snapshot(
        SimulationProgress(0, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false,
            simulation.millionYears, simulation.calendarSeconds)
    )

    private fun snapshot(simulation: WorldSimulation) = presentation(simulation).tectonics

    @Test fun firstTectonicTickKeepsOceanDepthContinuous() {
        val simulation = WorldSimulation(WorldRequest())
        val initial = snapshot(simulation)
        simulation.advanceTectonics(1)
        val first = snapshot(simulation)
        assertEquals(1, first.millionYears)
        var depthChange = 0.0
        var stableOceanTiles = 0
        for (tile in 0 until first.tileCount) {
            val before = initial.elevationAt(tile)
            val after = first.elevationAt(tile)
            if (before < 0 && after < 0) {
                depthChange += abs(after - before)
                stableOceanTiles++
            }
        }
        assertTrue(stableOceanTiles > 0)
        assertTrue(depthChange / stableOceanTiles < 100.0, "First tick abruptly changed the seafloor")
    }

    @Test fun tectonicChangesReachThePublishedWorldSnapshot() {
        val simulation = WorldSimulation(WorldRequest(width = 96, height = 72))
        val before = presentation(simulation)
        simulation.advanceTectonics(1)
        val after = presentation(simulation)
        val initial = before.world
        val evolved = after.world

        assertTrue(evolved.elevationRevision > initial.elevationRevision)
        assertTrue(evolved.biomeRevision > initial.biomeRevision)
        assertNotSame(before.weather.normals, after.weather.normals)
        assertTrue((0 until evolved.surface.tileCount).any {
            evolved.cellAtSurfaceTile(it).elevation != initial.cellAtSurfaceTile(it).elevation &&
                before.weather.normals.annualTemperatureC(it) != after.weather.normals.annualTemperatureC(it)
        })
    }

    @Test fun geologicalFastForwardPublishesWeatherForTheCurrentCalendar() {
        val simulation = WorldSimulation(WorldRequest(width = 36, height = 26))
        val before = presentation(simulation)
        simulation.advanceGeological(SEASON_SECONDS + DAY_SECONDS / 4)
        val skipped = presentation(simulation)

        assertEquals(before.world.elevationRevision, skipped.world.elevationRevision)
        val changedSunlight = (0 until before.world.surface.tileCount).any {
            before.weather.nightOpacityAtSurfaceTile(it) != skipped.weather.nightOpacityAtSurfaceTile(it)
        }
        assertTrue(changedSunlight)

        simulation.advance(DAY_SECONDS)
        val resumed = presentation(simulation)
        assertEquals(SEASON_SECONDS + DAY_SECONDS * 1.25, resumed.progress.calendarSeconds)
        assertTrue((0 until before.world.surface.tileCount).any {
            skipped.weather.precipitationBudgetAtSurfaceTile(it) != resumed.weather.precipitationBudgetAtSurfaceTile(it)
        })
    }

    @Test fun initialContinentalMarginsGradeIntoTheBasin() {
        val snapshot = snapshot(WorldSimulation(WorldRequest()))
        var shelfEdges = 0
        var abruptEdges = 0
        for (tile in 0 until snapshot.tileCount) {
            val elevation = snapshot.elevationAt(tile)
            if (elevation >= 0f) continue
            for (direction in SurfaceDirection.entries.take(4)) {
                val next = snapshot.elevationAt(snapshot.surface.neighbor(tile, direction))
                if (next >= 0f || max(elevation, next) <= -3000f) continue
                shelfEdges++
                if (abs(elevation - next) >= 1050f) abruptEdges++
            }
        }
        assertTrue(shelfEdges > 0)
        assertTrue(abruptEdges * 100 < shelfEdges * 3, "The continental slopes have too many abrupt steps")
    }

    @Test fun tectonicMotionDisplacesOceanWaterWithoutChangingItsVolume() {
        val simulation = WorldSimulation(WorldRequest(width = 96, height = 72))
        val initial = snapshot(simulation)
        fun oceanVolume(tectonics: terra.world.TectonicSnapshot) = (0 until tectonics.tileCount).sumOf {
            max(0.0, -tectonics.elevationAt(it).toDouble()) * tectonics.surface.areaFraction(it)
        }
        val volume = oceanVolume(initial)

        var waterlineMoved = false
        for (step in listOf(1, 80, 120, 280)) {
            simulation.advanceTectonics(step)
            val evolved = snapshot(simulation)
            assertEquals(volume, oceanVolume(evolved), 0.0001)
            if (abs(evolved.seaLevelMetres - initial.seaLevelMetres) > 1f) waterlineMoved = true
        }
        assertTrue(volume > 0.0)
        assertTrue(waterlineMoved)
    }
}
