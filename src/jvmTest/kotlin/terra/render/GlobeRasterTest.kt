package terra.render

import korlibs.image.color.RGBA
import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import terra.world.CubedSphereSurface
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class GlobeRasterTest {
    @Test fun drawingAndPickingShareTheOrthographicCamera() {
        for ((longitude, latitude) in listOf(0.0 to 0.0, 2.9 to -0.45, -1.0 to 1.57)) {
            val camera = GlobeProjection(longitude, latitude)
            val screen = camera.project(assertNotNull(camera.pointAt(0.34, -0.72)))
            assertEquals(0.34, screen.x, 1e-12)
            assertEquals(-0.72, screen.y, 1e-12)
            assertTrue(screen.z > 0)
            assertNull(camera.pointAt(0.8, 0.8))
        }
    }

    @Test fun smoothingSamplesBothSidesOfACubeFaceEdge() {
        val size = 24
        val surface = CubedSphereSurface(size)
        val tiles = IntArray(4)
        val fractions = ByteArray(2)
        for (y in listOf(0.9999999, 1.0000001)) {
            val primary = surface.rasterSample(1.0, y, 0.085, tiles, fractions, 0)
            assertEquals(surface.tileAtVector(1.0, y, 0.085), primary)
            assertEquals(setOf(0, 2), tiles.map { it / (size * size) }.toSet())
            assertTrue((fractions[0].toInt() and 255) in 126..129)
        }
    }

    @Test fun mapLayersDoNotLeavePixelsBehindWhenCleared() {
        val simulation = WorldSimulation(WorldRequest(width = 72, height = 54, faceSize = 12))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val camera = GlobeProjection(0.0, 0.18)
        val raster = GlobeRaster(surface).apply { resize(260) }
        raster.draw(camera, snapshot, false, emptySet(), null, false, 1.0)
        val terrain = raster.bitmap.ints.copyOf()
        assertEquals(0, RGBA(terrain[0]).a)
        assertEquals(255, RGBA(terrain[130 * 260 + 130]).a)
        assertTrue(RGBA(terrain[130 * 260 + 4]).a in 1..254)

        raster.draw(camera, snapshot, true, emptySet(), null, false, 1.0)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, setOf(ClimateLayer.ANNUAL_TEMPERATURE, ClimateLayer.CLOUDS), null, true, 1.0)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, setOf(ClimateLayer.WIND), null, false, 1.0)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, emptySet(), surface.tileAt(0.0, 0.18), false, 1.0)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, emptySet(), null, false, 1.0)
        assertContentEquals(terrain, raster.bitmap.ints)
    }
}
