package terra.hydrology

import kotlin.math.exp
import kotlin.test.*
import terra.world.Tectonics
import terra.world.World

class SurfaceWaterTest {
    @Test
    fun disconnectedTectonicLowlandRetainsItsWaterAsAFiniteLake() {
        val world = World(31742, 40, 30)
        val elevations = FloatArray(world.width * world.height) { tile ->
            val x = tile % world.width
            val y = tile / world.width
            when {
                x < 5 || x > 34 -> -4500f
                x in 9..15 && y in 6..12 -> -4500f
                y == 15 && (x == 18 || x == 20) -> -170f
                x in 18..20 && y in 14..16 -> -120f
                else -> 360f
            }
        }
        val geology = Tectonics(world.width, world.height, world.seed, elevations).snapshot()
        world.applyTectonicTerrain(geology)
        val basin = 15 * world.width + 19
        assertTrue(geology.oceanAt(15 * world.width))
        assertTrue(geology.oceanAt(15 * world.width + 39))
        assertTrue(geology.oceanAt(9 * world.width + 12))
        assertTrue(geology.elevationAt(basin) < 0)
        assertFalse(geology.oceanAt(basin))
        val water = SurfaceWater(world)
        val stored = elevations.indices.sumOf { if (geology.oceanAt(it)) 0.0 else maxOf(0.0, -geology.elevationAt(it) * 1000.0) }
        assertEquals(stored, water.totalWaterMmTiles, 1e-6)
        assertTrue(water.snapshot().isLakeTileWet(19, 15))
        assertEquals(water.snapshot().lakeIdAt(18, 15), water.snapshot().lakeIdAt(20, 15))
        water.evaporateLake(basin, stored)
        water.advance(21600.0)
        assertFalse(water.snapshot().isLakeTileWet(19, 15))
    }

    @Test
    fun groundwaterRecedesAnalyticallyAndRoutingAccountsForEveryDrop() {
        val world = World(31742, 48, 36)
        val topology = HydrologyTopology(world)
        val tile = topology.processingOrder.first { topology.isLandTile(it) }
        val water = SurfaceWater(world, initialGroundwaterMm = 30.0, initialLakeFraction = 0.35)
        val before = water.totalWaterMmTiles
        water.receive(tile, 100.0, 40.0)
        var exported = water.advance(21600.0)
        val initialGround = water.groundwaterMmAt(tile)
        assertTrue(initialGround in 129.0..130.0)
        val first = water.snapshot()
        val firstOriginFlow = first.dischargeMmTilesPerDay(0,0)
        repeat(30) { exported += water.advance(86400.0) }
        assertEquals(initialGround * exp(-0.5), water.groundwaterMmAt(tile), 1e-10)
        assertEquals(before + 140, water.totalWaterMmTiles + exported, (before + 140) * 1e-12)
        assertTrue(water.snapshot().dischargeMmTilesPerDay(tile % world.width,tile / world.width) > 0)
        assertTrue(first !== water.snapshot())
        assertEquals(firstOriginFlow, first.dischargeMmTilesPerDay(0,0))
    }

    @Test
    fun finiteLakesDryAndRefillWithoutChangingDrainageOrCreatingWater() {
        val world = World(31742)
        val water = SurfaceWater(world, initialGroundwaterMm = 30.0, initialLakeFraction = 0.35)
        val initial = water.snapshot()
        val tile = (0 until world.width * world.height).filter { initial.isLakeTileWet(it % world.width,it / world.width) }
            .maxBy { world[it % world.width,it / world.width].elevation }
        val id = initial.lakeIdAt(tile % world.width,tile / world.width)
        val stored = water.lakeWaterMmTiles(id)
        val before = water.totalWaterMmTiles
        assertTrue(stored > 0 && stored.isFinite())
        assertEquals(stored, water.evaporateLake(tile, Double.MAX_VALUE))
        var exported = water.advance(21600.0)
        val dry = water.snapshot()
        assertFalse(dry.isLakeTileWet(tile % world.width,tile / world.width))
        assertTrue(initial.isLakeTileWet(tile % world.width,tile / world.width))
        water.receiveLakeRain(tile, stored)
        exported += water.advance(21600.0)
        val filled = water.snapshot()
        assertTrue(filled.isLakeTileWet(tile % world.width,tile / world.width))
        assertEquals(initial.downstreamTileIndex(tile % world.width,tile / world.width),
            filled.downstreamTileIndex(tile % world.width,tile / world.width))
        assertEquals(before, water.totalWaterMmTiles + exported, before * 1e-12)
        // A storm exceeding finite capacity must spill into downstream stores/export.
        val pulse = stored * 10
        water.receiveLakeRain(tile,pulse)
        exported += water.advance(10 * 86400.0)
        assertTrue(water.lakeWaterMmTiles(id) < stored * 4)
        assertEquals(before + pulse, water.totalWaterMmTiles + exported, (before + pulse) * 1e-12)
    }
    @Test fun rootUptakeWithdrawsRealGroundwaterAndRetainsWaterClosure() {
        val world = World(42, 31, 23)
        val water = SurfaceWater(world, initialGroundwaterMm = 30.0)
        val tile = (0 until 31 * 23).first { world.isLand(it % 31, it / 31) }
        val before = water.totalWaterMmTiles
        val uptake = water.supplyRoots(tile, 12.0)
        assertEquals(12.0, uptake)
        val exported = water.advance(86400.0)
        assertEquals(before, water.totalWaterMmTiles + uptake + exported, before * 1e-12)
    }

}
