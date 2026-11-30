package terra.hydrology

import kotlin.math.exp
import kotlin.math.PI
import kotlin.test.*
import terra.world.SurfaceDirection
import terra.world.Tectonics
import terra.world.World

class SurfaceWaterTest {
    @Test
    fun disconnectedTectonicLowlandRetainsItsWaterAsAFiniteLake() {
        val world = World(31742, 40, 30)
        val surface = world.surface
        val center = surface.tileAt(0.0, 0.0)
        val distance = IntArray(surface.tileCount) { -1 }
        val queue = IntArray(surface.tileCount)
        val directions = arrayOf(SurfaceDirection.NORTH, SurfaceDirection.EAST,
            SurfaceDirection.SOUTH, SurfaceDirection.WEST)
        var head = 0
        var tail = 1
        queue[0] = center
        distance[center] = 0
        while (head < tail) {
            val tile = queue[head++]
            if (distance[tile] == 6) continue
            for (direction in directions) {
                val next = surface.neighbor(tile, direction)
                if (distance[next] >= 0) continue
                distance[next] = distance[tile] + 1
                queue[tail++] = next
            }
        }
        val elevations = FloatArray(surface.tileCount) { tile ->
            when (distance[tile]) {
                in 0..2 -> -120f
                in 3..6 -> 360f
                else -> -4500f
            }
        }
        val geology = Tectonics(world.seed, elevations, surface).snapshot()
        world.applyTectonicTerrain(geology)
        val basin = center
        assertTrue(geology.oceanAt(surface.tileAt(PI, 0.0)))
        assertTrue(geology.oceanAt(surface.tileAt(-PI / 2, 0.0)))
        assertTrue(geology.elevationAt(basin) < 0)
        assertFalse(geology.oceanAt(basin))
        val water = SurfaceWater(world)
        val lakeId = water.snapshot().lakeIdAtSurfaceTile(basin)
        val stored = water.lakeWaterMmTiles(lakeId)
        assertEquals(stored, water.totalWaterMmTiles, 1e-6)
        assertTrue(water.snapshot().isLakeSurfaceTileWet(basin))
        assertEquals(lakeId, water.snapshot().lakeIdAtSurfaceTile(surface.neighbor(basin, SurfaceDirection.EAST)))
        water.evaporateLake(basin, stored)
        water.advance(21600.0)
        assertFalse(water.snapshot().isLakeSurfaceTileWet(basin))
    }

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
