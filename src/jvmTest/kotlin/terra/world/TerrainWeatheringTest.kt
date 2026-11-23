package terra.world

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class TerrainWeatheringTest {
    @Test fun wavesConserveSedimentWhileReshapingTheShore() {
        val width = 24
        val height = 16
        val world = World(42, width, height)
        val sea = world.seaLevel
        val elevation = DoubleArray(width * height) { i ->
            when {
                i % width in 1..6 && i / width in 4..11 -> sea + 0.08
                i % width == 0 && i / width == 7 -> sea + 0.13
                i % width == 7 && i / width in 6..9 -> sea - 0.015
                else -> sea - 0.11
            }
        }
        val headland = 7 * width
        val acrossSeam = headland + width - 1
        val before = elevation.copyOf()
        val weathering = TerrainWeathering(world, DoubleArray(elevation.size), PlateTopology(width, height))
        weathering.apply(elevation, 1.0, DoubleArray(elevation.size))
        assertTrue(elevation[headland] < before[headland])
        assertTrue(elevation[acrossSeam] > before[acrossSeam])
        assertEquals(before.sum(), elevation.sum(), 1e-10)
    }

    @Test fun rainfallFromTributariesErodesAlongTheCurrentDownstreamValley() {
        val width = 12
        val height = 12
        val world = World(42, width, height)
        val elevation = DoubleArray(width * height) { 0.82 }
        val rain = DoubleArray(elevation.size)
        val upstream = listOf(4 * width + 5, 4 * width + 7)
        val junction = 5 * width + 6
        val basin = 6 * width + 6
        for (tile in upstream) {
            elevation[tile] = 0.60
            rain[tile] = 1000.0
        }
        elevation[junction] = 0.52
        elevation[basin] = 0.44
        val before = elevation.sum()

        TerrainWeathering(world, DoubleArray(elevation.size), PlateTopology(width, height)).apply(elevation, 1.0, rain)

        assertTrue(upstream.all { elevation[it] < 0.60 })
        assertTrue(elevation[basin] > 0.44)
        assertEquals(before, elevation.sum(), 1e-10)
    }

    @Test fun riversDepositAtTheMouthAndExportSedimentToTheShelf() {
        val width = 12
        val height = 12
        val world = World(42, width, height)
        val sea = world.seaLevel
        val elevation = DoubleArray(width * height) { sea + 0.20 }
        val river = 5 * width + 3
        val mouth = river + 1
        val shelf = mouth + 1
        elevation[river] = sea + 0.09
        elevation[mouth] = sea - 0.03
        elevation[shelf] = sea - 0.24
        val dry = elevation.copyOf()
        val rain = DoubleArray(elevation.size)
        val model = TerrainWeathering(world, DoubleArray(elevation.size), PlateTopology(width, height))
        model.apply(dry, 1.0, rain)
        rain[river] = 1000.0
        model.apply(elevation, 1.0, rain)

        assertTrue(elevation[river] < dry[river])
        assertTrue(elevation[mouth] > dry[mouth])
        assertTrue(elevation[shelf] > dry[shelf])
        assertEquals(dry.sum(), elevation.sum(), 1e-10)
    }
}
