package terra.simulation

import kotlin.math.abs
import kotlin.math.max
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import terra.world.worldIndex

class TectonicStartupTest {
    @Test fun firstTectonicTickKeepsOceanDepthContinuous() {
        val simulation = WorldSimulation(WorldRequest())
        fun snapshot() = simulation.snapshot(
            SimulationProgress(0, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false,
                simulation.millionYears, simulation.calendarSeconds)
        )

        val initial = snapshot()
        simulation.advanceTectonics(1)
        val first = snapshot()
        assertEquals(1, first.tectonics.millionYears)
        var depthChange = 0.0
        var stableOceanTiles = 0
        for (y in 0 until first.world.height) for (x in 0 until first.world.width) {
            val tile = y * first.world.width + x
            val before = initial.tectonics.elevationAt(tile)
            val after = first.tectonics.elevationAt(tile)
            assertEquals(initial.world.seaLevel + before / 10_000.0, initial.world[x, y].elevation)
            assertEquals(first.world.seaLevel + after / 10_000.0, first.world[x, y].elevation)
            assertEquals(!initial.tectonics.oceanAt(tile), initial.drainage.isLandTile(x, y))
            if (before < 0 && after < 0) {
                depthChange += abs(after - before)
                stableOceanTiles++
            }
        }
        assertTrue(stableOceanTiles > 0)
        assertTrue(depthChange / stableOceanTiles < 100.0, "First tick abruptly changed the seafloor")
    }

    @Test fun initialContinentalMarginsGradeIntoTheBasin() {
        val simulation = WorldSimulation(WorldRequest())
        val snapshot = simulation.snapshot(
            SimulationProgress(0, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false,
                simulation.millionYears, simulation.calendarSeconds)
        ).tectonics
        val width = snapshot.width
        val height = snapshot.height
        var shelfEdges = 0
        var abruptEdges = 0
        for (y in 0 until height) for (x in 0 until width) {
            val elevation = snapshot.elevationAt(y * width + x)
            if (elevation >= 0f) continue
            for (axis in 0..1) {
                val next = snapshot.elevationAt(worldIndex(x + 1 - axis, y + axis, width, height))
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
        fun snapshot() = simulation.snapshot(
            SimulationProgress(0, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false,
                simulation.millionYears, simulation.calendarSeconds)
        ).tectonics
        val initial = snapshot()
        val tiles = 0 until initial.width * initial.height
        val volume = tiles.sumOf { max(0.0, -initial.elevationAt(it).toDouble()) }

        var waterlineMoved = false
        for (step in listOf(1, 80, 120, 280)) {
            simulation.advanceTectonics(step)
            val evolved = snapshot()
            val currentVolume = tiles.sumOf { max(0.0, -evolved.elevationAt(it).toDouble()) }
            assertEquals(volume, currentVolume, tiles.count() * 0.01)
            if (abs(evolved.seaLevelMetres - initial.seaLevelMetres) > 1f) waterlineMoved = true
        }
        assertTrue(volume > 0.0)
        assertTrue(waterlineMoved)
    }
}
