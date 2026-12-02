package terra.render

import kotlinx.coroutines.CancellationException
import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import terra.world.coordinate
import kotlin.math.PI
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class RegionalLandscapeTest {
    @Test fun wetterDrainageIncisesAndContinuesDownhill() {
        val size = 41
        val centre = size / 2
        val plane = DoubleArray(size * size) { i ->
            val x = i % size
            val y = i / size
            if (y == size - 1) -0.1 else 0.25 + (size - 2 - y) * 0.048 + abs(x - centre) * 0.22
        }
        val erodibility = DoubleArray(plane.size) { 0.8 }
        val dry = erodeLandscape(size, 1.0, plane, plane, DoubleArray(plane.size) { 0.02 }, erodibility) {}
        val wet = erodeLandscape(size, 1.0, plane, plane, DoubleArray(plane.size) { 1.3 }, erodibility) {}
        val middle = centre * size + centre
        assertTrue(wet.height[middle] + 0.01 < dry.height[middle], "Wet ${wet.height[middle]}, dry ${dry.height[middle]}")
        assertTrue(wet.alluvium[middle] > dry.alluvium[middle])
        for (y in 1 until size - 1) {
            assertTrue(wet.height[y * size + centre] > wet.height[(y + 1) * size + centre])
        }
        for (x in 0 until size) assertEquals(-0.1, wet.height[(size - 1) * size + x])
    }

    @Test fun floodedDepressionDoesNotCutAnUphillOutlet() {
        val size = 13
        val centre = size / 2 * size + size / 2
        val basin = DoubleArray(size * size) { 1.25 }.apply { this[centre] = 0.5 }
        val result = erodeLandscape(size, 1.0, basin, basin, DoubleArray(basin.size) { 1.0 },
            DoubleArray(basin.size) { 1.0 }) {}
        assertTrue(result.height[centre] >= basin[centre])
        assertTrue(result.height.all { it.isFinite() && it in 0.5..1.27 })
    }

    @Test fun sedimentReachesShallowShelfNearTheMouth() {
        val size = 43
        val shoreline = 35
        val centre = size / 2
        val terrain = DoubleArray(size * size) { i ->
            val x = i % size
            val y = i / size
            when {
                y >= shoreline + 3 -> -0.2
                y >= shoreline -> -0.014
                else -> 0.2 + (shoreline - y) * 0.067 + abs(x - centre) * 0.23
            }
        }
        val result = erodeLandscape(size, 1.5, terrain, terrain, DoubleArray(terrain.size) { 2.0 },
            DoubleArray(terrain.size) { 0.9 }) {}
        val mouth = shoreline * size + centre
        assertTrue(result.height[mouth] > terrain[mouth])
        assertTrue(result.alluvium[mouth] > 0.0)
        assertEquals(terrain[mouth + size * 3], result.height[mouth + size * 3])
    }

    @Test fun regionalTextureIsDeterministicAndGuardedAtTheDateLine() {
        val request = WorldRequest(frequency = 5)
        val simulation = WorldSimulation(request)
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val fields = GlobeFields(surface).physical(snapshot)
        val projection = GlobeProjection(PI, PI * 0.49)
        val point = projection.forward
        val anchor = surface.tileAtVector(point.x, point.y, point.z)
        assertFailsWith<CancellationException> {
            buildRegionalLandscape(projection, fields, snapshot, anchor) { throw CancellationException() }
        }
        val first = buildRegionalLandscape(projection, fields, snapshot, anchor) {}
        val second = buildRegionalLandscape(projection, fields, snapshot, anchor) {}
        assertContentEquals(first.texture.ints, second.texture.ints)
        val l = GlobeProjection(PI - 0.001, PI * 0.49).forward
        val r = GlobeProjection(-PI + 0.001, PI * 0.49).forward
        val left = assertNotNull(first.sample(l, 1.0))
        val right = assertNotNull(first.sample(r, 1.0))
        assertTrue(abs(left.height - right.height) < 0.15)
        assertEquals(1.0, right.weight)
        assertNull(first.sample(point * -1.0, 1.0))
        val atEdge = (point + projection.right * (REGIONAL_HALF_WIDTH_KM * 0.999 / PLANET_RADIUS_KM)).normalized()
        assertTrue(assertNotNull(first.sample(atEdge, 1.0)).weight < 0.001)
    }

    @Test fun pickedSlantRayMeetsTheRefinedSurface() {
        val request = WorldRequest(frequency = 8)
        val simulation = WorldSimulation(request)
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val fields = GlobeFields(surface).physical(snapshot)
        val tile = (0 until surface.tileCount).maxBy(snapshot.world::heightMetres)
        val coordinate = surface.unitPosition(tile).coordinate()
        val projection = GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
        val landscape = buildRegionalLandscape(projection, fields, snapshot, tile) {}
        val camera = PlanetCamera(projection, 1000.0, 720.0, 12.0, 0.96, fields, region = landscape, refinement = 1.0)
        for (x in listOf(200.0, 500.0, 800.0)) {
            val ray = camera.ray(x, 400.0)
            val hit = assertNotNull(camera.pointAt(x, 400.0))
            var reference = 0.0
            while (reference < 60) {
                val position = camera.eye + ray * reference
                if (position.length() - PLANET_RADIUS_KM <= fields.height(position.normalized(), reference, landscape, 1.0)) break
                reference += 0.015
            }
            assertTrue(reference < 60)
            assertTrue((hit - (camera.eye + ray * reference).normalized()).length() * PLANET_RADIUS_KM < 0.06)
        }
    }
}
