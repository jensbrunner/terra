package terra.render

import korlibs.image.color.RGBA
import korlibs.image.color.Colors
import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class GlobeRasterTest {
    @Test fun zoomRasterCropsToTheViewportAndKeepsPickingAligned() {
        val camera = GlobeProjection(0.72, 0.25)
        val viewport = GlobeViewport.fit(960.0, 640.0, 4.0, 1.0, preview = false)
        assertEquals(960, viewport.pixelWidth)
        assertEquals(640, viewport.pixelHeight)
        assertTrue(viewport.radiusPixels > viewport.pixelWidth)
        val column = 702
        val row = 484
        val point = assertNotNull(viewport.pointAt(camera,
            viewport.left + (column + 0.5) / viewport.scale, viewport.top + (row + 0.5) / viewport.scale))
        val projected = camera.project(point)
        assertEquals(column - (viewport.pixelWidth - 1) / 2.0, projected.x * viewport.radiusPixels, 1e-10)
        assertEquals(row - (viewport.pixelHeight - 1) / 2.0, projected.y * viewport.radiusPixels, 1e-10)
    }

    @Test fun diagnosticPixelsUseOnlyThePickedSimulationTile() {
        val simulation = WorldSimulation(WorldRequest(width = 72, height = 54, frequency = 12))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val camera = GlobeProjection(0.78, 0.31)
        val width = 133
        val height = 111
        val radius = 52.0
        val raster = GlobeRaster(surface).apply { resize(width, height, radius) }
        val weatherLayer = ClimateLayer.ANNUAL_TEMPERATURE
        fun picked(x: Int, y: Int): Int? {
            val point = camera.pointAt((x - (width - 1) / 2.0) / radius, (y - (height - 1) / 2.0) / radius)
                ?: return null
            return surface.tileAtVector(point.x, point.y, point.z)
        }
        for (showElevation in listOf(false, true)) {
            val overlays = if (showElevation) emptySet() else setOf(weatherLayer)
            raster.draw(camera, snapshot, showElevation, overlays, selectedTile = null, tileGrid = !showElevation)
            for (y in 0 until height) for (x in 0 until width) {
                val tile = picked(x, y)
                val boundary = !showElevation && (picked(x + 1, y)?.let { it != tile } == true ||
                    picked(x, y + 1)?.let { it != tile } == true)
                val expected = when {
                    tile == null -> 0
                    showElevation -> ElevationPalette.color(snapshot.world.heightMetres(tile).toFloat()).value
                    boundary -> Colors["#253b46"].value
                    else -> tileColorAtSurfaceTile(weatherLayer, snapshot.weather, tile).value
                }
                assertEquals(expected, raster.bitmap.ints[y * width + x], "Elevation=$showElevation at pixel $x,$y")
            }
        }
    }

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

    @Test fun mapLayersDoNotLeavePixelsBehindWhenCleared() {
        val simulation = WorldSimulation(WorldRequest(width = 72, height = 54, frequency = 12))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val camera = GlobeProjection(0.0, 0.18)
        val raster = GlobeRaster(surface).apply { resize(260) }
        raster.draw(camera, snapshot, false, emptySet(), null, false)
        val terrain = raster.bitmap.ints.copyOf()
        assertEquals(0, RGBA(terrain[0]).a)
        assertEquals(255, RGBA(terrain[130 * 260 + 130]).a)
        assertEquals(0, RGBA(terrain[130 * 260 + 4]).a)

        raster.draw(camera, snapshot, true, emptySet(), null, false)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, setOf(ClimateLayer.ANNUAL_TEMPERATURE), null, true)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, setOf(ClimateLayer.WIND), null, false)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, emptySet(), surface.tileAt(0.0, 0.18), false)
        assertTrue(!terrain.contentEquals(raster.bitmap.ints))
        raster.draw(camera, snapshot, false, emptySet(), null, false)
        assertContentEquals(terrain, raster.bitmap.ints)
    }
}
