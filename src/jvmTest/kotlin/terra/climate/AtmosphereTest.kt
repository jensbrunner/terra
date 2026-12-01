package terra.climate

import kotlin.test.*
import kotlin.math.abs
import kotlin.math.exp
import terra.world.IcosphereSurface
import terra.world.PhysicalGeography
import terra.world.TerrainGenerationSettings
import terra.world.World

class AtmosphereTest {
    @Test fun centuryFastForwardMatchesAnnualSteps() {
        val whole = World(31742, 45, 33)
        val split = World(31742, 45, 33)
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
        val world = World(42, 96, 72)
        val climate = ClimateSimulation(world)
        val young = world.snapshot(0)
        // Compare succession on the same terrain before climate advances.
        climate.advance(25 * YEAR_SECONDS)
        val mature = world.snapshot(0)
        val weather = climate.snapshot()
        var forestGrew = false
        var startedWithWoods = false
        for (y in 0 until world.height) for (x in 0 until world.width) {
            assertTrue(weather.pressureHpa(x, y) in 400.0..1200.0)
            assertTrue(weather.relativeHumidity(x, y) in 0.0..1.0)
            assertTrue(weather.cloudCover(x, y) in 0.0..1.0)
            assertTrue(weather.precipitationMmPerHour(x, y) >= 0)
            assertTrue(weather.precipitationMmThisUpdate(x, y) in 0.0..weather.annualPrecipitationMm(x, y))
            assertTrue(weather.soilMoisture(x, y) in 0.0..1.0)
            assertTrue(mature.treeCover(x, y) + mature.grassCover(x, y) <= 1.0 + 1e-12)
            if (young.treeCover(x, y) >= 0.35) startedWithWoods = true
            if (mature.treeCover(x, y) >= 0.35) {
                forestGrew = forestGrew || mature.treeCover(x, y) > young.treeCover(x, y)
            }
        }
        assertTrue(startedWithWoods)
        assertTrue(forestGrew)
    }

    @Test fun seasonalNormalsAddUpToTheAnnualClimateNormal() {
        val world = World(42, 96, 72)
        val climate = ClimateSimulation(world)
        val initial = climate.snapshot()
        var seasonalPrecipitationVaries = false
        for (tile in 0 until world.surface.tileCount) {
            val amounts = climate.seasons.map { it.precipitationMm[tile] }
            assertEquals(initial.normals.annualPrecipitationMm(tile), amounts.sum(), 1e-9)
            if (amounts.max() - amounts.min() > 100) seasonalPrecipitationVaries = true
        }
        assertTrue(seasonalPrecipitationVaries)
    }

    @Test fun theDisplayedStormSuppliesTheNextWaterBudget() {
        val world = World(42, 48, 36)
        val climate = ClimateSimulation(world)
        val episode = climate.episode(0)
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

    @Test fun theAtmosphericBudgetClosesOnUnequalCellAreas() {
        val world = World(42, 64, 48)
        val climate = ClimateSimulation(world)
        val previous = climate.checkpoint()
        val episode = climate.episode(0)
        val residual = episode.vapor.indices.sumOf { i ->
            world.surface.areaFraction(i) * (episode.vapor[i] - previous.vapor!![i] +
                episode.precipitationMm[i] - episode.oceanEvaporationMm[i] - previous.queuedEvaporation!![i])
        }
        assertTrue(abs(residual) < 1e-10, "Vapor budget residual $residual mm")
        assertTrue(episode.vapor.all { it >= 0 })
    }

    @Test fun theDefaultMeshMeetsTheHeatEquationResidualTolerance() {
        val world = World(42, 96, 72, surface = IcosphereSurface(IcosphereSurface.DEFAULT_FREQUENCY))
        val mesh = ClimateMesh(world.surface)
        val boundary = ClimateBoundary(mesh.count)
        for ((season, fields) in boundary.seasons.withIndex()) {
            for (tile in 0 until mesh.count) {
                val polarSnow = abs(mesh.position[tile].z) > 0.76 && season == 0
                fields.albedo[tile] = if (!world.isLandTile(tile)) 0.275 else if (polarSnow) 0.51 else 0.32
            }
        }
        val heat = SeasonalHeat(mesh)
        val temperature = Array(SEASONS_PER_YEAR) { DoubleArray(mesh.count) }
        heat.solve(ClimateSurface(world, boundary), boundary, 0.0, temperature)
        assertTrue(heat.equationResidual <= HEAT_RESIDUAL_TOLERANCE,
            "Heat equation residual ${heat.equationResidual} W/m²")
    }

    @Test fun aquaplanetRespondsToSeasonAndTransportsHeatPoleward() {
        val settings = TerrainGenerationSettings(baseElevation = 0.2, continentStrength = 0.0,
            regionalStrength = 0.0, detailStrength = 0.0)
        val world = World(42, 96, 72, settings)
        val climate = ClimateSimulation(world)
        val surface = world.surface
        val north = surface.tileAt(0.0, 0.85)
        val south = surface.tileAt(0.0, -0.85)
        val equator = surface.tileAt(0.0, 0.0)
        val temperature = climate.seasons.map { it.temperatureC }
        assertTrue(temperature[0][north] < temperature[0][south])
        assertTrue(temperature[2][north] > temperature[2][south])
        assertTrue(temperature.map { it[equator] }.average() > temperature.map { it[north] }.average())
        assertTrue(abs(climate.snapshot().netRadiationWattsPerSquareMetre) < 0.05)
        val rain = climate.seasons.sumOf { season ->
            season.precipitationMm.indices.sumOf { surface.areaFraction(it) * season.precipitationMm[it] }
        }
        assertTrue(rain in 600.0..1800.0, "Aquaplanet annual rain $rain mm")
    }

    @Test fun theWindwardSlopeReceivesMoreRainThanTheLee() {
        val surface = IcosphereSurface(24)
        val heights = DoubleArray(surface.tileCount) { tile ->
            val (longitude, latitude) = surface.coordinate(tile)
            if (abs(latitude) > 0.35 || abs(longitude) > 0.70) -2300.0
            else 80 + 2400 * exp(-longitude * longitude / (0.09 * 0.09))
        }
        val world = World(42, 100, 80, TerrainGenerationSettings(), surface, PhysicalGeography.fromMetres(heights))
        val annual = ClimateSimulation(world).snapshot().normals
        fun rain(centerLongitude: Double) = heights.indices
            .filter { tile ->
                val (longitude, latitude) = surface.coordinate(tile)
                abs(longitude - centerLongitude) < 0.05 && abs(latitude) < 0.13
            }
            .map(annual::annualPrecipitationMm).average()
        assertTrue(rain(0.12) > 1.7 * rain(-0.12))
    }

    @Test fun aColdPlateauStoresWaterAsPersistentGroundedIce() {
        val surface = IcosphereSurface(14)
        val heights = DoubleArray(surface.tileCount) {
            if (abs(surface.coordinate(it).latitudeRadians) > 1.07) 3800.0 else -2300.0
        }
        val world = World(42, 90, 72, TerrainGenerationSettings(), surface, PhysicalGeography.fromMetres(heights))
        val climate = ClimateSimulation(world)
        val initialWater = climate.retainedWaterCubicMetres()
        climate.evolveSlowClimate(500_000.0, 1e18)
        assertTrue(climate.retainedWaterCubicMetres() > initialWater)
        val ice = climate.checkpoint().ice!!
        assertTrue(ice.any { it > 10_000 })
        assertTrue(ice.indices.none { heights[it] < 0 && ice[it] > 0 })
    }

    @Test fun winterSnowMeltReachesTheDrainageSystem() {
        val world = World(42, 96, 72)
        val climate = ClimateSimulation(world)
        val springThaw = (0 until world.surface.tileCount).filter { tile ->
            world.isLandTile(tile) && climate.seasons[0].temperatureC[tile] < -2 &&
                climate.seasons[1].temperatureC[tile] > 2
        }
        assertTrue(springThaw.isNotEmpty())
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
