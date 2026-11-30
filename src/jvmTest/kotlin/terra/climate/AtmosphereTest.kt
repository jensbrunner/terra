package terra.climate

import kotlin.test.*
import terra.world.Terrain
import terra.world.World

class AtmosphereTest {
    @Test fun centuryFastForwardMatchesAnnualSteps() {
        val whole = World(31742, 45, 33)
        val split = World(31742, 45, 33)
        for (y in 0 until whole.height) for (x in 0 until whole.width)
            assertTrue(whole[x, y].terrain in listOf(Terrain.PLAINS, Terrain.OCEAN))
        val a = ClimateSimulation(whole)
        val b = ClimateSimulation(split)
        a.advance(100 * YEAR_SECONDS)
        repeat(800) { b.advance(SEASON_SECONDS / 2) }
        val wa = whole.snapshot(0)
        val wb = split.snapshot(0)
        val waterA = a.snapshot()
        val waterB = b.snapshot()
        assertEquals(a.elapsedSeconds, b.elapsedSeconds)
        for (y in 0 until whole.height) for (x in 0 until whole.width) {
            assertEquals(wa[x, y], wb[x, y])
            assertEquals(wa.treeCover(x, y), wb.treeCover(x, y))
            assertEquals(wa.grassCover(x, y), wb.grassCover(x, y))
            assertEquals(waterA.soilWaterMm(x, y), waterB.soilWaterMm(x, y))
            assertEquals(waterA.snowWaterMm(x, y), waterB.snowWaterMm(x, y))
            assertEquals(waterA.drainageMmThisUpdate(x, y), waterB.drainageMmThisUpdate(x, y))
        }
    }

    @Test fun annualClimateDrivesSuccessionAndWeatherStaysBounded() {
        val world = World(42)
        val climate = ClimateSimulation(world)
        val young = world.snapshot(0)
        // Compare succession on the same terrain before climate advances.
        climate.advance(25 * YEAR_SECONDS)
        val mature = world.snapshot(0)
        val weather = climate.snapshot()
        var forestGrew = false
        var startedWithWoods = false
        for (y in 0 until world.height) for (x in 0 until world.width) {
            assertTrue(weather.pressureHpa(x, y) in 800.0..1200.0)
            assertTrue(weather.relativeHumidity(x, y) in 0.0..1.0)
            assertTrue(weather.cloudCover(x, y) in 0.0..1.0)
            assertTrue(weather.precipitationMmPerHour(x, y) >= 0)
            assertTrue(weather.precipitationMmThisUpdate(x, y) in 0.0..weather.annualPrecipitationMm(x, y))
            assertTrue(weather.soilMoisture(x, y) in 0.0..1.0)
            assertTrue(mature.treeCover(x, y) + mature.grassCover(x, y) <= 1.0 + 1e-12)
            if (young[x, y].terrain == Terrain.WOODS) startedWithWoods = true
            if (mature[x, y].terrain == Terrain.WOODS) {
                assertTrue(mature.treeCover(x, y) > young.treeCover(x, y))
                forestGrew = true
            }
        }
        assertTrue(startedWithWoods)
        assertTrue(forestGrew)
    }

    @Test fun seasonalBudgetsAddUpToTheAnnualClimateNormal() {
        val world = World(42, 96, 72)
        val climate = ClimateSimulation(world)
        val initial = climate.snapshot()
        val budgets = List(SEASONS_PER_YEAR) {
            climate.advance(SEASON_SECONDS)
            climate.snapshot()
        }
        var seasonalPrecipitationVaries = false
        for (tile in 0 until world.surface.tileCount) {
            val amounts = budgets.map { it.precipitationBudgetAtSurfaceTile(tile) }
            assertEquals(initial.normals.annualPrecipitationMm(tile), amounts.sum(), 1e-9)
            if (amounts.max() - amounts.min() > 100) seasonalPrecipitationVaries = true
        }
        assertTrue(seasonalPrecipitationVaries)
        budgets.forEach {
            assertSame(initial.normals, it.normals)
            assertEquals(SEASON_SECONDS, it.updateSeconds)
        }
    }

    @Test fun winterSnowMeltReachesTheDrainageSystem() {
        val world = World(42, 96, 72)
        val atmosphere = Atmosphere(world)
        val springThaw = (0 until world.surface.tileCount).filter { tile ->
            world.isLandTile(tile) && atmosphere.seasons[0].temperatureC[tile] < -2 &&
                atmosphere.seasons[1].temperatureC[tile] > 2
        }
        assertTrue(springThaw.isNotEmpty())
        val climate = ClimateSimulation(world)
        val beforeWinter = climate.snapshot()
        climate.advance(SEASON_SECONDS)
        val afterWinter = climate.snapshot()
        assertTrue(springThaw.all { afterWinter.snowWaterAtSurfaceTile(it) > beforeWinter.snowWaterAtSurfaceTile(it) })
        climate.advance(SEASON_SECONDS)
        val afterSpring = climate.snapshot()
        assertTrue(springThaw.any { tile ->
            afterSpring.snowWaterAtSurfaceTile(tile) < afterWinter.snowWaterAtSurfaceTile(tile) &&
                afterSpring.drainageAtSurfaceTile(tile) > afterWinter.drainageAtSurfaceTile(tile)
        })
    }
}
