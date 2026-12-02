package terra.render

import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import terra.world.coordinate
import kotlin.math.PI
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class PlanetCameraTest {
    private val simulation = WorldSimulation(WorldRequest(frequency = 9))
    private val progress = SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false)
    private val snapshot = simulation.snapshot(progress)
    private val surface = snapshot.world.surface
    private val globeFields = GlobeFields(surface)
    private val fields = globeFields.physical(snapshot)

    @Test fun descendsToTerrainAndPicksTheSameNadirTile() {
        val tile = (0 until surface.tileCount).maxBy(snapshot.world::heightMetres)
        val target = surface.unitPosition(tile).coordinate()
        val projection = GlobeProjection(target.longitudeRadians, target.latitudeRadians)
        for (range in listOf(PlanetCamera.homeRange, 1200.0, 100.0, FLIGHT_CLEARANCE_KM)) {
            val camera = PlanetCamera(projection, 1100.0, 780.0, range, 0.0, fields)
            val hit = assertNotNull(camera.pointAt(550.0, 390.0))
            assertEquals(tile, surface.tileAtVector(hit.x, hit.y, hit.z))
            if (range == FLIGHT_CLEARANCE_KM) assertEquals(range, camera.clearance, 0.005)
        }
    }

    @Test fun obliqueFlightSeparatesTheSkyFromTheSurfaceAtThePolarSeam() {
        val west = GlobeProjection(-PI, 0.493 * PI)
        val east = GlobeProjection(PI, 0.493 * PI)
        val western = PlanetCamera(west, 1100.0, 780.0, 10.0, 78 * PI / 180, fields)
        val eastern = PlanetCamera(east, 1100.0, 780.0, 10.0, 78 * PI / 180, fields)
        assertNull(western.pointAt(550.0, 1.0))
        val lowerWest = assertNotNull(western.pointAt(550.0, 730.0))
        val lowerEast = assertNotNull(eastern.pointAt(550.0, 730.0))
        assertTrue((lowerWest - lowerEast).length() < 1e-8)
    }

    @Test fun renderingRetainsTerrainAcrossWeatherAndAnchorsDownstreamWater() {
        simulation.advance(snapshot.weather.updateSeconds)
        val updated = globeFields.physical(simulation.snapshot(progress))
        assertTrue(updated.terrain === fields.terrain)
        assertTrue(fields.channels.reaches.isNotEmpty())
        for (reach in fields.channels.reaches) {
            assertTrue(reach.sourceLevel >= reach.outletLevel)
            assertTrue((reach.pointAt(0.0) - reach.start).length() < 1e-10)
            assertTrue((reach.pointAt(1.0) - reach.end).length() < 1e-10)
        }
    }
}
