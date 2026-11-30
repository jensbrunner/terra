package terra.world

import java.awt.Color
import java.awt.image.BufferedImage
import java.io.File
import javax.imageio.ImageIO
import kotlin.test.Test
import kotlin.test.assertTrue
import terra.MAP_HEIGHT_TILES
import terra.MAP_WIDTH_TILES

class TectonicEvolutionStressTest {
    @Test fun alternateSeedsKeepContinentsConnectedOverHalfABillionYears() {
        for (seed in listOf(42, 9001)) {
            val width = MAP_WIDTH_TILES
            val height = MAP_HEIGHT_TILES
            val surface = CubedSphereSurface.forMapDimensions(width, height)
            val settings = TerrainGenerationSettings()
            val initialTerrain = TerrainGenerator(seed, settings, surface).generate()
            val elevation = FloatArray(surface.tileCount) {
                ((initialTerrain[it] - settings.seaLevel) * 10_000.0).toFloat()
            }
            val model = Tectonics(seed, elevation, surface)
            repeat(500) { model.step() }

            val snapshot = model.snapshot()
            val landArea = dryLandArea(snapshot, surface)
            val largest = landComponentAreas(snapshot, surface).maxOrNull() ?: 0.0
            assertTrue(snapshot.plateCount >= 2, "Seed $seed lost active plates")
            assertTrue(landArea >= 0.10, "Seed $seed lost most of its dry land")
            assertTrue(largest / landArea >= 0.25, "Seed $seed fragmented into small islands")
            assertTrue((0 until surface.tileCount).all { snapshot.elevationAt(it).isFinite() })
        }
    }

    @Test fun defaultWorldAdvancesOneBillionYearsAndRetainsCoherentLand() {
        val width = MAP_WIDTH_TILES
        val height = MAP_HEIGHT_TILES
        val seed = System.getenv("TERRA_TECTONIC_SEED")?.toIntOrNull() ?: 31742
        val settings = TerrainGenerationSettings()
        val surface = CubedSphereSurface.forMapDimensions(width, height)
        val initialTerrain = TerrainGenerator(seed, settings, surface).generate()
        val elevation = FloatArray(surface.tileCount) {
            ((initialTerrain[it] - settings.seaLevel) * 10_000.0).toFloat()
        }
        val model = Tectonics(seed, elevation, surface)
        val initial = model.snapshot()
        val checkpoints = mutableMapOf(0 to initial)
        val yearsToCheck = setOf(170, 500, 1000)

        repeat(1000) {
            model.step()
            if (model.millionYears in yearsToCheck) checkpoints[model.millionYears] = model.snapshot()
        }

        val checkpoint = checkpoints[170] ?: error("The simulation did not reach 170 million years")
        val movedTiles = (0 until surface.tileCount).count { initial.plateAt(it) != checkpoint.plateAt(it) }
        val final = checkpoints[1000] ?: error("The simulation did not reach 1000 million years")
        assertTrue(movedTiles > surface.tileCount / 100, "Plate ownership barely changed by 170 million years: $movedTiles tiles")
        assertTrue(final.millionYears == 1000)
        assertTrue(final.plateCount >= 2)
        assertTrue((0 until surface.tileCount).all { final.elevationAt(it).isFinite() })
        assertTrue(dryLandArea(checkpoint, surface) >= 0.12, "Most dry land drowned by 170 Myr")
        assertTrue(dryLandArea(final, surface) >= 0.10, "Continents collapsed by 1 billion years")
        val finalLandmasses = landComponentAreas(final, surface)
        val largestFinalLandmass = finalLandmasses.maxOrNull() ?: 0.0
        val finalDryLandArea = dryLandArea(final, surface)
        val majorLandmasses = finalLandmasses.count { it >= finalDryLandArea * 0.02 }
        if (System.getenv("TERRA_TECTONIC_DIAGNOSTICS") != null) {
            for (year in listOf(0, 170, 500, 1000)) {
                val snapshot = checkpoints.getValue(year)
                val ownerChanges = (0 until surface.tileCount).count { initial.plateAt(it) != snapshot.plateAt(it) }
                val componentAreas = landComponentAreas(snapshot, surface)
                var landArea = 0.0
                var continentalArea = 0.0
                var dryContinentalArea = 0.0
                var continentalElevation = 0.0
                var mountainArea = 0.0
                val boundaryCounts = IntArray(PlateBoundary.entries.size)
                for (tile in 0 until surface.tileCount) {
                    val area = surface.areaFraction(tile)
                    if (snapshot.elevationAt(tile) >= 0f) {
                        landArea += area
                        if (snapshot.elevationAt(tile) >= 2500f) mountainArea += area
                    }
                    if (snapshot.continentalAt(tile)) {
                        continentalArea += area
                        continentalElevation += snapshot.elevationAt(tile) * area
                        if (snapshot.elevationAt(tile) >= 0f) dryContinentalArea += area
                    }
                    boundaryCounts[snapshot.boundaryAt(tile).ordinal]++
                }
                val largest = componentAreas.maxOrNull() ?: 0.0
                val collisionTiles = boundaryCounts[PlateBoundary.COLLISION.ordinal]
                val riftTiles = boundaryCounts[PlateBoundary.RIFT.ordinal]
                val ridgeTiles = boundaryCounts[PlateBoundary.RIDGE.ordinal]
                println("audit Myr=$year plates=${snapshot.plateCount} land=${"%.2f".format(landArea)} " +
                    "ownerChanges=$ownerChanges " +
                    "continental=${"%.2f".format(continentalArea)} contMean=${"%.0f".format(continentalElevation / continentalArea)} " +
                    "contDry=${"%.2f".format(dryContinentalArea / continentalArea)} " +
                    "seaLevel=${"%.0f".format(snapshot.seaLevelMetres)} " +
                    "landmasses=${componentAreas.size} largestShare=${if (landArea > 0) "%.2f".format(largest / landArea) else "0.00"} " +
                    "majorLandmasses=${componentAreas.count { it >= landArea * 0.02 }} " +
                    "mountains=${"%.2f".format(mountainArea)} collision=$collisionTiles rift=$riftTiles ridge=$ridgeTiles")
                System.getenv("TERRA_TECTONIC_DIAGNOSTICS")?.let { directory ->
                    val projection = EquirectangularProjection(surface, width, height)
                    val scale = 3
                    val image = BufferedImage(width * scale, height * scale, BufferedImage.TYPE_INT_RGB)
                    for (y in 0 until height) for (x in 0 until width) {
                        val tile = projection.tileAtPixel(x, y)
                        val colour = elevationColour(snapshot.elevationAt(tile))
                        for (dy in 0 until scale) for (dx in 0 until scale)
                            image.setRGB(x * scale + dx, y * scale + dy, colour.rgb)
                    }
                    val folder = File(directory).apply { mkdirs() }
                    ImageIO.write(image, "png", File(folder, "tectonics-${year}Myr.png"))
                }
            }
        }
        assertTrue(majorLandmasses in 1..12,
            "The final geography has $majorLandmasses major landmasses")
        assertTrue(largestFinalLandmass / finalDryLandArea >= 0.25,
            "The final geography is too fragmented into islands")
    }

    private fun elevationColour(elevation: Float): Color = when {
        elevation < -4000f -> Color(8, 29, 66)
        elevation < -1800f -> Color(12, 57, 105)
        elevation < -300f -> Color(24, 103, 142)
        elevation < 0f -> Color(45, 150, 163)
        elevation < 900f -> Color(91, 145, 79)
        elevation < 2200f -> Color(163, 157, 99)
        elevation < 3800f -> Color(174, 119, 76)
        else -> Color(205, 204, 192)
    }

    private fun landComponentAreas(snapshot: TectonicSnapshot, surface: SphericalSurface): List<Double> {
        val visited = BooleanArray(surface.tileCount)
        val queue = IntArray(surface.tileCount)
        val areas = mutableListOf<Double>()
        val directions = arrayOf(SurfaceDirection.NORTH, SurfaceDirection.EAST,
            SurfaceDirection.SOUTH, SurfaceDirection.WEST)
        for (start in 0 until surface.tileCount) {
            if (visited[start] || snapshot.elevationAt(start) < 0f) continue
            var head = 0
            var end = 1
            var area = surface.areaFraction(start)
            queue[0] = start
            visited[start] = true
            while (head < end) {
                val tile = queue[head++]
                for (direction in directions) {
                    val next = surface.neighbor(tile, direction)
                    if (visited[next] || snapshot.elevationAt(next) < 0f) continue
                    visited[next] = true
                    queue[end++] = next
                    area += surface.areaFraction(next)
                }
            }
            areas += area
        }
        return areas
    }

    private fun dryLandArea(snapshot: TectonicSnapshot, surface: SphericalSurface): Double =
        (0 until surface.tileCount).sumOf { tile ->
            if (snapshot.elevationAt(tile) >= 0f) surface.areaFraction(tile) else 0.0
        }
}
