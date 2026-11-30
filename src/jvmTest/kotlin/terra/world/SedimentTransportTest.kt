package terra.world

import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import terra.hydrology.HydrologyTopology

class SedimentTransportTest {
    @Test fun aRiverCarriesSedimentBeyondTheLocalSlopeToItsMouth() {
        val grid = CubedSphereSurface(18)
        val size = grid.tileCount
        val oceanCenter = grid.tileAt(0.1, 0.2)
        val ocean = BooleanArray(size) { grid.distanceRadians(it, oceanCenter) < 0.16 }
        val elevation = FloatArray(size) { tile ->
            if (ocean[tile]) -400f else (150f + 2200f * grid.distanceRadians(tile, oceanCenter) / Math.PI).toFloat()
        }
        val topology = HydrologyTopology(DoubleArray(size) { elevation[it].toDouble() }, ocean, surface = grid)
        val source = (0 until size).filter { !ocean[it] && topology.upstreamLandTileCount[it] >= 8 }
            .maxBy { elevation[it] }
        val sediment = FloatArray(size).also { it[source] = 500f }
        val rock = FloatArray(size)
        val burial = FloatArray(size)
        val transport = SedimentTransport(grid, 1.0)

        transport.route(elevation, sediment, rock, 0f, burial, ocean)

        val oceanDeposit = sediment.indices.filter { ocean[it] }
            .sumOf { sediment[it] * grid.areaFraction(it) }
        assertTrue(oceanDeposit > 0.001, "Sediment did not reach the ocean: $oceanDeposit")
        val total = sediment.indices.sumOf { (sediment[it] + burial[it]) * grid.areaFraction(it) }
        assertEquals(500 * grid.areaFraction(source), total, 0.001)
    }

    @Test fun downslopeTransportConservesSediment() {
        val grid = CubedSphereSurface(8)
        val size = grid.tileCount
        val basin = grid.tileAt(-1.0, 0.1)
        val surface = FloatArray(size) { tile ->
            if (tile == basin) -100f else (3000.0 * grid.distanceRadians(tile, basin) / Math.PI).toFloat()
        }
        val sediment = FloatArray(size)
        val rock = FloatArray(sediment.size)
        val ocean = BooleanArray(sediment.size).also { it[basin] = true }
        val topology = HydrologyTopology(DoubleArray(size) { surface[it].toDouble() }, ocean, surface = grid)
        val source = (0 until size).filter { it != basin && topology.upstreamLandTileCount[it] >= 8 }
            .maxBy { surface[it] }
        sediment[source] = 150f

        val buried = FloatArray(sediment.size)
        val transport = SedimentTransport(grid, 1.0)
        transport.route(surface, sediment, rock, 0f, buried, ocean)

        val initialVolume = 150.0 * grid.areaFraction(source)
        val finalVolume = sediment.indices.sumOf { (sediment[it] + buried[it]) * grid.areaFraction(it) }
        assertEquals(initialVolume, finalVolume, 0.001)
        assertTrue(sediment[basin] > 0f)
        assertEquals(-100f + sediment[basin] * SEDIMENT_SURFACE_FRACTION, surface[basin], 0.001f)
        assertTrue(sediment.all { it >= 0f })

        // New sediment that arrives at a full basin becomes bedrock and raises the bed.
        sediment.fill(0f)
        surface.fill(800f)
        sediment[basin] = MOBILE_SEDIMENT_LIMIT + 600f
        rock[basin] = 1200f
        surface[basin] = -100f
        transport.route(surface, sediment, rock, 0f, buried, ocean)
        val expectedVolume = (MOBILE_SEDIMENT_LIMIT + 600) * grid.areaFraction(basin)
        val transportedVolume = sediment.indices.sumOf { (sediment[it] + buried[it]) * grid.areaFraction(it) }
        assertEquals(expectedVolume, transportedVolume, 0.001)
        assertTrue(buried[basin] > 0f)
        assertEquals(MOBILE_SEDIMENT_LIMIT, sediment[basin])
        val compaction = (MOBILE_SEDIMENT_LIMIT - (MOBILE_SEDIMENT_LIMIT + 600)) * SEDIMENT_SURFACE_FRACTION
        assertEquals(-100f + compaction + sedimentaryRelief(1200f + buried[basin]) - sedimentaryRelief(1200f), surface[basin], 0.001f)
    }

    @Test fun burialAgeFollowsConsolidatedRockAsItMovesAndIsReworked() {
        val original = SedimentaryRock(2)
        original.bury(0, 200f, 100)
        original.bury(0, 600f, 300)
        val moved = SedimentaryRock(2)
        moved.copy(original, 0, 1)

        assertEquals(800f, moved.thickness[1])
        assertEquals(250f, moved.meanBurialYear[1])
        assertEquals(100f, moved.remove(1, 100f))
        moved.bury(1, 300f, 500)
        assertEquals(1000f, moved.thickness[1])
        assertEquals(325f, moved.meanBurialYear[1])
        assertEquals(800f, original.thickness[0])
    }

    @Test fun sedimentOnMovingPlatesBalancesWeatheringReworkingAndRecycling() {
        val width = 96
        val height = 72
        val seed = 31742
        val settings = TerrainGenerationSettings()
        val surface = CubedSphereSurface.forMapDimensions(width, height)
        val generated = TerrainGenerator(seed, settings, surface).generate()
        val model = Tectonics(seed,
            FloatArray(generated.size) { ((generated[it] - settings.seaLevel) * 10_000.0).toFloat() }, surface)

        repeat(450) { model.step() }

        val snapshot = model.snapshot()
        val tileArea = DoubleArray(snapshot.tileCount) { snapshot.surface.areaFraction(it) * snapshot.tileCount }
        val loose = generated.indices.sumOf { snapshot.sedimentAt(it) * tileArea[it] }
        val consolidated = generated.indices.sumOf { snapshot.sedimentaryRockAt(it) * tileArea[it] }
        val accounted = loose + consolidated + model.subductedSediment + model.metamorphosedSediment
        assertTrue(model.weatheredSediment > 0.0)
        assertTrue(consolidated > 0.0)
        assertTrue(model.reworkedSediment > 0.0)
        assertTrue(model.metamorphosedSediment > 0.0)
        assertTrue(model.subductedSediment > 0.0)
        assertTrue(abs(model.weatheredSediment - accounted) < model.weatheredSediment * 0.00001,
            "Sediment ledger mismatch: weathered=${model.weatheredSediment}, accounted=$accounted " +
                "(loose=$loose, consolidated=$consolidated, subducted=${model.subductedSediment}, " +
                "metamorphosed=${model.metamorphosedSediment}, reworked=${model.reworkedSediment})")
        assertTrue(generated.indices.all { snapshot.sedimentAt(it) in 0f..MOBILE_SEDIMENT_LIMIT })
        assertTrue(generated.indices.all { tile ->
            val age = snapshot.meanBurialAgeAt(tile)
            if (age == null) snapshot.sedimentaryRockAt(tile) == 0f else age in 0..snapshot.millionYears
        })
    }
}
