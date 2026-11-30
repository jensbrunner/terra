package terra.hydrology

import kotlin.math.exp
import kotlin.test.*
import terra.world.World

class SurfaceWaterTest {
    @Test
    fun groundwaterRecedesAnalyticallyAndRoutingAccountsForEveryDrop() {
        val world = World(31742, 48, 36)
        val topology = HydrologyTopology(world)
        val water = SurfaceWater(world, initialGroundwaterMm = 30.0, initialLakeFraction = 0.35)
        val initial = water.snapshot()
        val tile = topology.processingOrder.first {
            topology.isLandTile(it) && !initial.isLakeSurfaceTileCandidate(it)
        }
        val tileArea = world.surface.areaFraction(tile) * world.surface.tileCount
        val before = water.totalWaterMmTiles
        water.receive(tile, 100.0, 40.0)
        var exported = water.advance(21600.0)
        val initialGround = water.groundwaterMmAt(tile)
        val groundX = 21600.0 / (60 * 86400.0)
        val expectedGround = 30.0 * exp(-groundX) +
            100.0 / tileArea * (1 - exp(-groundX)) / groundX
        assertEquals(expectedGround, initialGround, 1e-10)
        val first = water.snapshot()
        val firstTileFlow = first.dischargeSurfaceTileMmTilesPerDay(tile)
        repeat(30) { exported += water.advance(86400.0) }
        assertEquals(initialGround * exp(-0.5), water.groundwaterMmAt(tile), 1e-10)
        assertEquals(before + 140, water.totalWaterMmTiles + exported, (before + 140) * 1e-12)
        assertTrue(water.snapshot().dischargeSurfaceTileMmTilesPerDay(tile) > 0)
        assertTrue(first !== water.snapshot())
        assertEquals(firstTileFlow, first.dischargeSurfaceTileMmTilesPerDay(tile))
    }

    @Test
    fun finiteLakesDryAndRefillWithoutChangingDrainageOrCreatingWater() {
        val world = World(31742)
        val water = SurfaceWater(world, initialGroundwaterMm = 30.0, initialLakeFraction = 0.35)
        val initial = water.snapshot()
        val tile = (0 until world.surface.tileCount).filter(initial::isLakeSurfaceTileWet)
            .maxBy { world.cellAtSurfaceTile(it).elevation }
        val id = initial.lakeIdAtSurfaceTile(tile)
        val stored = water.lakeWaterMmTiles(id)
        val before = water.totalWaterMmTiles
        assertTrue(stored > 0 && stored.isFinite())
        assertEquals(stored, water.evaporateLake(tile, Double.MAX_VALUE))
        var exported = water.advance(21600.0)
        val dry = water.snapshot()
        assertFalse(dry.isLakeSurfaceTileWet(tile))
        assertTrue(initial.isLakeSurfaceTileWet(tile))
        water.receiveLakeRain(tile, stored)
        exported += water.advance(21600.0)
        val filled = water.snapshot()
        assertTrue(filled.isLakeSurfaceTileWet(tile))
        assertEquals(initial.downstreamSurfaceTile(tile), filled.downstreamSurfaceTile(tile))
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
        val tile = (0 until world.surface.tileCount).first(world::isLandTile)
        val tileArea = world.surface.areaFraction(tile) * world.surface.tileCount
        val before = water.totalWaterMmTiles
        val uptake = water.supplyRoots(tile, 12.0)
        assertEquals(12.0, uptake)
        val exported = water.advance(86400.0)
        assertEquals(before, water.totalWaterMmTiles + uptake * tileArea + exported, before * 1e-12)
    }

}
