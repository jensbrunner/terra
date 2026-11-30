package terra.world

import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.min
import kotlin.math.sin

/** On-demand terrain over one planetary cell, with persistent addresses for the finer cells. */
internal class RegionalTerrain(world: WorldSnapshot, tile: Int, private val level: Int = 6) {
    private val surface = world.surface as CubedSphereSurface
    private val parent = surface.idAt(tile)
    val size = 1 shl level
    val meanSpacingMetres = kotlin.math.sqrt(surface.cellAreaSquareMetres(parent)) / size
    private val height = FloatArray(size * size)

    init {
        val stencil = IntArray(4)
        val fractions = ByteArray(2)
        val noise = TerrainNoise(TerrainGenerationSettings())
        for (y in 0 until size) for (x in 0 until size) {
            val coordinate = surface.centerOf(cellAt(x, y))
            val horizontal = cos(coordinate.latitudeRadians)
            val vx = horizontal * cos(coordinate.longitudeRadians)
            val vy = horizontal * sin(coordinate.longitudeRadians)
            val vz = sin(coordinate.latitudeRadians)
            surface.rasterSample(vx, vy, vz, stencil, fractions, 0)
            val u = (fractions[0].toInt() and 255) / 255.0
            val v = (fractions[1].toInt() and 255) / 255.0
            val a = world.heightMetres(stencil[0])
            val b = world.heightMetres(stencil[1])
            val c = world.heightMetres(stencil[2])
            val d = world.heightMetres(stencil[3])
            val coarse = mix(mix(a, b, u), mix(c, d, u), v)
            val regionalRelief = maxOf(a, b, c, d) - minOf(a, b, c, d)
            val amplitude = min(abs(coarse) * 0.48, 45 + regionalRelief * 0.23)
            val detail = 0.70 * noise.valueNoise3(vx * 320, vy * 320, vz * 320, world.seed) +
                0.30 * noise.valueNoise3(vx * 1160, vy * 1160, vz * 1160, world.seed + 1)
            height[y * size + x] = (coarse + detail * amplitude).toFloat()
        }
    }

    fun cellAt(x: Int, y: Int): SurfaceCellId {
        require(x in 0 until size && y in 0 until size)
        return SurfaceCellId(parent.face, parent.column * size + x, parent.row * size + size - 1 - y, level)
    }

    fun heightMetres(x: Int, y: Int) = height[y * size + x]
    private fun mix(a: Double, b: Double, fraction: Double) = a + (b - a) * fraction
}
