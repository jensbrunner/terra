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
                forestGrew = forestGrew || mature.treeCover(x, y) > young.treeCover(x, y)
            }
        }
        assertTrue(startedWithWoods)
        assertTrue(forestGrew)
    }

    @Test fun seasonalNormalsAddUpToTheAnnualClimateNormal() {
        val world = World(42, 96, 72)
        val atmosphere = Atmosphere(world)
        val initial = ClimateSimulation(world).snapshot()
        var seasonalPrecipitationVaries = false
        for (tile in 0 until world.surface.tileCount) {
            val amounts = atmosphere.seasons.map { it.precipitationMm[tile] }
            assertEquals(initial.normals.annualPrecipitationMm(tile), amounts.sum(), 1e-9)
            if (amounts.max() - amounts.min() > 100) seasonalPrecipitationVaries = true
        }
        assertTrue(seasonalPrecipitationVaries)
    }

    @Test fun theDisplayedStormSuppliesTheNextWaterBudget() {
        val world = World(42, 48, 36)
        val climate = ClimateSimulation(world)
        val episode = Atmosphere(world).weatherAt(0)
        val tile = episode.precipitationMm.indices.maxBy { episode.precipitationMm[it] }
        val wetTime = episode.rainStart[tile] + WeatherEpisode.RAIN_SECONDS / 2
        val storm = climate.snapshot(weatherSeconds = wetTime)
        val rain = storm.precipitationAtSurfaceTile(tile)
        assertTrue(rain > 0)
        assertEquals(0.0, climate.snapshot().precipitationAtSurfaceTile(tile))
        climate.advance(WEATHER_STEP_SECONDS)
        val settled = climate.snapshot()
        assertEquals(rain * WeatherEpisode.RAIN_SECONDS / 3600, settled.precipitationBudgetAtSurfaceTile(tile), 1e-10)
        assertEquals(WEATHER_STEP_SECONDS, settled.updateSeconds)
        assertSame(storm.normals, settled.normals)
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
        assertTrue(springThaw.any { afterWinter.snowWaterAtSurfaceTile(it) > beforeWinter.snowWaterAtSurfaceTile(it) })
        climate.advance(SEASON_SECONDS)
        val afterSpring = climate.snapshot()
        assertTrue(springThaw.any { tile ->
            afterSpring.snowWaterAtSurfaceTile(tile) < afterWinter.snowWaterAtSurfaceTile(tile) &&
                (afterSpring.drainageAtSurfaceTile(tile) > 0 ||
                    afterSpring.soilWaterAtSurfaceTile(tile) > afterWinter.soilWaterAtSurfaceTile(tile))
        })
    }
}
