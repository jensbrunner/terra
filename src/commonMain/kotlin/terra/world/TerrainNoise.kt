package terra.world

import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.sin

/** Seeded fractal value noise sampled in 3D, so its field is continuous across the sphere. */
internal class TerrainNoise(private val settings: TerrainGenerationSettings) {
    /** Seamless isotropic noise evaluated on the unit sphere, without pole or map-edge joins. */
    fun spherical(longitude: Double, latitude: Double, seed: Int, octaves: Int, scale: Double): Double {
        val latitudeCos = cos(latitude)
        val x = latitudeCos * cos(longitude)
        val y = latitudeCos * sin(longitude)
        val z = sin(latitude)
        var total = 0.0
        var weight = 0.0
        var amplitude = 1.0
        var frequency = PlanetScale.CIRCUMFERENCE / scale
        for (octave in 0 until octaves) {
            total += valueNoise3(x * frequency, y * frequency, z * frequency, seed + octave * 997) * amplitude
            weight += amplitude
            amplitude *= settings.noisePersistence
            frequency *= settings.noiseLacunarity
        }
        return total / weight
    }

    private fun valueNoise3(x: Double, y: Double, z: Double, seed: Int): Double {
        val ix = floor(x).toInt(); val iy = floor(y).toInt(); val iz = floor(z).toInt()
        fun fade(value: Double) = value * value * value * (value * (value * 6 - 15) + 10)
        fun lerp(a: Double, b: Double, t: Double) = a + (b - a) * t
        fun lattice3(dx: Int, dy: Int, dz: Int): Double {
            var n = (ix + dx) * 374761393 + (iy + dy) * 668265263 + (iz + dz) * 1442695041 + seed * 1274126177
            n = (n xor (n ushr 13)) * 1274126177
            n = n xor (n ushr 16)
            return (n.toUInt().toLong() / 4294967295.0) * 2.0 - 1.0
        }
        val tx = fade(x - ix); val ty = fade(y - iy); val tz = fade(z - iz)
        val z0 = lerp(
            lerp(lattice3(0, 0, 0), lattice3(1, 0, 0), tx),
            lerp(lattice3(0, 1, 0), lattice3(1, 1, 0), tx), ty
        )
        val z1 = lerp(
            lerp(lattice3(0, 0, 1), lattice3(1, 0, 1), tx),
            lerp(lattice3(0, 1, 1), lattice3(1, 1, 1), tx), ty
        )
        return lerp(z0, z1, tz)
    }

}
