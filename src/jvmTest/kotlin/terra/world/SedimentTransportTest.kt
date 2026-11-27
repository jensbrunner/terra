package terra.world

import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class SedimentTransportTest {
    @Test fun aRiverCarriesSedimentBeyondTheLocalSlopeToItsMouth() {
        val width = 13
        val height = 9
        val size = width * height
        val adjacent = IntArray(size * 4) { index ->
            val x = index / 4 % width
            val y = index / 4 / width
            when (index % 4) {
                0 -> worldIndex(x + 1, y, width, height)
                1 -> worldIndex(x, y + 1, width, height)
                2 -> worldIndex(x - 1, y, width, height)
                else -> worldIndex(x, y - 1, width, height)
            }
        }
        val ocean = BooleanArray(size) { it % width >= 10 }
        val surface = FloatArray(size) { tile ->
            when {
                ocean[tile] -> -400f
                tile / width == 4 && tile % width >= 2 -> 900f - 85f * (tile % width)
                else -> 2000f
            }
        }
        val source = worldIndex(4, 4, width, height)
        val sediment = FloatArray(size).also { it[source] = 500f }
        val rock = FloatArray(size)
        val burial = FloatArray(size)
        val transport = SedimentTransport(adjacent, width, height, 1.0, 1.0)

        transport.route(surface, sediment, rock, 0f, burial, ocean)

        assertTrue(sediment.indices.filter { ocean[it] }.sumOf { sediment[it].toDouble() } > 1.0)
        assertEquals(500f, sediment.sum() + burial.sum(), 0.001f)
    }

    @Test fun downslopeTransportConservesSediment() {
        val size = 5
        val adjacent = IntArray(size * size * 4) { index ->
            val x = index / 4 % size
            val y = index / 4 / size
            when (index % 4) {
                0 -> worldIndex(x + 1, y, size, size)
                1 -> worldIndex(x, y + 1, size, size)
                2 -> worldIndex(x - 1, y, size, size)
                else -> worldIndex(x, y - 1, size, size)
            }
        }
        val surface = FloatArray(size * size) { 800f }
        val sediment = FloatArray(size * size)
        val rock = FloatArray(sediment.size)
        val source = worldIndex(0, 2, size, size)
        val basin = worldIndex(size - 1, 2, size, size)
        val ocean = BooleanArray(sediment.size).also { it[basin] = true }
        surface[basin] = -100f
        sediment[source] = 150f

        val buried = FloatArray(sediment.size)
        val transport = SedimentTransport(adjacent, size, size, 1.0, 1.0)
        transport.route(surface, sediment, rock, 0f, buried, ocean)

        assertEquals(150f, sediment.sum() + buried.sum(), 0.001f)
        assertTrue(sediment[basin] > 100f)
        assertEquals(-100f + sediment[basin] * SEDIMENT_SURFACE_FRACTION, surface[basin], 0.001f)
        assertTrue(sediment.all { it >= 0f })

        // New sediment that arrives at a full basin becomes bedrock and raises the bed.
        sediment.fill(0f)
        surface.fill(800f)
        sediment[basin] = MOBILE_SEDIMENT_LIMIT
        sediment[source] = 600f
        rock[basin] = 1200f
        surface[basin] = -100f
        surface[source] = 1450f
        transport.route(surface, sediment, rock, 0f, buried, ocean)
        assertEquals(1600f, sediment.sum() + buried.sum(), 0.001f)
        assertTrue(buried[basin] > 0f)
        assertEquals(MOBILE_SEDIMENT_LIMIT, sediment[basin])
        assertEquals(-100f + sedimentaryRelief(1200f + buried[basin]) - sedimentaryRelief(1200f), surface[basin], 0.001f)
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
        val generated = TerrainGenerator(seed, width, height, settings).generate()
        val model = Tectonics(width, height, seed,
            FloatArray(generated.size) { ((generated[it] - settings.seaLevel) * 10_000.0).toFloat() })

        repeat(450) { model.step() }

        val snapshot = model.snapshot()
        val loose = generated.indices.sumOf { snapshot.sedimentAt(it).toDouble() }
        val consolidated = generated.indices.sumOf { snapshot.sedimentaryRockAt(it).toDouble() }
        val accounted = loose + consolidated + model.subductedSediment + model.metamorphosedSediment
        assertTrue(model.weatheredSediment > 0.0)
        assertTrue(consolidated > 0.0)
        assertTrue(model.reworkedSediment > 0.0)
        assertTrue(model.metamorphosedSediment > 0.0)
        assertTrue(model.subductedSediment > 0.0)
        assertTrue(abs(model.weatheredSediment - accounted) < model.weatheredSediment * 0.00001)
        assertTrue(generated.indices.all { snapshot.sedimentAt(it) in 0f..MOBILE_SEDIMENT_LIMIT })
        assertTrue(generated.indices.all { tile ->
            val age = snapshot.meanBurialAgeAt(tile)
            if (age == null) snapshot.sedimentaryRockAt(tile) == 0f else age in 0..snapshot.millionYears
        })
    }
}
