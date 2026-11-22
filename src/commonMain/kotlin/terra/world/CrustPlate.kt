package terra.world

import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.random.Random
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

internal data class CrustPlate(val x: Double, val y: Double, val u: Double, val v: Double)

internal fun crustPlates(random: Random): List<CrustPlate> {
    val columns = 4
    val rows = 2
    return List(columns * rows) { index ->
        val angle = random.nextDouble() * 2 * PI
        CrustPlate((index % columns + 0.15 + random.nextDouble() * 0.7) * REFERENCE_WIDTH / columns,
            (index / columns + 0.15 + random.nextDouble() * 0.7) * REFERENCE_HEIGHT / rows,
            cos(angle), sin(angle))
    }
}

internal fun seedPlateTerrain(
    world: World, sites: List<CrustPlate>, owners: IntArray, localRelief: DoubleArray
) {
    val width = world.width
    val height = world.height
    val count = width * height
    val noise = TerrainNoise(world.settings)
    val salt = Random(world.seed).nextInt()
    val scale = world.settings.continentScale
    for (i in 0 until count) {
        val x = (i % width + 0.5) * REFERENCE_WIDTH / width
        val y = (i / width + 0.5) * REFERENCE_HEIGHT / height
        val px = x + scale * 0.22 * noise.periodic(x, y, salt + 503, 2, scale * 0.65)
        val py = y + scale * 0.22 * noise.periodic(x, y, salt + 719, 2, scale * 0.65)
        owners[i] = sites.indices.minBy { p ->
            val dx = periodicDelta(px - sites[p].x, REFERENCE_WIDTH)
            val dy = periodicDelta(py - sites[p].y, REFERENCE_HEIGHT)
            dx * dx + dy * dy
        }
        localRelief[i] = noise.periodic(x, y, salt + 1439, 2, 6.0)
    }
}
